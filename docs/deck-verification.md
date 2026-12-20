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
