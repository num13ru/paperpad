# Pair a PaperPad display

Pairing lets a device launch specific catalog tasks on every authenticated
connection. Only grant IDs whose definitions and working directories you
trust. A change to a catalog entry changes what that ID can do on the next
PaperSpoon restart. Never reuse an authorized ID for a different privilege.

## First pairing

Use the current Kindle binary from the [build guide](containerless-kindle-build.md).
Stop PaperPad and attach exactly one Kindle by USB. Confirm that
`mtp-rs devices` identifies the intended reader. Use a private Mac account
and trusted cable. Run these commands from the checkout. Only run init once.

```sh
nix develop -c cargo run -p paperpair -- init
nix develop -c cargo run -p paperpair -- devices
nix develop -c cargo run -p paperpair -- pair --name kindle-pw6 --allow humanping.ping
nix develop -c cargo run -p paperpair -- inspect kindle-pw6
```

For a **new device**, give the complete list on one `pair` command.
For example, to grant both ping and a trusted catalog task called
`paper.build`, use this **in place of** the single-task pairing command above.

```sh
nix develop -c cargo run -p paperpair -- pair --name kindle-pw6 \
  --allow humanping.ping \
  --allow paper.build
```

Omitting all `--allow` flags grants no tasks. If the device is already
paired, skip pairing and follow [Add a task](#add-a-task) below.

The CLI generates an Ed25519 key in a private temporary directory, copies
the client key, certificate and pinned host certificate over MTP with
readback verification, and removes the staging directory on normal exit.
The Kindle stores these files under `/extensions/paperpad/pairing`. Anyone
with access to this storage can copy the device identity. Revoke a lost,
sold or compromised device. The device never receives the host private key.

The Mac stores the host identity and per-device public certificates and task
lists under `$XDG_CONFIG_HOME/paperspoon/pairing`, defaulting to
`~/.config/paperspoon/pairing`. Keep the directory owner-only. Use
`PAPERPAIR_STORE` for a separate store in both PaperSpoon and paperpair.
Keep identities out of version control and application logs.

## Add a task

For an already paired Kindle, stop PaperSpoon first. If the task is
already in both the catalog and the deck, skip to step 3 with its ID.

**1. Define the command.** Append this block to your existing
`.tmp/deck-tasks/catalog.toml`. Keep the existing `version = 1` at the top.

```toml
[[tasks]]
id = "example.timestamp"
argv = ["/bin/sh", "-c", "/bin/date >> timestamps.log"]
cwd = "."
timeout_secs = 3
```

**2. Add a button.** In `.tmp/deck-tasks/deck.toml`, insert this under
the desired `[[pages]]` entry, before the next page. Use a free slot
on that page, such as slot 1 on Dev. Keep `argv` in the catalog.

```toml
[[pages.keys]]
slot = 1
kind = "task"
id = "example.timestamp"
label = "Timestamp"
```

**3. Grant access on the Mac.** The CLI has no incremental grant command.
You can edit the existing device's private task list directly without USB
or replacing its keys. For the default store, run

```sh
nvim ~/.config/paperspoon/pairing/devices/kindle-pw6/tasks
```

If you set `PAPERPAIR_STORE` or `XDG_CONFIG_HOME`, adjust the path to match PaperSpoon's store.

Keep each grant you want and add one exact ID per line, without quotes,
comments or blank lines. For example, to keep ping and enable Timestamp,
save these two lines. To enable an existing `paper.build` button instead
of Timestamp, use `paper.build` on the second line.

```text
humanping.ping
example.timestamp
```

**4. Verify and reconnect.** Run `nix develop -c cargo run -p paperpair -- inspect kindle-pw6`
and check the listed IDs. [Restart PaperSpoon](#run) and reconnect PaperPad
so the new session loads the grants. Tap **Timestamp** once and check
`tail -1 .tmp/deck-tasks/timestamps.log` on the Mac. The working directory
is relative to the catalog, so the file appears beside it.

## Run

Start PaperSpoon after initialization. The [deck guide](paperspoon-deck.md)
describes the catalog. For a key with ID `humanping.ping`, a matching
catalog entry could be

```toml
version = 1

[[tasks]]
id = "humanping.ping"
argv = ["humanping", "ping"]
cwd = "."
timeout_secs = 30
```

Use an absolute executable path if needed. Start the server with your own
deck and catalog paths, for example

```sh
nix develop -c cargo run -p paperspoon -- 5581 paperspoon.log \
  --deck=.tmp/deck-tasks/deck.toml \
  --task-catalog=.tmp/deck-tasks/catalog.toml \
  --deck-provider=hammerspoon
```

Disconnect USB and launch PaperPad. Check the console for TLS 1.3, the
device name and the number of enabled tasks. A permitted task shows Ready.
A successful dispatch logs `dispatch=reserved`. Check the task result for
the process exit status. Reservation alone does not confirm delivery to a
remote service. No manual arming is necessary. `--no-forward-url` blocks real
tasks even on authenticated connections.

## Transport and authorization

```mermaid
flowchart LR
  subgraph Earlier
    Plain[Legacy PPFB] --> Manual[Manual session grant] --> Task
  end
  subgraph Paired
    Device --> TLS[Mutual TLS and certificate pins] --> PPFB[PPFB v2 or v3]
    PPFB --> Tap[Validated tap]
    Tap --> Gate[Device allowlist and catalog] --> Spawn[Recheck before spawn]
    Legacy[Plaintext client] --> Locked[Real tasks locked]
  end
```

Discovery remains UDP 5580. Paired PaperPad uses the discovered host and
fixed TCP 5582, including with an explicit companion host. Opening this
port must be permitted on the trusted LAN. An existing pairing directory
requires TLS, even if individual files are missing. PPFB v3 negotiation
can retry v2 only inside another authenticated connection. The host checks
certificate validity and the enrolled leaf certificate. Both clocks must
support certificate validation. Ring provides classical TLS 1.3 without
post-quantum key exchange.

A single Rustls worker per endpoint owns network encryption and relays
to a verified, process-local loopback TCP pair for the existing split
PPFB reader and writer. The network side uses bounded buffers and a
five-second handshake deadline. The Kindle must support loopback.
PaperSpoon still serves a single display. Existing plaintext clients can
still use other enabled controls, including Hammerspoon actions. Pairing
only restricts catalog tasks. Keep the legacy port on a trusted network.

## Revocation, rotation and rollback

```sh
nix develop -c cargo run -p paperpair -- list
nix develop -c cargo run -p paperpair -- revoke kindle-pw6
```

Revocation removes the grant, blocks subsequent launches and closes the
active TLS stream on its next trust check (normally within 200 ms). An
already running task can finish. To rotate credentials, revoke
first and then pair again with the same name and `--replace` plus the new
allowlist. This overwrites that Kindle's credentials. If MTP fails, the
CLI revokes the attempted enrollment. Inspect the store and device before
retrying with `--replace`. Never replace another device's credentials.

To return to plaintext, revoke, stop PaperPad, remove the Kindle's
`pairing` directory and relaunch. Real tasks will stay locked. The extension
updater retains the preceding binary as `bin/paperpad.previous`.

## PaperView

Give PaperView a separate key. The following example authorizes no tasks.
Use a new private destination outside the checkout.

```sh
nix develop -c cargo run -p paperpair -- pair --name preview --output "$HOME/.paperview-pair"
nix develop -c cargo run -p paperview -- --host 127.0.0.1 --pairing "$HOME/.paperview-pair" --interactive
```

PaperView defaults to TCP 5582 with `--pairing`. An explicit port takes
precedence. Never copy a Kindle key for preview. Opening a preview can
displace the current display.
