# Deck M4–M6 verification

The baseline on `deck-control` was a513945, with two untracked plan files.
All 168 baseline PaperSpoon tests passed. The existing PaperSpoon process
occupied UDP 5580, so checks used isolated sockets to preserve its session.

## M4

174 PaperSpoon tests, workspace checks and deslop-please passed. Tests covered
output changes during a hold, both observation and result orderings, locked
and duplicate launches, client replacement, failure, large output and killing
a timed-out process group. A separate read-only Hammerspoon subscription
negotiated audio and returned a known output state. No system mute change
or hardware output switch was performed.

## M5

178 PaperSpoon tests, workspace checks, formatting and deslop-please passed.
Tests exercised the 150 ms focus threshold, manual pin and Follow, offline
navigation, held and queued actions, rename saves, malformed input, recovery
and subscription epochs. A macOS concurrent fork exposed a transient live
listener in the stale-socket fixture. The test now verifies its precondition.
No live foreground switch or physical display timing was measured.

## M6

184 PaperSpoon tests passed, including display replacement across embedded
playback, full-screen and video, grant revocation after resizing a task,
and completion across navigation and provider loss. The workspace checks,
format check, deslop-please and static ARMv7 build verification also passed.
The unchanged Kindle build warned about an unused method and a function
cast to an integer.

An isolated loopback test used the real PaperSpoon listener and PaperView
v2 connection, decoder and PNG exporter at 1272×1624 with both fake flags
and forwarding disabled. Three clients on separate listeners counted wire
bytes for 60 seconds each after the initial frames had settled.

| State | Frames | Bytes |
| --- | ---: | ---: |
| Music playing | 57 | 14,719,908 |
| Music paused | 0 | 0 |
| Home with playback hidden | 0 | 0 |

A fourth client exported source frames. The log showed two seeks, to
0.335 s and 179.830 s, no third seek across a track change during a hold,
one play/pause and a byte-identical Home PNG on return. This exercised the headless PaperView
path. The native window, real Apple Music controls, live mute writes and
Kindle acceptance remain unverified.

## Device pairing

The workspace checks and static ARMv7 verification passed. Loopback tests
negotiated PPFB v2 and v3 through TLS 1.3, rejected an unknown client
and a mismatched host, and transferred a 2 MB frame-sized buffer with
concurrent reverse traffic. A PaperSpoon listener test used an isolated
catalog and harmless shell command. The allowed tap ran once per session
across two connections. A second task and a legacy tap stayed locked.
Revocation closed the connection. The real task gate also rejected
observation-only requests and allowed an already launched child to finish.

On the connected Paperwhite, independent USB readback matched the static
build SHA-256 `f2f378081d2d9bc2a1d645e2cc3d6977701671723d87c8fabf52fcee31e9ab4f`.
Both provisioned public certificates matched the host store. The device's
rollback copy matched the previously installed binary. No live Kindle TLS
handshake, evdev run, timing measurement or external ping was performed.
