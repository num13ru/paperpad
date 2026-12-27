# PaperSpoon Deck

## Startup

PaperSpoon reads one version 1 TOML file at startup. An explicit `--deck=PATH`
wins. Otherwise it looks for `paperspoon/deck.toml` under an absolute
`$XDG_CONFIG_HOME` or, by default, `$HOME/.config`. If no default file exists,
it uses the original numbered 3×3 grid. To restore that grid, move the default
file aside, omit the deck flags and restart. A missing explicit file or invalid
configuration stops startup before the terminal changes.

[Actions](../tools/paperspoon/examples/deck-actions.toml) and
[applications](../tools/paperspoon/examples/deck.toml) illustrate the schema.
Use positive dimensions with at most 255 cells. Number slots from 1 across
each row. Omitted slots are inert. Action IDs and bundle IDs allow ASCII
letters, digits, dots, underscores and hyphens, up to 255 bytes. Duplicate
targets are allowed, duplicate slots are rejected.

An application key needs only `slot`, `kind = "app"` and `bundle_id`.
Optional `label` overrides the app name and `icon = "images/editor.png"`
loads a PNG relative to the TOML file. The host composites transparency on
white and prepares five monochrome sizes before drawing. Corrupt or missing
art falls back to the automatic icon or text. With no name, the final bundle
component supplies a label. The fake provider never reads macOS app metadata.

| Mark | Meaning and tap behavior |
| --- | --- |
| No mark | Stopped. Launch and focus |
| Filled or hollow dot | Background or hidden. Show and focus |
| Heavy border | Focused. Keep focus by default, or use `when_active = "hide"` |
| Ellipsis | Waiting for the observed change. Duplicate taps on that app are suppressed |
| Question mark or N/A | Offline or missing. No command is sent |
| Exclamation mark | Last command failed. The observed status remains visible |

Press feedback inverts the button. Use cells at least 80 pixels wide for
status marks. Hiding requires Hammerspoon to be able to control the frontmost
app. If hiding fails, check macOS Accessibility permissions and the operator
log. No deck operation quits an application.

## Pages and live changes

[Pages](../tools/paperspoon/examples/deck-pages.toml) uses one grid and
`[[pages]]` with nested `[[pages.keys]]`. Top-level `[[keys]]` still gives one
implicit page. Use one form per file. The first page is home unless
`default_page` names another. Page IDs and exact profile bundle selectors
must each be unique. Buttons can repeat across pages.

With an explicit `default_page`, PaperSpoon starts on that page even if
the focused app matches a profile. Without it, the first focus snapshot
selects the matching profile immediately. In `home (auto)`, `home` is the
page and `auto` means subsequent focus changes select a profile or home
after 150 ms of stable focus. Provider reconnects apply focus immediately
unless the page is pinned.
PaperSpoon subscribes to the union of apps and selectors on all pages and
uses the existing focused app observation. A page tap pins even the current
page. Ctrl+B pins home. Follow or Ctrl+Y clears the pin and immediately uses
the latest known focus, defaulting to home. Losing Lua keeps the page and
disables remote controls. Local navigation and authorized tasks still work.

PaperSpoon polls the deck directory entry every 40 ms and waits 200 ms
after changes, including rename saves. Ctrl+R requests a fresh read.
Consult the console log for file and validation errors. The last valid deck
stays active until a complete replacement passes. A surviving pin persists.
Changing the subscription starts a fresh generation. A URL session rejects
changes requiring a socket until restart. A socket session keeps its provider.
Restart to switch providers or replace a catalog.

## Output volume

The [volume example](../tools/paperspoon/examples/deck-volume.toml) shows all
three sizes of `kind = "widget"` with `id = "audio.output_volume"`.

| `col_span` | `row_span` | Control |
| --- | --- | --- |
| 2 | 1 | Horizontal slider, louder to the right |
| 1 | 2 | Vertical slider, louder toward the top |
| 1 | 1 | Mute toggle only (also the default when spans are omitted) |

Other spans are rejected. Tap the track or drag and release inside the same
widget to set the Mac's default output volume from 0 to 100%. The percentage
updates on readback. Releasing outside the widget cancels the change.
Sliders never send a mute command. Allow at least 80 × 110 pixels per slider.

