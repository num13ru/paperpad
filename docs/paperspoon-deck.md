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
| Host → Lua | command | Unique `request_id`, `op` and `target`. The action operation uses the local handler table |
| Lua → host | result | Same `request_id`, boolean `accepted` and optional `reason` |
| Both | heartbeat | No additional fields |

The watcher starts before the snapshot. It reconciles all subscribed bundles
after events, including termination where only the PID can be trusted.
States are `stopped`, `background`, `focused`, `hidden` and `missing`.
A running app can have no windows. A command result alone cannot prove focus.

## Ownership

```text
Before
  static labels → application renderer
  button numbers → action switch → URL

Deck
  validated slots → shared deck snapshot ← provider worker ↔ Lua or fake
          ↓                  ↓                     ↑
    session hit test    frame sender          bounded command queue
          └────────────────────────────────────────┘
```

Only the session tracks physical contact. The frame sender retains a copy of
the presentation for cosmetic redraws on the same connection and viewport.
Provider changes coalesce before rendering. Video and Now Playing retain
ownership of the display until the application screen returns.
