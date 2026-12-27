# PaperPad

PaperPad uses a Kindle as a Wi-Fi display and touch surface for a companion app.
PaperSpoon renders the application on the Mac. PaperPad displays the received
pixels and sends touch coordinates back. PaperView previews the same application
on a desktop.

## Build and run

### Build the Kindle package

Run the standard checks and build with the pinned Nix toolchain.

```sh
nix develop -c make check build verify
```

To use the optional Mr Boxington (MBX) compiler cache, run the same workflow
in the MBX shell.

```sh
nix develop .#mbx -c make check build verify
```

The verified static ARMv7 binary is written to
`kindle-extension/paperpad/bin/paperpad`.
See the [Kindle build guide](docs/containerless-kindle-build.md) for alternate
backends and cache management.

### Start PaperSpoon

```sh
cargo run --release -p paperspoon -- 5581 /tmp/paperspoon.log
```

PaperSpoon listens on TCP 5581 and answers discovery on UDP 5580. Keep the Mac
and Kindle on the same Wi-Fi network. Start PaperSpoon with `--no-forward-url`
when previewing controls without dispatching actions to Hammerspoon. The
[example Hammerspoon handler](tools/hammerspoon/init.example.lua) shows how to
wire up the application grid.

PaperSpoon opens the fullscreen operator console and requires a terminal on
both stdin and stdout. Use **Tab** and **Shift+Tab** to change groups, **arrows**
to select a button, and **Enter** to run it. You can also click a visible
button. **Esc** cancels a parameter editor. **F** toggles log follow and
**Q** or **Ctrl+C** exits. Focus the log to use **Page Up**, **Page Down**,
**Home**, **End**, and the left and right arrows. A `SIGKILL` cannot restore
terminal settings.

The on-screen log retains up to 5,000 messages. The persistent session log
and latency JSONL remain available for analysis.

Drag across the log to select text, then press **C** to copy it. Selection
pauses follow. **Esc** clears the selection and **F** resumes follow.
On macOS this uses the system clipboard. On other hosts, the terminal
must allow OSC 52 clipboard writes.

Now Playing appears on deck pages with a `now_playing` widget. Apple Music
requires macOS. Use `--now-playing-fake` for simulated playback.

### Preview an application deck

For automatic authorization of host tasks, [pair the Kindle over USB](docs/pairing.md).
Paired clients use mutual TLS on TCP 5582. Legacy clients keep TCP 5581
and cannot launch real catalog tasks.

```sh
nix develop -c cargo run -p paperspoon -- 5581 paperspoon.log \
  --deck=tools/paperspoon/examples/deck-workspace.toml \
  --deck-provider=fake --now-playing-fake --no-forward-url
```

Connect [PaperView](docs/paperview-development-workflow.md) with
`--interactive`. For real Mac state, follow the
[Deck setup guide](docs/paperspoon-deck.md) and switch to
`--deck-provider=hammerspoon`. Keep `--no-forward-url` until the connected
client and network are trusted. To return to the numbered grid, omit the deck
flags and move any default deck file aside before restarting.

Tap Music for the player or Dev for a simulated build. Ctrl+B returns
Home and Ctrl+Y follows the focused app. For a player-first deck, substitute
[`deck-now-playing.toml`](tools/paperspoon/examples/deck-now-playing.toml).
Tap **Music** for more controls or **Small** for cover only. A cover tap
opens Music on the Mac when real commands are enabled.

### Play Bad Apple

Put the 480 × 360 clip at `assets/badapple360p.mp4`, or pass
`--video-path=/path/to/clip.mp4`. Start PaperSpoon from the repository root
with FFmpeg on `PATH`. The Nix development shell includes FFmpeg.

