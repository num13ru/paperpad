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
