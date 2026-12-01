#!/bin/sh

EXT_DIR="${PAPERPAD_EXT_DIR:-/mnt/us/extensions/paperpad}"
BIN="$EXT_DIR/bin/paperpad"
LOG="$EXT_DIR/paperpad.log"
LATENCY_LOG="$EXT_DIR/paperpad.latency.jsonl"
PID_FILE="$EXT_DIR/paperpad.pid"
STATUS_FILE="$EXT_DIR/paperpad.status"
LOCK_DIR="$EXT_DIR/paperpad.lock"
LOCK_OWNER_FILE="$LOCK_DIR/launcher.pid"
# The normal KUAL action leaves this unset for UDP discovery. An explicit host
# remains available as a manual diagnostic override.
COMPANION_HOST="${PAPERPAD_COMPANION:-}"
CHILD_PID=""
LOCK_HELD=0

mkdir -p "$EXT_DIR"

read_pid_file() {
    sed -n '1p' "$PID_FILE" 2>/dev/null | tr -d ' \t\r\n'
}

pid_is_expected() {
    CHECK_PID="$1"

    case "$CHECK_PID" in
        ''|*[!0-9]*) return 1 ;;
    esac

    [ -d "/proc/$CHECK_PID" ] || return 1

    EXE_PATH="$(readlink "/proc/$CHECK_PID/exe" 2>/dev/null)"
    [ "$EXE_PATH" = "$BIN" ] && return 0

    if [ -r "/proc/$CHECK_PID/cmdline" ]; then
        FIRST_ARG="$(tr '\000' '\n' < "/proc/$CHECK_PID/cmdline" 2>/dev/null | sed -n '1p')"
        [ "$FIRST_ARG" = "$BIN" ] && return 0
    fi

    return 1
}

write_status() {
    STATUS_TEXT="$1"
    STATUS_TMP="$STATUS_FILE.tmp.$$"

    if printf '%s\n' "$STATUS_TEXT" > "$STATUS_TMP"; then
        mv -f "$STATUS_TMP" "$STATUS_FILE"
    else
        rm -f "$STATUS_TMP"
    fi
}

release_lock() {
    if [ "$LOCK_HELD" = "1" ]; then
        rm -f "$LOCK_OWNER_FILE"
        rmdir "$LOCK_DIR" 2>/dev/null || true
        LOCK_HELD=0
    fi
}

# ---- PaperPad discovery firewall permission ----
# The Kindle INPUT policy is restrictive; the PaperSpoon unicast UDP
# discovery response (from :5580 to :5582 on wlan0) must be explicitly
# accepted for the bounded KUAL run. A dedicated iptables chain keeps this
# experiment from touching unrelated firewall rules.
DISCOVERY_CHAIN="PAPERPAD_DISCOVERY"
DISCOVERY_RULE="-i wlan0 -p udp --sport 5580 --dport 5582 -j ACCEPT"

install_discovery_rule() {
    iptables -N "$DISCOVERY_CHAIN" 2>/dev/null || true
    iptables -C INPUT -j "$DISCOVERY_CHAIN" 2>/dev/null || \
        iptables -I INPUT 1 -j "$DISCOVERY_CHAIN" 2>/dev/null || true
    iptables -A "$DISCOVERY_CHAIN" $DISCOVERY_RULE 2>> "$LOG" || true
    if iptables -C "$DISCOVERY_CHAIN" $DISCOVERY_RULE 2>/dev/null; then
        echo "Discovery firewall rule installed: $DISCOVERY_RULE" >> "$LOG"
    else
        echo "WARNING: discovery firewall rule not verified" >> "$LOG"
    fi
}

remove_discovery_rule() {
    iptables -D INPUT -j "$DISCOVERY_CHAIN" 2>/dev/null || true
    iptables -F "$DISCOVERY_CHAIN" 2>/dev/null || true
    iptables -X "$DISCOVERY_CHAIN" 2>/dev/null || true
    echo "Discovery firewall rule removed" >> "$LOG"
}


acquire_lock() {
    if mkdir "$LOCK_DIR" 2>/dev/null; then
        if printf '%s\n' "$$" > "$LOCK_OWNER_FILE"; then
            LOCK_HELD=1
            return 0
        fi

        rmdir "$LOCK_DIR" 2>/dev/null || true
        return 1
    fi

    LOCK_OWNER="$(sed -n '1p' "$LOCK_OWNER_FILE" 2>/dev/null | tr -d ' \t\r\n')"
    case "$LOCK_OWNER" in
        ''|*[!0-9]*)
            echo "ERROR: launcher lock exists without a verifiable owner; refusing launch" >> "$LOG"
            return 1
            ;;
    esac

    if kill -0 "$LOCK_OWNER" 2>/dev/null; then
        echo "ERROR: launcher already active with PID $LOCK_OWNER" >> "$LOG"
        return 1
    fi

    echo "Removing stale launcher lock owned by dead PID $LOCK_OWNER" >> "$LOG"
    rm -f "$LOCK_OWNER_FILE"
    rmdir "$LOCK_DIR" 2>/dev/null || return 1

    if mkdir "$LOCK_DIR" 2>/dev/null; then
        if printf '%s\n' "$$" > "$LOCK_OWNER_FILE"; then
            LOCK_HELD=1
            return 0
        fi
        rmdir "$LOCK_DIR" 2>/dev/null || true
    fi

    return 1
}