Connect PaperView or PaperPad, then select **Video → Play Bayer**,
**Play blue noise**, or **Play threshold**. Playback targets 8 FPS by default.
**Pause / Resume**, **Stop**, and **Status** are in the same group. Pass `--video-full-width`
to enlarge the picture or `--video-rotate=90` to turn it clockwise.
For Kindle testing, launch
**PaperPad → Run Paperpad A2 (experimental)**. See the
[video preview workflow](docs/paperview-development-workflow.md#video-playback).

### Install or update the Kindle extension

Stop PaperPad with its on-screen **Exit** button before connecting the Kindle
over USB. Unlock the device, allow USB accessory access, and check that
`mtp-rs devices` lists it.

For a new installation, use the install command.

```sh
scripts/deploy-kindle-mtp.sh install
```

For an existing installation, use the update command.

```sh
scripts/deploy-kindle-mtp.sh update
```

The Kindle extension is installed at `/extensions/paperpad`. An update keeps
the previous binary as `bin/paperpad.previous`. Archive or remove the existing
rollback copy before a subsequent update. Both commands verify the transferred
files and publish the menu last.

### Launch from KUAL

Unplug USB and choose **PaperPad → Run Paperpad DU**. **Exit** works even if
PaperSpoon is disconnected. PaperPad also exits when Kindle goes to sleep. After
waking, launch it again from KUAL.

- **Run Paperpad DU** uses DU for binary updates and GC16 for grayscale.
- **Run Paperpad DU with PPFB v2** forces legacy Raw transport.
- **Run Paperpad GC16** uses GC16 for all remote updates.
- **Run Paperpad A2** and **Run Paperpad DU4** are experimental waveform modes.
  Pixel transitions outside their supported levels use GC16.

PaperPad uses native MXCFB display updates and exclusive evdev touch input. It
releases touch and removes the temporary discovery firewall rule on exit. The
**Exit** button restores the launch screen. When Kindle goes to sleep, its
firmware takes over the display.

While running, even when disconnected, PaperPad asks Kindle to reset its idle
timer once a minute. This uses more battery. Press the power button to sleep
manually, or tap **Exit** to let the normal idle timer run. If the firmware
rejects the request, PaperPad logs the failure and automatic sleep still works.

### Preview on the desktop

With PaperSpoon running, start:

```sh
cargo run -p paperview -- --host 127.0.0.1 --port 5581 --viewport 1272x1552
```

PaperView starts read-only. Add `--interactive` to send pointer input, or
`--save-dir DIR` to export a source-frame PNG using **S**. PaperSpoon serves a
single display client, so opening PaperView can replace the Kindle session.
See the [PaperView guide](docs/paperview-development-workflow.md) for preview and
Apple Music Now Playing setup.

## Connection settings

Compatible peers negotiate PPFB v3 with independent Zstandard level-1 frames
and per-frame Raw fallback. Automatic mode reconnects using PPFB v2 when a
legacy host closes the v3 handshake. The [PPFB v3 guide](docs/ppfb-v3.md)
describes explicit Raw and v2 modes and the wire format.

PaperPad discovers PaperSpoon over UDP by default. Use an explicit host on
networks that block discovery.

| Variable | Purpose |
| --- | --- |
| `PAPERPAD_COMPANION` | PaperSpoon host name or IP address |
| `PAPERPAD_COMPANION_PORT` | TCP port with an explicit host, defaults to 5581 |
| `PAPERPAD_TRANSPORT` | `auto`, `v2`, `v3-raw`, `v3-auto`, or `v3-zstd` |
| `PAPERPAD_MXCFB_WAVEFORM` | `du`, `gc16`, `a2`, or `du4` |
| `PAPERPAD_EXT_DIR` | Launcher extension directory |

On Kindle, the launcher writes `paperpad.status` and `paperpad.log` in the
extension directory.

## Project layout

| Path | Role |
| --- | --- |
| `src/` | Kindle runtime, input, and display backend |
| `crates/paper-protocol/` | Shared transport and framebuffer formats |
| `tools/paperspoon/` | Companion application and renderer |
| `tools/paperview/` | Desktop preview client |
| `kindle-extension/` | KUAL menu and launcher |

Completed plans and device notes are in [docs/archive](docs/archive/).
Historical compression measurements are in [docs/benchmarks](docs/benchmarks/).
