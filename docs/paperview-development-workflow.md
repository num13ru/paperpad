# PaperView local development workflow

This workflow previews PaperSpoon-owned PPFB frames in a native desktop window
without a Kindle. PaperView remains read-only by default: it does not render
application text or acquire Now Playing metadata. The explicit `--interactive`
mode can send viewport-relative PPFB pointer input for application testing.

## Conditions

- Use the fake provider on any supported host. Real Music requires macOS.
- Run both commands from the repository root after
  `cargo check -p paperview -p paperspoon` succeeds.
- Keep the PaperSpoon viewport set to **Auto** to use PaperView's negotiated
  dimensions. The examples use the Paperwhite 6 viewport, `1272x1624`.
- PaperSpoon serves one current PPFB client. Starting PaperView may replace a
  connected PaperPad session.
- Use `--no-forward-url` so application-UI experiments cannot open Hammerspoon
  action URLs.

If TCP port 5581 is already occupied, choose another nonzero port and use it in
both terminal commands.

## Deck walkthrough

Use the [PaperView pairing instructions](pairing.md#paperview) to test TLS
with a dedicated identity. The unpaired workflow below uses simulated tasks.

Use the [README launch example](../README.md#preview-an-application-deck)
in a terminal. For edit tests copy the workspace example to a disposable
file and pass that path to `--deck`. Leave any existing display session
alone until it is safe to replace. UDP discovery still uses port 5580 even
with a different TCP port. In a second terminal run

```sh
mkdir -p .tmp/deck-frames
nix develop -c cargo run -p paperview -- \
  --host 127.0.0.1 --port 5581 --viewport 1272x1624 \
  --interactive --save-dir .tmp/deck-frames
```

1. Use F1 to select kitty and F2 to focus. Check Dev appears. Ctrl+G
   arms the simulated build. Tap twice quickly and look for one result.
   Ctrl+O changes the simulated outcome. F7 disconnects or restores Lua.
2. Tap Music. Seek near either end, pause and wait, then resume.
   Change tracks using the fake media controls during a press and check
   the log for a cancelled seek. Tap Home and check the same build result.
3. Use F9 to change mute, F10 for unsupported output and F11 to change
   devices. F6 simulates refusal and F12 drops replies. Press S to export
   representative source frames. Check Follow resumes automatic selection.
4. Save malformed TOML and confirm the last working page remains usable.
   Correct the file and verify the replacement. Ctrl+R retries a read.
   Check video returns to the current page.

See the [verification record](deck-verification.md) for measured frame
counts. PaperView does not establish physical E-Ink refresh timing.

## Terminal 1: start PaperSpoon

Keep the two append-style logs outside the repository:

```sh
cargo run -p paperspoon -- \
  5581 \
  /private/tmp/paperspoon-paperview.log \
  --latency-log=/private/tmp/paperspoon-paperview-latency.jsonl \
  --no-forward-url
```

Leave the fullscreen console open. Its diagnostic buttons send frames to the
connected client.

## Deck preview

Instead of the first command, start with the
[action layout](../tools/paperspoon/examples/deck-actions.toml).

```sh
nix develop -c cargo run -p paperspoon -- 5581 paperspoon.log \
  --deck=tools/paperspoon/examples/deck-actions.toml --no-forward-url
```

Use the interactive client below. Tap **Prev** and check for
`button=1 semantic=media.previous dispatch=disabled`. The lower row is inert.
Swap slots 1 and 3 in a copy and restart with the copy. The same position now
logs `media.next`. For the app layout, quit PaperSpoon with **Q**, then run

```sh
nix develop -c cargo run -p paperspoon -- 5581 paperspoon.log \
  --deck=tools/paperspoon/examples/deck.toml --deck-provider=fake --no-forward-url
```

The fake provider uses labels until a custom PNG is supplied. Tap kitty twice
quickly. Expect one activation, an ellipsis and then a focus border. In the
PaperSpoon terminal, **F1** cycles through unique bundle IDs in sorted order
(initially Music), **F2** focuses, **F3** starts in the background,
**F4** stops, **F5** hides, **F6** toggles command refusal, **F7** disconnects
or reconnects, and **F8** marks the app missing. On a Mac keyboard you may
need **Fn**. Confirm that focusing Safari leaves a dot on kitty. Tap Safari
again to hide it. Change focus during video and return to the deck to see
the latest state.

For [live integration](paperspoon-deck.md), switch to
`--deck-provider=hammerspoon` with forwarding disabled first. Check icons,
switch apps with ⌘Tab and observe focus without touching the preview. Only
enable dispatch with a trusted client. Use an app you can safely quit for
cold launch and quit checks. Reload the Lua bridge during launch and verify
the app state recovers without a second command.

## Terminal 2: start PaperView

```sh
cargo run -p paperview -- \
  --host 127.0.0.1 \
  --port 5581 \
  --viewport 1272x1624 \
  --save-dir /private/tmp
```

PaperView should connect without blocking the window event loop. Its title
reports connection state, the most recent frame ID and pixel format, the view
mode, and the negotiated endpoint and viewport.

## Optional pointer input

Omit `--interactive` for the default read-only preview. Add it to the PaperView
command only when local application input is intentional:

```sh
cargo run -p paperview -- \
  --host 127.0.0.1 \
  --port 5581 \
  --viewport 1272x1624 \
  --interactive
```

Keep PaperSpoon's `--no-forward-url` flag for this workflow. In interactive
mode:

- The primary button sends existing PPFB Down/Up messages. Secondary buttons,
  clicks in Fit or zoom letterboxing, and clicks while disconnected are ignored.
- A primary drag is remote touch input. Use the keyboard bindings below for
  local zoom and pan.
- Focus loss, resize, scale-factor changes, and view-transform changes end an
  active contact once at its last valid source coordinate. A disconnect clears
  it without replaying input into the next session.
- The window title includes `input interactive`; reconnect creates a fresh
  pointer session.

## Exercise the same window

Select these actions one at a time in the PaperSpoon console:

- **Application → Show UI**
- **Gray8 → Gradient**
- **Gray8 → Bars**

The existing PaperView window should update after each valid frame.
**Show UI** exercises PaperSpoon's application renderer
and produces Mono1. Gradient and Bars use Gray8. Frame IDs in the title
should advance.

PaperSpoon rejects a diagnostic whose explicit dimensions differ from the
negotiated viewport and leaves the previous image unchanged.

## Inspect source pixels

Use only PaperView's presentation controls; they do not change PaperSpoon
layout or source pixels:

- `F`: aspect-preserving Fit with neutral letterboxing.
- `1`: one source pixel per physical window pixel.
- `2` or `4`: exact integer nearest-neighbor enlargement.
- Arrow keys: pan by 32 source pixels while in an integer zoom mode.
- `Home`: recenter the bounded source-pixel pan.
- `S`: save the current validated source frame as an 8-bit grayscale PNG.

At 1x, 2x and 4x, inspect binary Now Playing text and dithered artwork.
When the scaled source exceeds the window,
use the arrow keys to reach its edges. The title's pan coordinates make the
crop explicit.

`S` writes into the existing `--save-dir` with a deterministic name such as
`paperview-frame-00000000000000000042-gray8-1272x1624.png`. It refuses to
overwrite an existing path. A nonexistent or unwritable directory produces a
terminal error and leaves the displayed frame unchanged. The exported pixels
come from the retained PPFB frame, not the fitted or zoomed window surface.

An operating-system screenshot is useful for manual inspection but is not a
canonical source-frame fixture: window scaling, capture, and display color
management may affect it. Do not commit screenshots containing personal music
metadata or artwork.

## Video playback

Use the 480 × 360 Bad Apple MP4 in `assets/badapple360p.mp4` from the
repository root. Run the Terminal 1 command in `nix develop`, or make
`ffmpeg` available on `PATH` beforehand. For a different file of the same
dimensions, pass `--video-path=/path/to/clip.mp4` as one argument.
Use `--video-fps=8` to set the playback rate (1–30 FPS) and
`--video-threshold=128` to set the binary cutoff (0–255). These are the defaults.

Use `--video-full-width` to enlarge the video to the width of the viewport.
When height is the limiting dimension, the picture fits to height and stays
centered. Use `--video-rotate=90`, `--video-rotate=180`, or
`--video-rotate=270` for clockwise rotation. You can combine the flags in
the PaperSpoon command.

```sh
cargo run --release -p paperspoon -- 5581 /tmp/paperspoon-video.log \
  --no-forward-url --video-fps=10 --video-full-width --video-rotate=90
```

Start PaperView as above, optionally with `--transport v3-zstd
--transport-diagnostics` to measure receipt and decompression. Choose
**Video → Play Bayer** for 4 × 4 ordered dithering, **Play blue noise**
for static blue-noise dithering, or **Play threshold** for a fixed cutoff.
Blue noise uses a 512 × 512 threshold mask for pictures that fit within it
and a 1024 × 1024 mask for larger pictures. The mask is anchored to the video
and wraps at its edges. **Status** reports the current playback position and mode.
**Pause / Resume** freezes the clock. **Stop** and natural completion restore
the application grid. Switching modes, resizing the negotiated viewport, or
disconnecting ends the current run. Select a Play action to restart.

At 1272 × 1624, the default 480 × 360 picture starts at (396, 632) on a
white background. Full-width playback uses 1272 × 954 pixels, or
1218 × 1624 when rotated 90° or 270°. The host skips overdue frames and
sends independent full frames with the configured PPFB compression.
On macOS, pass `--video-audio` to play the file's audio through the system's
selected sound output. **Play**, **Pause / Resume**, and **Stop** control both
streams. PaperSpoon schedules video from the Mac's audio position and
assumes both tracks start together. Wireless audio latency and Kindle panel
refresh can affect the perceived sync.

```mermaid
flowchart LR
    App[Existing application renderers] --> Send[Shared frame sender]
    Video[FFmpeg] --> Playback[Playback clock and Mono1 canvas]
    Playback --> Send
    Send --> PPFB[PPFB v3]
    PPFB --> View[PaperView]
    PPFB --> Pad[PaperPad]
```

In the macOS PaperView run at 8 FPS, threshold playback finished in 219.13 s
and published 1,753 frames with zero host drops. Mean PPFB payload size was
1,242 bytes and PaperSpoon averaged 1.32 ms to encode each frame. PaperView
reported 8.00 received FPS during steady playback. The physical Paperwhite 6
also received both conversion modes at about 8 FPS and submitted A2 updates
inside the video region during steady playback. See the
[Kindle playback results](archive/mxcfb-device-evidence.md#bad-apple-a2-playback-2026-12-01).

## Adaptive Now Playing

Run these commands in separate terminals at the checkout root.

```sh
mkdir -p .tmp/m65-frames
nix develop -c cargo run -p paperspoon -- 5581 .tmp/m65.log \
  --deck=tools/paperspoon/examples/deck-now-playing.toml \
  --deck-provider=fake --now-playing-fake --no-forward-url
```

```sh
nix develop -c cargo run -p paperview -- \
  --host 127.0.0.1 --port 5581 --viewport 1272x1624 \
  --interactive --save-dir .tmp/m65-frames
```

1. On Wide, hold Pause. Only the button should invert. Release, resume,
   then seek near each endpoint. The stroke thickens while held.
2. Tap Music. Try Previous, Next, Shuffle and Repeat. Use **Test provider**
   to simulate Play, Pause, Next or Seek (seconds). The third track has no
   duration or artwork. Fail and Recover simulate a sampling failure.
   Slow and Normal change provider latency. Navigate during a delay.
3. Tap the cover once on each page. Look for three successful
   `command=OpenMusic` records in the host log. Small has no time updates.
   Tap Back to return to Wide. Use **S** to compare source frames.
4. **Music provider → Status** reports inactive until a player is visible.
   **Refresh** requests another sample and artwork from an initialized
   session. Neither control changes the display. Use **Application → Show UI**
   after diagnostics. The deck is the only music presentation. The
   system-wide MediaRemote snapshot and standalone live screen were removed.

### Apple Music

On a trusted network with a trusted client, use a real deck provider,
omit `--now-playing-fake` and remove `--no-forward-url` to allow media
commands. Allow Automation access for the host running PaperSpoon. The
widget observes Apple Music through AppleScript. Switching audio to another
app does not retarget it. Tap artwork or its placeholder to launch or focus
Music. A matching track is revealed when supported. Playback is unchanged.
The **Music provider** and **Test provider** panels appear only with
`--now-playing-fake`. Using `--deck-provider=fake` alone leaves both hidden.
A Mono1-only client supports the complete widget.

## Stop and clean up

Stop PaperView with its close button or `Ctrl-C` in Terminal 2, then stop
PaperSpoon with `Ctrl-C` in Terminal 1. Remove the temporary host logs when they
are no longer needed:

```sh
rm -f \
  /private/tmp/paperspoon-paperview.log \
  /private/tmp/paperspoon-paperview-latency.jsonl
```

Remove any exported PNG by its exact reported path when it is no longer
needed; avoid committing personal Now Playing metadata or artwork.

This workflow has been exercised on macOS Apple Silicon for native window
connection, frame rendering, keyboard zoom, read-only mouse behavior, and
interactive pointer mapping across Fit, 1x, 2x, 4x, disconnect, and reconnect.
Linux X11/Wayland and Windows remain unverified.