show_status() {
    DISPLAY_TEXT="$1"

    if command -v eips >/dev/null 2>&1; then
        eips 1 5 "Paperpad:"
        eips 1 7 "$DISPLAY_TEXT"
    fi
}

forward_signal() {
    SIGNAL_NAME="$1"

    if [ -n "$CHILD_PID" ] && pid_is_expected "$CHILD_PID"; then
        echo "Launcher received $SIGNAL_NAME; forwarding to child PID $CHILD_PID" >> "$LOG"
        kill -"$SIGNAL_NAME" "$CHILD_PID" 2>/dev/null || true
    fi
}

trap 'forward_signal HUP' HUP
trap 'forward_signal INT' INT
trap 'forward_signal TERM' TERM

{
    echo "========================================"
    echo "KUAL Paperpad launcher"
    echo "Date: $(date)"
    echo "PWD: $(pwd)"
    echo "UID/GID: $(id 2>/dev/null || echo 'id unavailable')"
    echo "BIN: $BIN"
} >> "$LOG" 2>&1

if [ ! -f "$BIN" ]; then
    echo "ERROR: binary file does not exist: $BIN" >> "$LOG"
    echo "Install the MTP extension at /extensions/paperpad" >> "$LOG"
    echo "========================================" >> "$LOG"
    write_status "ERROR missing binary"
    show_status "ERROR missing binary"
    exit 0
fi

if ! acquire_lock; then
    echo "========================================" >> "$LOG"
    write_status "ERROR launcher lock unavailable"
    show_status "Launch already active"
    exit 0
fi

if [ -f "$PID_FILE" ]; then
    RECORDED_PID="$(read_pid_file)"
    if pid_is_expected "$RECORDED_PID"; then
        echo "ERROR: expected process already running with PID $RECORDED_PID" >> "$LOG"
        echo "========================================" >> "$LOG"
        write_status "ALREADY RUNNING pid=$RECORDED_PID"
        show_status "Already running: $RECORDED_PID"
        release_lock
        exit 0
    fi

    case "$RECORDED_PID" in
        ''|*[!0-9]*) PID_IS_LIVE=0 ;;
        *)
            if kill -0 "$RECORDED_PID" 2>/dev/null; then
                PID_IS_LIVE=1
            else
                PID_IS_LIVE=0
            fi
            ;;
    esac

    if [ "$PID_IS_LIVE" -eq 1 ]; then
        echo "ERROR: PID $RECORDED_PID is live but its executable cannot be verified; refusing duplicate launch" >> "$LOG"
        echo "========================================" >> "$LOG"
        write_status "ERROR ambiguous live PID=$RECORDED_PID"
        show_status "Refused: ambiguous PID"
        release_lock
        exit 0
    fi

    echo "Removing stale PID file (recorded value: ${RECORDED_PID:-empty})" >> "$LOG"
    if ! rm -f "$PID_FILE"; then
        echo "ERROR: cannot remove stale PID file: $PID_FILE" >> "$LOG"
        echo "========================================" >> "$LOG"
        write_status "ERROR stale PID file"
        show_status "ERROR stale PID file"
        release_lock
        exit 0
    fi
fi


# Allow discovery replies before starting the client.
remove_discovery_rule
install_discovery_rule

if ! chmod +x "$BIN" 2>> "$LOG"; then
    echo "WARNING: chmod +x failed; attempting launch with existing mode" >> "$LOG"
fi
echo "PaperSpoon host: ${COMPANION_HOST:-(unset, discovery)}" >> "$LOG"
PAPERPAD_LATENCY_LOG="$LATENCY_LOG" "$BIN" "$@" >> "$LOG" 2>&1 &
CHILD_PID=$!

if ! printf '%s\n' "$CHILD_PID" > "$PID_FILE"; then
    echo "ERROR: cannot write PID file; terminating child PID $CHILD_PID" >> "$LOG"
    if pid_is_expected "$CHILD_PID"; then
        kill -TERM "$CHILD_PID" 2>/dev/null || true
    fi
    wait "$CHILD_PID" 2>/dev/null || true
    write_status "ERROR cannot write PID file"
    show_status "ERROR cannot write PID"
    release_lock
    exit 0
fi

echo "Child PID: $CHILD_PID" >> "$LOG"
write_status "RUNNING pid=$CHILD_PID"

while :; do
    wait "$CHILD_PID" 2>> "$LOG"
    CHILD_STATUS=$?

    if ! kill -0 "$CHILD_PID" 2>/dev/null; then
        break
    fi
done

RECORDED_PID="$(read_pid_file)"
if [ "$RECORDED_PID" = "$CHILD_PID" ]; then
    rm -f "$PID_FILE"
else
    echo "WARNING: PID file changed before cleanup; leaving it untouched" >> "$LOG"
fi

{
    echo
    echo "Rust binary exit status: $CHILD_STATUS"
    echo "Ended: $(date)"
    echo "========================================"
} >> "$LOG" 2>&1

write_status "STOPPED status=$CHILD_STATUS reason=process_exit"
# The Kindle firmware may already be drawing its sleep cover or home screen.
remove_discovery_rule
release_lock
exit 0