Try `--deck=tools/paperspoon/examples/deck-volume.toml --deck-provider=fake`
for simulated controls. For real output, reload the updated Hammerspoon bridge
and use `--deck-provider=hammerspoon` with forwarding enabled. An older mute-only
bridge or an output without volume control shows N/A. A disconnected bridge
shows a question mark.

## Output mute and tasks

[Controls](../tools/paperspoon/examples/deck-controls.toml) repeats the
default output mute key. Both copies use one observation. `[x]` means muted,
`[ ]` means sound, `...` pending and `!` failure. Unknown and unavailable
outputs cannot be tapped. The v1 subscribe and snapshot optionally negotiate
`audio.output_muted` in `capabilities`. Only then can `toggle.state` share the
app sequence. Older peers keep app behavior. Writes name the observed UID
and desired state. Readback confirms the mark. When another global audio
watcher is active the bridge leaves it alone and reconciles on heartbeat.

Real tasks require a [paired device](pairing.md) and an explicit allowlist.
Legacy clients stay locked. Use a private, operator-owned catalog (mode 0600
in a private directory), trusted executables, PATH and working tree. A build
can execute project code. Keep secrets out of arguments shown in the console.

For example, save this as `.tmp/tasks.toml` in the checkout and launch in
the pinned shell with `--task-catalog=.tmp/tasks.toml`. Omit the fake deck
flag and remove `--no-forward-url` only when real effects are intended.

```toml
version = 1
[[tasks]]
id = "paper.build"
argv = ["cargo", "build", "--locked", "-p", "paperspoon"]
cwd = ".."
timeout_secs = 300
```

The host resolves the executable once at startup and resolves cwd relative
to the catalog. Ctrl+T inspects tasks. Ctrl+G is for simulated tasks only.
Each authenticated connection receives its device's allowed task IDs if
they also exist in the catalog and deck. Changing a binding suspends the
affected task until the next authenticated connection.
Switching pages or losing Lua preserves it. A launched task can finish after
disconnect. The single worker rejects concurrent starts. It spawns directly
with null standard streams and shows only status and exit code. Timeout and
shutdown terminate its process group. Detached descendants can escape that
group, so use cooperative programs. Fake mode ignores catalog files and
simulates paper.build. Ctrl+O cycles success, failure and timeout.

## Adaptive Now Playing

[Workspace](../tools/paperspoon/examples/deck-workspace.toml) demonstrates
positive `col_span` and `row_span`, each defaulting to one. The anchor owns
all covered cells and internal gaps. Overlap and wrapping are invalid.

[Now Playing](../tools/paperspoon/examples/deck-now-playing.toml) starts on
Wide. Music is a regular page with room for a row of navigation keys.
Available pixels determine the layout. As space increases, the cover gains
metadata, Play/Pause, a timeline, transport buttons, then Shuffle and Repeat.
Repeat cycles through Off, All and One. Labels reflect observed state.

Press and release inside one control. Seek uses the release position.
Changing pages or tracks cancels a held transport command. Unknown duration
disables seeking. Stopped, stale or unidentified playback disables transport.
A cover tap activates Apple Music even without playback or artwork. Only the
cover-only layout accepts the entire tile. A track change during the tap
skips revealing the old track. The independent `media.*` keys still use the
configured deck provider.

All visible instances share one playback session. Only visible playing
timelines schedule progress frames, every 1000 ms by default. Set
`--now-playing-progress-ms` to 100, 250, 500, 1000 or 2000 to change that
interval. Input and observed changes can redraw earlier. Identical frames
are suppressed. Artwork is dithered for Mono1 at the requested sizes.

