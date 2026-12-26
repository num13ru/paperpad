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

## M6.5 · Adaptive Now Playing

Started at `0dab045f0dc2ecf37337cdae9868df6013b40e91` with three untracked
plans and 188 passing PaperSpoon tests. Removed Start, Stop, Snapshot, both
Gray8 music renderers, live pointer interception, the render worker,
MediaRemote, its helper argument and the preview executable.

```mermaid
flowchart LR
  subgraph Before
    M[Music] --> L[Live renderer] --> F[Frame sender]
    M --> P[Embedded projection] --> A[Application] --> F
    S[System snapshot] --> F
  end
  subgraph After
    R[Shared playback session] --> W[Widget layout and artwork]
    W --> G[Application renderer] --> O[Frame sender]
    W --> H[Presented hit regions] --> I[Validated input] --> R
  end
```

### Layout and input

Renderer tests used 1272 × 1624, fixed playback time, the fake provider's
First Light artwork and a placeholder. The two 596 × 278 layouts produced
identical widget PNGs.

| Grid | Span | Pixels | Visible content |
|---|---|---|---|
| 4 × 4 | 1 × 1 | 278 × 278 | Cover only |
| 4 × 4 | 1 × 2 | 278 × 596 | Cover above title and artist |
| 4 × 4 | 2 × 1 | 596 × 278 | Cover, title, artist, Play/Pause |
| 8 × 8 | 4 × 2 | 596 × 278 | Same compact player |
| 6 × 6 | 4 × 2 | 808 × 384 | Compact player with timeline and times |
| 4 × 4 | 4 × 2 | 1232 × 596 | Album, full-width timeline, times and three transport buttons |
| 4 × 4 | 2 × 4 | 596 × 1232 | Stacked player with Shuffle and Repeat |
| 4 × 4 | 4 × 3 | 1232 × 914 | Expanded player with both modes and a free navigation row |

The original workspace Play/Pause and Seek presses each changed 991,380
pixels in a 1230 × 806 box. The same fixture now changes 33,282 pixels for
Play/Pause and 4,808 for Seek. The following separate 4 × 3 fixture starts
at 12 seconds of 180. Each Down and its matching Up before the provider
reply have equal counts in opposite directions. Cancellation restores
the original frame. Counts exclude row padding.

| Isolated event | Changed pixels | Enclosing box | Box area in pixels |
|---|---:|---|---:|
| Previous, Pause or Next press or release | 33,282 | 387 × 86 | 33,282 |
| Shuffle or Repeat press or release | 50,740 | 590 × 86 | 50,740 |
| Seek press or release | 5,124 | 1200 × 20 | 24,000 |
| Confirmed Pause | 504 | 67 × 22 | 1,474 |
| Confirmed Shuffle | 413 | 120 × 17 | 2,040 |
| Confirmed Repeat | 901 | 119 × 22 | 2,618 |
| One-second advance | 313 | 1166 × 75 | 87,450 |
| Seek to end | 11,726 | 1198 × 75 | 89,850 |
| Late solid artwork during Seek | 299,204 | 548 × 548 | 300,304 |
| Cover Down or Up | 0 | None | 0 |

Each changed frame encoded as one 258,244-byte raw PPFB v2 message.
Cover feedback required zero frames or bytes. Pixel counts cannot predict
physical MXCFB regions or waveforms. The 1× comparison showed ordered dots
in gradients where Gray8 had smoother tones. Text and controls remain
binary. Unsupported metadata glyphs render as `?`.

Regenerate the matrix, press frames and pixel counts from the root.

```sh
mkdir -p .tmp/m65-frames
nix develop -c env PAPERSPOON_TEST_FRAMES=../../.tmp/m65-frames \
  cargo test -p paperspoon --lib ui::player -- --nocapture --test-threads=1
```

Local captures include `.tmp/m65-frames/widget-4-4x2.png`,
`widget-4-2x4.png`, `Pause.png`, `Seek.png` and `unknown.png`.
The original `live-rest.png` and `grid-play.png` predate removal.

### Headless PaperView

An isolated listener on 127.0.0.1:5581 and a separate PaperView decoder
and PNG exporter used PPFB v2, Mono1 only, no compression, both fake
providers and disabled forwarding. The workspace runs used the unchanged
`deck-workspace.toml`, First Light, 1000 ms cadence and 60-second windows
after warm-up. The cover-only window used the new example.

| State | Baseline frames / bytes | M6.5 frames / bytes |
|---|---:|---:|
| Playing | 58 / 14,978,152 | 59 / 15,236,396 |
| Paused | 0 / 0 | 0 / 0 |
| Hidden | 0 / 0 | 0 / 0 |
| Cover only | No baseline | 0 / 0 |

The workspace log recorded one provider start and one 444 px artwork
preparation. The example walkthrough recorded one simulated OpenMusic per
page, Pause, resume, a seek to 0.599 seconds, Previous, Next, Shuffle and
Repeat. Tests also exercised stale artwork, repeated track IDs, remapping
during a hold, delayed command cancellation, failure and recovery, duplicate
widgets and video restoration.

All 184 PaperSpoon tests passed. Formatting, workspace checks, example
builds, deslop-please and static ARMv7 verification passed. The unchanged
Kindle build warned about an unused method and a function cast.

The macOS script compiled against the Music dictionary. A recording test
covered activation failure and retry. The native PaperView window and real
Music launch, focus and reveal were not exercised. USB inventory found no
MTP device. No deployment, Kindle input or physical refresh test ran.
