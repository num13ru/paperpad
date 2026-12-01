#!/usr/bin/env bash
set -euo pipefail

MTP_RS_BIN="${MTP_RS_BIN:-mtp-rs}"
LOCAL_EXT="${LOCAL_EXT:-kindle-extension/paperpad}"
LOCAL_BIN="${LOCAL_EXT}/bin/paperpad"
REMOTE_EXT="/extensions/paperpad"
REMOTE_BIN_DIR="${REMOTE_EXT}/bin"
REMOTE_BIN="${REMOTE_BIN_DIR}/paperpad"
REMOTE_STAGED_BIN="${REMOTE_BIN}.new"
REMOTE_PREVIOUS_BIN="${REMOTE_BIN}.previous"

MODE="${1:-}"
UPDATE_TMP_DIR=""

usage() {
    cat <<'EOF'
Usage:
  scripts/deploy-kindle-mtp.sh install
  scripts/deploy-kindle-mtp.sh update

install refuses to touch an existing /extensions/paperpad.
update retains the previous binary as paperpad.previous using verified
MTP readback/copy; it refuses to overwrite that backup.
EOF
}

mtp() {
    "$MTP_RS_BIN" "$@"
}

remote_name_exists() {
    local remote_folder="$1"
    local remote_name="$2"

    mtp ls "$remote_folder" | awk -v expected="$remote_name" '
        $NF == expected { found = 1 }
        END { exit(found ? 0 : 1) }
    '
}

require_local_file() {
    if [[ ! -f "$1" ]]; then
        printf 'ERROR: required package file is missing: %s\n' "$1" >&2
        exit 1
    fi
}

cleanup_local_temp() {
    if [[ -n "$UPDATE_TMP_DIR" && -d "$UPDATE_TMP_DIR" ]]; then
        rm -rf -- "$UPDATE_TMP_DIR"
    fi
}

trap cleanup_local_temp EXIT

upload_support_files() {
    mtp put "${LOCAL_EXT}/bin/run.sh" "${REMOTE_BIN_DIR}/run.sh" --replace --verify
    mtp put "${LOCAL_EXT}/config.xml" "${REMOTE_EXT}/config.xml" --replace --verify
}

publish_menu() {
    # Publish only after the canonical binary and support files are verified.
    mtp put "${LOCAL_EXT}/menu.json" "${REMOTE_EXT}/menu.json" --replace --verify || return

    # Retire support files only after the new menu no longer references them.
    for retired in stop.sh show.sh probe-fb.sh probe-input.sh; do
        if remote_name_exists "${REMOTE_BIN_DIR}" "$retired"; then
            if ! mtp rm "${REMOTE_BIN_DIR}/${retired}" --yes; then
                printf 'WARNING: new menu installed, but retired %s cleanup failed.\n' "$retired" >&2
            fi
        fi
    done
}

if [[ "$#" -ne 1 ]]; then
    usage >&2
    exit 2
fi

case "$MODE" in
    install | update) ;;
    *)
        usage >&2
        exit 2
        ;;
esac

for required_file in \
    "$LOCAL_BIN" \
    "${LOCAL_EXT}/bin/run.sh" \
    "${LOCAL_EXT}/config.xml" \
    "${LOCAL_EXT}/menu.json"
do
    require_local_file "$required_file"
done

if ! command -v "$MTP_RS_BIN" >/dev/null 2>&1; then
    printf 'ERROR: mtp-rs executable not found: %s\n' "$MTP_RS_BIN" >&2
    exit 1
fi

case "$MODE" in
    install)
        mtp ls /extensions >/dev/null
        if remote_name_exists /extensions paperpad; then
            printf 'ERROR: %s already exists; install mode refuses replacement\n' "$REMOTE_EXT" >&2
            exit 1
        fi

        mtp mkdir "$REMOTE_EXT"
        mtp mkdir "$REMOTE_BIN_DIR"
        mtp put "$LOCAL_BIN" "$REMOTE_BIN" --verify
        upload_support_files
        publish_menu
        ;;
    update)
        mtp ls "$REMOTE_BIN_DIR" >/dev/null
        if ! remote_name_exists "$REMOTE_BIN_DIR" paperpad; then
            printf 'ERROR: installed binary is missing: %s\n' "$REMOTE_BIN" >&2
            exit 1
        fi
        if remote_name_exists "$REMOTE_BIN_DIR" paperpad.previous; then
            printf 'ERROR: retained backup already exists: %s\n' "$REMOTE_PREVIOUS_BIN" >&2
            printf 'Download and remove or rename it explicitly before another update.\n' >&2
            exit 1
        fi

        mtp put "$LOCAL_BIN" "$REMOTE_STAGED_BIN" --replace --verify

        UPDATE_TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/paperpad-update.XXXXXX")"
        PREVIOUS_LOCAL_BIN="${UPDATE_TMP_DIR}/paperpad.previous"
        mtp get "$REMOTE_BIN" "$PREVIOUS_LOCAL_BIN"
        mtp put "$PREVIOUS_LOCAL_BIN" "$REMOTE_PREVIOUS_BIN" --verify

        upload_support_files

        if ! mtp put "$LOCAL_BIN" "$REMOTE_BIN" --replace --verify; then
            printf 'ERROR: activating staged binary failed; attempting verified rollback\n' >&2
            if mtp put "$PREVIOUS_LOCAL_BIN" "$REMOTE_BIN" --replace --verify; then
                printf 'Rollback restored the previous binary.\n' >&2
            else
                printf 'ERROR: rollback failed; do not launch from KUAL.\n' >&2
            fi
            exit 1
        fi

        if ! mtp rm "$REMOTE_STAGED_BIN" --yes; then
            printf 'WARNING: activated binary verified, but staged .new cleanup failed.\n' >&2
        fi
        publish_menu
        ;;
esac

mtp ls "$REMOTE_EXT" --recursive
printf '\nHost artifact checksum:\n'
shasum -a 256 "$LOCAL_BIN"
printf '\nDeployment transfer completed with mtp-rs readback verification.\n'
printf 'Runtime path: /mnt/us/extensions/paperpad/bin/paperpad\n'