Use `--now-playing-fake` for local simulation. A fake deck without this
flag leaves the widget unavailable. `--no-forward-url` blocks real media
commands, including opening Music. Sampling never requests activation.
See the [PaperView walkthrough](paperview-development-workflow.md#adaptive-now-playing)
for Music permissions and provider diagnostics.

## Rollback

Restart with `--deck=tools/paperspoon/examples/deck.toml`, the prior
provider and forwarding flags, and no catalog. Omit the explicit deck and
move any default TOML aside to restore the numbered grid.

## Local bridge

Action-only decks default to the existing Hammerspoon URL handler. Successful
`open` means the URL was handed off. App decks and explicit
`--deck-provider=hammerspoon` use the socket exclusively, even during outages.
`--no-forward-url` disables all real deck actions while allowing observation.
`--deck-provider=fake` always runs locally and can simulate commands with that flag.

To enable observation, copy [paperpad_deck.lua](../tools/hammerspoon/paperpad_deck.lua)
to `~/.hammerspoon/` and add these lines after the local action table in your
own configuration. The [example](../tools/hammerspoon/init.example.lua) shows
the insertion point. Keep the existing URL handler. Use an empty table if you
only need application keys.

```lua
if paperpadDeck then paperpadDeck.stop() end
paperpadDeck = require("paperpad_deck").start(ACTION_DISPATCH or {})
```

Reload Hammerspoon. To disable, call `paperpadDeck.stop()` in the Hammerspoon
console and remove only those two lines before the next reload. Never enable
real commands on an untrusted network. PPFB clients can touch any displayed key.

## Local protocol v1

PaperSpoon listens at `~/.paperspoon/deck.sock` inside an owner-only directory.
A file lock excludes concurrent servers. Stop the other server if it is busy.
The Lua client retries every two seconds. Each connection starts a fresh
generation. UTF-8 JSON objects end with LF and contain `type`, `version: 1`
and `generation`. The limit is 256 KiB per line, 32 queued inputs and 32
outstanding commands. A malformed message, incompatible version, EOF or
eight seconds of silence ends the session. Heartbeats are echoed. Disconnect
clears pending requests and marks observations unknown. Commands are never replayed.

| Direction | Type | Payload |
| --- | --- | --- |
| Host → Lua | subscribe | Unique `bundle_ids` array |
| Lua → host | snapshot | `seq` and complete `apps` object mapping bundle IDs to state strings, omitted for an empty subscription |
| Lua → host | app.state | Increasing `seq`, `bundle_id` and `status` |
| Host → Lua | command | Unique `request_id`, `op` and `target`. `action` uses the handler table. `activate` and `hide` require a subscribed bundle |
| Host → Lua | inspect | Recheck `target` and send its state even if unchanged |
| Lua → host | result | Same `request_id`, boolean `accepted` and optional `reason` |
| Both | heartbeat | No additional fields |

The watcher starts before the snapshot. It reconciles all subscribed bundles
after events, including termination where only the PID can be trusted.
States are `stopped`, `background`, `focused`, `hidden` and `missing`.
A running app can have no windows. A command result alone cannot prove focus.
After five seconds without the desired change, the host requests one check
and allows one further second for the observation. It never retries a launch.
The snapshot can include `metadata` keyed by bundle ID with optional `name`
and `icon`. The icon ID identifies a PNG in the private
`~/.paperspoon/icons/` cache by bundle and version. State updates contain no
image bytes. If an automatic PNG is damaged, remove that cache entry and
reconnect to regenerate it.

## Ownership

```mermaid
flowchart LR
  subgraph Earlier
    Slot --> Queue --> Lookup[Provider resolves slot]
  end
  subgraph Current
    Book[Validated pages] --> View[Presented layout]
    View --> Tap[Capture and validate intent]
    Tap --> Local[Navigation and task gate]
    Tap --> Provider[App and mute worker]
    Tap --> Media[Shared playback session]
    Local --> View
    Media --> View
    Provider --> View
    View --> Sender[Frame sender]
    Video --> Sender
  end
```

The sender tracks the successfully presented client and viewport. A structural
change invalidates held actions. Cosmetic updates preserve them. PPFB cannot
confirm when a physical E-Ink refresh has finished.

Only the session tracks physical contact. The frame sender retains a copy of
the presentation for cosmetic redraws on the same connection and viewport.
Provider changes coalesce before rendering. Video, diagnostics and JPEGs
own the display until the application returns. Music updates only the deck.
