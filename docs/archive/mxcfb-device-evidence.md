# Paperwhite 6 framebuffer evidence

## Nonexclusive evdev event trace (2026-11-13)

The deployed trace binary independently matched the host artifact at SHA-256
`86d4f053ff475b148969c2d3a96360cef95b8be94b6d849b0ec67d6d118b1608`.
The operator launched **Trace input events (15s; tap)** and made ordered
single-finger taps near top-left, center, and bottom-right. The diagnostic
opened the capability-selected `pt_mt` device without `EVIOCGRAB`.

The retrieved cumulative log SHA-256 is
`275fcd92ec4fe6ac64dd1b652f7411c49d58b02cd01567039524086928aa1fb9`.
Its second trace block, dated `Fri Nov 13 18:57:22 GMT+3:0100 2026`, captured
three complete primary contacts centered approximately at `(215,180)`,
`(639,810)`, and `(1149,1480)`. This ordering establishes that raw X increases
left-to-right and raw Y increases top-to-bottom in the tested portrait
orientation. The evdev ranges therefore map one-to-one to the 1272×1696
physical coordinate space for this orientation; no swap or inversion was
observed.

Each observed contact used the type-B multitouch sequence below:

1. `ABS_MT_TRACKING_ID=0`, followed by X/Y and sometimes
   `ABS_MT_TOUCH_MAJOR`, then `SYN_REPORT`;
2. zero or more position/touch-major changes, each committed by `SYN_REPORT`;
3. `ABS_MT_TRACKING_ID=-1`, then `SYN_REPORT` for release.

The device reused tracking ID 0 for later contacts. It emitted no `BTN_TOUCH`,
`BTN_TOOL_FINGER`, `SYN_MT_REPORT`, or `ABS_MT_SLOT` record in these
single-contact traces; slot 0 is the implicit initial slot. The capability
probe still establishes support for slots 0 and 1. No `SYN_DROPPED` or
secondary-contact sequence was exercised.

Because the trace was deliberately nonexclusive and created no X11 window, the
operator saw the original Kindle UI and the same taps invoked that UI. Neither
of two trace blocks contains the normal completion/footer line, and a later MTP
size check showed the log stable at 133,386 bytes. Do not describe this as a
successfully bounded KUAL completion: the raw contacts were captured, but the
underlying UI interaction terminated or detached the diagnostic lifecycle.
This result confirms shared delivery without a grab and shows that a future
interactive trace needs lifecycle isolation if its completion itself matters.
It does not establish `EVIOCGRAB` safety.

## Read-only evdev capability probe (2026-11-13)

The deployed ARM binary was independently read back before the run and matched
the host artifact at SHA-256
`733ba1d2808391db4e8d8a1e093c82e82711ddb6f0fb8dffb7a79add7f54eea0`.
The operator ran **Inspect input devices** through KUAL. The latest block in the
retrieved cumulative log is dated `Fri Nov 13 18:43:30 GMT+3:0100 2026`, reports
`event reads=false eviocgrab=false`, and ended with probe exit status 0. The
retrieved log SHA-256 is
`9c591b88826cfe78478c856949725e38493f9e336b30af76934382d7878a99d5`.

The probe found two readable event nodes:

- `/dev/input/event0`, `bd71828-pwrkey`, exposes `EV_SYN` and `EV_KEY` and is
  not a touch candidate.
- `/dev/input/event1`, `pt_mt`, has the direct-input property and exposes
  `EV_SYN`, `EV_KEY`, `EV_REL`, and `EV_ABS`. It exposes no `BTN_TOUCH` or
  `BTN_TOOL_FINGER`, but it has a complete multitouch capability set.

`pt_mt` reported these absolute axes; every reported fuzz, flat, and resolution
value was zero:

| Axis | Range |
| --- | --- |
| `ABS_MT_SLOT` | 0..1 |
| `ABS_MT_TOUCH_MAJOR` (`0x30`) | 0..255 |
| `ABS_MT_POSITION_X` | 0..1271 |
| `ABS_MT_POSITION_Y` | 0..1695 |
| `ABS_MT_TOOL_TYPE` (`0x37`) | 0..2 |
| `ABS_MT_TRACKING_ID` | 0..65535 |

The position ranges numerically match the validated 1272×1696 framebuffer.
Capability metadata alone does not establish axis orientation, inversion,
rotation, touch/release encoding, `SYN_REPORT` grouping, slot transition order,
secondary-contact behavior, or whether `EVIOCGRAB` is safe. No event records
were read and no exclusive grab was requested in this run.

The separately retrieved launcher status file SHA-256 is
`86d5c79e6082ec9b83e0e795f4daba78ebca99a5a16087dab2cc19fec8fd6336`,
but its `STOPPED status=143 reason=watchdog` value belongs to the preceding
normal PaperPad launch. The standalone capability probe does not update that
status file, so it is not probe-result evidence.

## Backgroundless InputOutput occlusion trial (2026-11-13)

The deployed ARM binary was independently read back over MTP before the run and
matched the host artifact at SHA-256
`a4530f3a069f69d41ce32c3a824ac2d445b0bc750c41efa845b63511b2da3779`.
The preceding InputOnly build allowed the Kindle shelf to repaint sharply over
an already rendered PaperSpoon grid after the one-shot startup reassertion.

This build replaced that input window with a full-screen X11 InputOutput window
that requests no background pixel or pixmap and creates no graphics context.
PaperSpoon still owns application pixels and PaperPad still presents them only
through MXCFB; the X11 window owns stacking, clipping, touch, and Expose
notification. The operator reported the requested physical validation sequence
passed: PaperSpoon grid interaction remained usable, the delayed Kindle shelf
did not reappear over it, and local Exit completed normally.

MTP was unavailable after the run, so no post-run Kindle log or status snapshot
was retrieved. The visual result is operator evidence tied to the pre-run
readback checksum; this entry does not claim log-confirmed window class, dirty
update rectangles, or timing.

## Marker-specific completion and restoration trial (2026-10-26)

The deployed ARM binary was independently read back over MTP and matched the
host artifact at SHA-256
`01a8593f9b76e837ea13812d8615bbd4cfdf1b4e71454038a0d3a27d698c552c`.
The retrieved cumulative log has SHA-256
`4d054cf9e936542fd92e0f739fe413551e927f6b70d88d7f873c659658285c4a`;
the final status file has SHA-256
`2fead5455234aee9d2909f8525bc5dab7bc5190893b73ddc8681f97309cc15b1`
and reports `STOPPED status=0 reason=process_exit`.

All nine marker-specific launches completed all 12 measured samples, for 108
of 108 samples. No launch reported a missing or foreign marker, immediate
return, timeout-range wait, or cleanup failure. Every launch restored the
2,157,312-byte framebuffer snapshot and submitted a full-screen GC16 cleanup
refresh whose marker-specific wait took approximately 251 ms. The operator
confirmed that the original screen visibly returned after every benchmark.

The latest completed run for each requested waveform was:

| Requested waveform | Kernel-timed throughput | p50 | p95 / max |
| --- | ---: | ---: | ---: |
| A2 | 9.006 updates/s | 106.337 ms | 121.368 ms |
| DU4 | 6.836 updates/s | 144.166 ms | 153.626 ms |
| DU | 6.707 updates/s | 151.797 ms | 158.576 ms |
| GC16 | 3.718 updates/s | 271.397 ms | 275.620 ms |

Every sample exceeded the 16.667 ms software budget for 60 updates/s. These
figures time serialized full-viewport submissions and marker-specific kernel
waits; they are not camera-verified visual FPS. The waveform names describe
PaperPad's requests, not independently observed panel state. In particular,
the matching driver may substitute full GLR16 for a sufficiently large DU
request. The maintained interpretation and current compact results are in
[`mxcfb-benchmarks.md`](mxcfb-benchmarks.md).

## InputOnly marker-contention trial (2026-10-25)

The deployed ARM binary read back over MTP matched the host artifact at
SHA-256 `54571e4922115e50f575ee46fbcaf6d1c13c229974867aa92a0bca9869553107`.
The retrieved cumulative log has SHA-256
`b312a6f02063a8b51fa7a9a0b2fa7602a7913f6d59fd742d4e0c864aeee4ecf0`;
the status file has SHA-256
`a1a81a1df41da6d7e608a414e63dc894191e4ac0eae0a49532d35aaf125f7ddd`
and reports `STOPPED status=1 reason=process_exit`.

Every new run logged `class=input-only`. Operator observation found that the
earlier X11/event flicker disappeared, while the log retained core-X11
`ButtonPress`/`ButtonRelease` events and a local Exit at `(719,1667)`. The
benchmarks did not complete: each stopped after zero to two samples because
the global wait-any completion store returned foreign markers or omitted the
submitted marker across its bounded retries. This confirms global marker
contention, not a zero-FPS result. After exit, the final direct-framebuffer
image remained visible because destroying an InputOnly window creates no X11
damage that would repaint the underlying screen. The marker-specific wait and
snapshot restoration implemented in the following iteration were not yet
deployed when this evidence was recorded.

## Four-mode completion benchmark trial (2026-10-25)

The deployed benchmark binary was read back over MTP and matched the host ARM
artifact at SHA-256
`280b0c9bb2e51ae02c77ae93118023e6f6f2f2afcb73e6ff466193c3483cc3a6`.
The retrieved cumulative Kindle log has SHA-256
`aa768f3b0c5ceeb6f00f94a223d95156eacc8e8b252e362cd190233a45fdddc1`;
the final status file hashes to
`a1a81a1df41da6d7e608a414e63dc894191e4ac0eae0a49532d35aaf125f7ddd`.

The operator launched all four 12-frame KUAL actions. A2, DU, DU4, and GC16
each passed the wait-any feature query and configured the expected 1272 x 1624
remote region. Only DU4 completed: 12 samples in 1,724,235 microseconds,
6.959 updates/s end to end, 139,444-microsecond p50, and
157,400-microsecond p95 and maximum. Every DU4 sample exceeded the 16,667
microsecond 60 FPS budget, so `software_60fps_budget_met=false`; no camera
evidence exists, so `visual_60fps_verified=false`.

A2, DU, and GC16 each drained an unrelated completion marker while waiting for
the local system-strip marker, then received zero markers on the first wait for
their warmup frame and exited with status 1 before recording a sample. GC16
was the final action, so the retrieved KUAL status was
`STOPPED status=1 reason=process_exit`. These are incomplete benchmarks, not
zero-FPS measurements.

Amazon's matching `Kindle_src_5.17.1.0.4_4351970007` GPL archive confirms in
`hwtcon_extra_feature.c` that wait-any blocks for at most 2,000 ms and returns
zero bytes when no markers are stored by then. It also confirms that large DU
requests are automatically changed to full GLR16 unless global fast mode is
enabled, while fast mode bypasses completion-marker storage. The benchmark was
subsequently changed to retry zero-byte waits up to a total eight-second bound,
polling local Exit between waits and continuing to require the exact submitted
marker. That retry change has host tests but no physical-device result yet.

## Read-only mapping check (2026-09-26)

The deployed probe binary was read back over MTP and matched the host artifact
at SHA-256 `d74b5b0118e23e68494939073eb658abeecff6a2f9fb68c691c58e168f96e947`.
The latest **Inspect framebuffer metadata** log block reported the geometry
below, `read-only mmap accepted length=2157312`, and probe exit status 0. The
KUAL status file reported `STOPPED status=0 reason=process_exit`. The probe
mapped the validated visible span with `PROT_READ`, then unmapped it without
reading pixel bytes. This verifies that this mapping operation was accepted
on this device; pixel access, byte polarity, framebuffer writes, and e-ink
update submission remain unverified.

## Read-only boundary-byte check (2026-09-26)

The deployed binary again matched the host artifact, this time at SHA-256
`e8a57d826c4ab0d2063d4ed0211363fef0281113866787a2450ed522a798698c`.
The latest probe log reported
`read-only mmap and boundary-byte reads accepted length=2157312` and exit
status 0. The KUAL status file reported `STOPPED status=0 reason=process_exit`.
This verifies that the first and last bytes of the mapped visible span were
readable on this device. Their values were neither logged nor interpreted;
pixel polarity, writes, and panel refresh remain unverified.

## Writable mapping check without writes (2026-09-26)

The deployed probe binary matched the host artifact at SHA-256
`ab597e85e93190c837c353102cc1eda1a70d0e18cc0699fd068941505b5532c6`.
The latest probe log reported
`writable mmap accepted without pixel writes length=2157312` and exit
status 0. The KUAL status file reported `STOPPED status=0 reason=process_exit`.
The probe opened `/dev/fb0` read-write, mapped the validated visible span with
`PROT_READ | PROT_WRITE` and `MAP_SHARED`, then unmapped it without accessing
pixel bytes through that mapping. This verifies mapping permission, not a
framebuffer write, color polarity, or e-ink update submission.

## Read-only HWTCON panel-info query (2026-09-26)

The deployed probe binary matched the host artifact at SHA-256
`a0681232b6e682bb768bdc98ce75a332a75ac6ceb82498aedac45aceb4d90be5`.
The latest probe log reported `read-only GET_PANEL_INFO_MTK accepted` and exit
status 0. The KUAL status file reported `STOPPED status=0 reason=process_exit`.
The ioctl request and 112-byte C layout came from the pinned FBInk
`hwtcon_ioctl_cmd.h` transcription attributed to PW6 FW 5.17.1.0.4. The
returned bytes were discarded. This verifies acceptance of this read-only
query on this device, not the HWTCON update-data layout, update submission,
or physical panel output.

Read-only `--inspect-framebuffer` probe run on the project's Paperwhite 6
(Sangria / Bellatrix4, FW 5.17.1.0.4) on 2026-09-26. The deployed binary was
read back over MTP and matched the host artifact's SHA-256:
`c526ca10a6e041d2e565c09b5b5bc8a7b02f7b3b1c3627caee36afd8b1e8517f`.
The launcher log for the legacy extension records the probe exiting with status 0.

Kernel-reported values:

| Field | Value |
| --- | --- |
| Kernel | `5.15.41-lab126` |
| `/proc/fb`, fixed ID | `hwtcon_v2` |
| Visible resolution | 1272 × 1696 |
| Virtual resolution | 1272 × 3392 |
| Offset | (0, 0) |
| Bits per pixel | 8 |
| Grayscale | 1 |
| Fixed type, visual | 0, 1 |
| Line length | 1272 bytes |
| Framebuffer memory length | 4,314,624 bytes |
| Red, green, blue fields | each offset 0, length 8, `msb_right` 0 |
| Alpha field | offset 0, length 0 |

The reported memory length equals `line_length × virtual_height`. The visible
height also equals the current 1624-pixel remote viewport plus PaperPad's
72-pixel local Exit strip. These are observations, not permission to hard-code
the resolution, stride, or format; future runs must still query them.

The Linux UAPI names fixed visual value 1 `FB_VISUAL_MONO10`, but the probe did
not write pixels, so actual byte-to-panel polarity remains physically
unverified. The `hwtcon_v2` driver identity means classic Freescale MXCFB
update structures must not be assumed. [FBInk's MediaTek Kindle header](https://github.com/NiLuJe/FBInk/blob/886f25f13368859ad8a899b88d04c26e19cda32e/eink/mtk-kindle.h)
states that it was updated from the PW6 kernel for FW 5.17.1.0.4; it is a
promising ABI reference, not a substitute for testing each operation on this
device.

## Experimental MXCFB runtime trial (2026-09-26)

The operator reported this regression sequence on the Paperwhite 6: launched
PaperPad MXCFB, saw the grid, tapped grid buttons, confirmed the resulting
actions were received in PaperSpoon, and exited with the in-window Exit button.
The deployed binary was read back over MTP and matched the host
ARM artifact at SHA-256
`0b8df0d7d1faaca41984b483f1610cd3e8617319bdbe367b68d0290a6651b20c`.
The retrieved log contains two MXCFB runs. In the latest run, the 1272 × 1696
X11 input window matched the 8-bit `hwtcon_v2` framebuffer (1272-byte stride).
The kernel accepted an Exit-strip update for `(0,1624 1272x72)` and one remote
frame update for `(0,0 1272x1624)`. PaperSpoon discovery and connection
succeeded; X11 delivered button press/release events and PaperPad queued
viewport-relative pointer events. A tap at `(719,1667)` activated the local
Exit action. The X11 window was unmapped and destroyed, the binary exited with
status 0, and the KUAL status file reported `STOPPED status=0
reason=process_exit`. The first MXCFB run also submitted Exit and remote
updates and exited normally after a local Exit tap; discovery initially retried
before connecting.

The operator report establishes the visible grid, grid-to-PaperSpoon action
flow, and usable local Exit for this run. The Kindle log independently confirms
update submission and X11 pointer queuing; PaperSpoon action receipt is based
on the operator's observation, not a retrieved PaperSpoon log. Neither source
measures exact panel pixels or update-completion timing. At that point, no
captured evidence isolated black/white
polarity, the rightmost and bottom remote pixels, replacement frames within
one run, reconnection, X11 repaint interference, or sleep/wake behavior.

## Manual diagnostic-frame validation (2026-09-26)

The operator reported manual validation on the same Paperwhite 6 and ran
PaperSpoon with `./target/release/paperspoon 5581 /tmp/paperspoon-mxcfb.log`.
The deployed binary was read back over MTP and again matched the host artifact
at SHA-256
`0b8df0d7d1faaca41984b483f1610cd3e8617319bdbe367b68d0290a6651b20c`.
The first 24 lines of the PaperSpoon log have SHA-256
`254cdb615f6234bb54565e2d8dffcb831b5ba8ca28bb85bc9a9d6caac7c2e765`;
the retrieved Kindle log has SHA-256
`0099260e7e8faa88bd57beef9721e8af7bb4ec6d2b07d171d8678bb4a3414eea`.

PaperSpoon logged three `Hello` sessions, with diagnostic frames sent in this
order: `corners`, `border`, `border`, `checkerboard`, `horizontal`, `black`,
`black`, `white`. All used the 1272 × 1624 viewport. The Kindle log records
three MXCFB runs with matching remote frame IDs 1–9 accepted for the
`(0,0 1272x1624)` region, and a separate local Exit-strip submission in each
run. The first two runs ended at the 90-second watchdog (`status=143`); the
last run logged a local Exit activation and ended with `status=0`, matching
the KUAL status file's `STOPPED status=0 reason=process_exit`.

This is evidence of repeated frame delivery, update submission, and the final
Exit path. The operator reports that the frame sequence and grid behavior
looked the same as their X11 experience. They also clarified that the
reconnects were new PaperPad sessions after watchdog endings, not an
in-process reconnect.
The subsequently appended PaperSpoon log records six grid-button semantic
actions (button IDs 4–9) with `dispatch=forwarded`. MTP was unavailable when
checked after those additional runs, so no newer Kindle log or status was
retrieved for the grid-action sequence.

The report and logs establish the tested frame sequence and grid interaction,
but do not isolate exact edge pixels or polarity. Mismatched-frame rejection,
in-process reconnect, and sleep/wake or X11 repaint behavior remain unverified.

## Final host and artifact audit (2026-09-26)

`make check`, `make build verify`, and `git diff --check origin/master...HEAD`
passed on the branch. Two consecutive ARM builds produced the same static ELF
at SHA-256 `cd4c95b83c49b159f917f7d8162bd270a70d4a6d7adba8377a783fec9b207429`.
This full-file hash differs from the device-tested binary's hash recorded
above. The only Rust-source changes since that run were comments; no
executable Rust code changed between that revision and this audit.

For a stronger artifact comparison, temporary copies of both binaries were
fully stripped with `arm-linux-gnueabihf-strip --strip-all`; both then hashed
to `157247dbbe862d1b6aee0b196749fee6bb662b5e7e2e1535d7ad4f1b4387613e`.
Their `.text` and `.rodata` sections also matched independently. The current
unstripped artifact was not redeployed or physically rerun; its full-file hash
must not be substituted for the hash recorded for the actual Kindle trial.

## Gray8 generated-frame validation (2026-09-27)

The operator reported the generated Gray8 checkpoint verified on the same
Paperwhite 6 through the experimental MXCFB backend. The deployed PaperPad
binary matched the host artifact at SHA-256
`1f4c28415d15e5267e9ddb05b0c26fb149aedab1a8d82507428c88f3227be3d9`.
This establishes that a generated Gray8 frame was visibly presented through
the negotiated Gray8 path; it does not establish that all 256 values are
individually distinguishable on the panel.

One host send reported `Broken pipe` immediately after PaperPad disconnected.
The corresponding device run had reached the 90-second watchdog and ended with
status 143. The error did not reproduce: later Gray8 sends succeeded, and a
subsequent run ended through the local Exit control with status 0. The available
evidence therefore does not identify a Gray8 encoding or presentation fault,
but it also does not rule out unrelated transport disconnects.

## Arbitrary-path JPEG validation (2026-09-28)

After PaperSpoon gained `frame jpeg <path>`, the operator reported the
checkpoint verified on the physical device. JPEG decoding, grayscale
conversion, resizing, and letterboxing occur in PaperSpoon; only the resulting
PPFB Gray8 pixels cross the network. The PaperPad binary remained unchanged at
the SHA-256 recorded above.

The report establishes successful operator acceptance of one arbitrary-path
JPEG flow on the device. The exact source path and separate observations for
EXIF orientation, aspect ratio, centering, polarity, midtone detail, cached
reconnect, and Exit-strip isolation were not reported, so those details are not
claimed as independently evidenced by this entry. Host tests cover contain
scaling, white letterboxing, malformed and missing files, retained-pixel
reconnects, and connection/viewport races.

## Phase 2 runtime extraction smoke verification (2026-11-14)

The Phase 2 PaperPad build was deployed to the Paperwhite 6 after host checks,
ARMv7 musl build, and static verification passed. Independent MTP readback
matched the host artifact at SHA-256
`34b4f8330d9f135e632ad790d30141c430376f72ff063a7270927f42f58491ff`.
The operator subsequently reported the build verified on device.

No detailed device checklist or new runtime logs accompanied that report, so
this entry records smoke acceptance only. It does not establish native evdev
input or X11-free screen ownership; this intermediate build still uses X11 for
event delivery and window lifecycle.

## Dormant evdev decoder build smoke verification (2026-11-14)

The first Phase 3 decoder build passed host checks, ARMv7 musl build, and static
verification before deployment. Independent MTP readback matched the host
artifact at SHA-256
`bc7a01667e43eb116524a5923f7b51232d126ba39e994bd59b79f8d3caffe06e`.
The operator subsequently reported the build verified on device.

The decoder was not connected to normal input in this build, so this report
establishes only that the preparatory code did not break the existing X11-driven
runtime smoke test. Native evdev event delivery, cancellation, and device-loss
behavior remain unverified on hardware.

## Dormant evdev reader build smoke verification (2026-11-14)

The nonblocking reader build passed the full host suite, ARMv7 musl build, and
static verification before deployment. Independent MTP readback matched the
host artifact at SHA-256
`0f9abbde9b1730a14e63fe0666f9a257240595ca8d70d7250b1b060784b6d619`.
The operator subsequently reported the build verified on device.

Normal startup did not open the reader in this build. This report therefore
establishes only an existing-runtime smoke check; capability selection,
nonblocking reads, decoded pointer delivery, and cancellation remain unverified
on hardware.

## Native evdev runtime integration (2026-11-14)

The normal PaperPad build passed the full host suite, ARMv7 musl build, and
static verification before deployment. Independent MTP readback matched the
host artifact at SHA-256
`d248b776e12b00b9cb5bd15cb0a8cd69449d51287889da0b77ad5b88991d8500`.
The operator then verified the run on the Paperwhite 6.

The retrieved device log records the capability-selected `pt_mt` reader opened
at `/dev/input/event1`, axis ranges `0..1271` and `0..1695`, screen geometry
1272 x 1696, and `eviocgrab=false`. It records primary evdev Press/Release pairs
queued to PaperSpoon while corresponding core-X11 button events were logged as
ignored. The final evdev contact reached the device-local Exit strip and was
followed by MXCFB restoration of the 2,157,312-byte framebuffer snapshot.

This establishes the primary nonexclusive native-input path, suppression of
duplicate X11 dispatch, remote pointer forwarding, local Exit, and normal
framebuffer restoration for this run. It does not establish viewport-edge
accuracy, secondary-contact cancellation, descriptor-loss recovery, exclusive
grab behavior, or X11-free screen ownership.

## Native-input benchmark completion sweep (2026-11-14)

The benchmark-local native-input build passed the full host suite, ARMv7 musl
build, and static verification. Independent MTP readback matched the host
artifact at SHA-256
`1710d85c72a94a061635de09e69a7db2413adfb9587be876d5fff60d08573d60`.
The operator then ran all seven KUAL benchmark actions.

The retrieved device log records successful GC16, DU4, DU, full-viewport A2,
and 64 x 64, 256 x 256, and 512 x 512 A2 launches. Every launch opened the
capability-selected `/dev/input/event1` reader without `EVIOCGRAB`, completed
all 12 measured samples, exited with status 0, and restored the 2,157,312-byte
framebuffer snapshot. This establishes 84 of 84 normal-completion samples with
native input initialized; the latest compact timings are in
[`mxcfb-benchmarks.md`](mxcfb-benchmarks.md).

No benchmark run logged an evdev pointer record or an early stop. This sweep
therefore does not establish benchmark-local Exit, ignored X11 duplicates
during a benchmark contact, or signal-stop cleanup.

## Framebuffer-derived startup geometry (2026-11-14)

The geometry-first MXCFB build passed the full host suite, ARMv7 musl build,
and static verification. Independent MTP readback matched the host artifact at
SHA-256
`3e3db7aca40a0b4a49c6cd024971354b59e4f58984be992fe6b6a8302bc3f905`.

The operator verified the normal MXCFB launch. The retrieved log records
`MXCFB startup metadata validated width=1272 height=1696 source=/dev/fb0`
before the X11 connection, followed by a matching 1272 x 1696 ownership window,
evdev reader, and read-write framebuffer backend. An application touch was
forwarded, the device-local Exit activated, the 2,157,312-byte snapshot was
restored, and the binary exited with status 0.

This establishes framebuffer-derived startup geometry and mismatch-checked X11
ownership for this run. It does not establish screen ownership without X11 or
recovery after forced termination.

## Graceful TERM cleanup (2026-11-14)

The normal-runtime signal build passed the full host suite, ARMv7 musl build,
and static verification. Independent MTP readback matched the host artifact at
SHA-256
`511e479fbb8d90361bc9839feb176248148c334ef1a33b00e1e2fd5b37f27b6e`.

The operator ran **Test MXCFB TERM cleanup (15s)** and confirmed visible
restoration and post-run Kindle usability. The retrieved log records the
launcher sending `TERM` to PID 7440 at its 15-second deadline, PaperPad
acknowledging graceful signal shutdown, restoration of the 2,157,312-byte
snapshot, binary status 0, and watchdog end reason. No forced `KILL` was sent.

This establishes normal MXCFB cleanup after launcher-forwarded `TERM` while the
X11 ownership window remains. It does not establish cleanup after `SIGKILL`, a
kernel hang, power loss, or a no-X11 run.

## Bounded no-X11 ownership trial (2026-11-14)

The bounded ownership-trial build passed the full host suite, ARMv7 musl
build, and static verification. Independent MTP readback matched the host
artifact at SHA-256
`d3dabc8c95000d21abd9ff77eb58917849510c85db4c079597c855954fc95018`.
The retrieved cumulative log has SHA-256
`04fbca170174a9c8333ee37eb291e85974c863144845a9f16abff19991db9e00`;
the status snapshot has SHA-256
`2fead5455234aee9d2909f8525bc5dab7bc5190893b73ddc8681f97309cc15b1`
and reports `STOPPED status=0`.

The operator ran **Trial MXCFB without X11 (15s)** and confirmed that the
stock UI did not overwrite the trial, the original screen visibly restored,
and the Kindle remained usable. The final launcher session ran from
`Sat Nov 14 19:27:14 GMT+3:0100 2026` through `19:27:30`. It records local
mode with transport disabled, `no-X11 ownership trial starting`, the 1272 x
1696 MXCFB geometry, `/dev/input/event1` opened with `eviocgrab=false`, the
trial becoming ready, deadline stop, restoration of the 2,157,312-byte
snapshot, binary status 0, and process-exit end reason. No `connected to X11`
record occurs within that launcher session.

This establishes 15 seconds of native display ownership plus deadline cleanup
without X11, transport, or an input grab on the tested device. It does not yet
establish a connected normal-runtime session, a longer ownership interval,
local-Exit cleanup on the no-X11 path, or recovery after `SIGKILL`, kernel
hang, or power loss.

## Bounded no-X11 exclusive-input trial (2026-11-14)

The exclusive-input trial build passed the full host suite, ARMv7 musl build,
and static verification. Independent MTP readback matched the host artifact at
SHA-256
`9cacae4b635169485855368aff33f7e01c1ac06c1c1718ab0c78af39fca98c7d`.
The retrieved cumulative log has SHA-256
`85b98df991cb498aaf4d01c97b5d3f33e947a0eea1cde5f026b7fea9bbec8696`;
the status snapshot has SHA-256
`2fead5455234aee9d2909f8525bc5dab7bc5190893b73ddc8681f97309cc15b1`
and reports `STOPPED status=0`.

The operator ran **Trial exclusive input without X11 (15s)**, gestured in the
remote area, then used local Exit. The operator confirmed that the underlying
Kindle/KUAL UI did not react, the original screen visibly restored, and normal
Kindle touch worked afterward. The launcher session ran from
`Sat Nov 14 19:52:55 GMT+3:0100 2026` through `19:53:03`. It records local mode
with transport disabled, `eviocgrab=true`, `/dev/input/event1` opening with the
grab active, remote-area and system-strip Press/Release records, local Exit,
explicit `EVIOCGRAB` release, restoration of the 2,157,312-byte snapshot,
binary status 0, and process-exit end reason. No `connected to X11` record
occurs within that launcher session.

This establishes exclusive input during a bounded no-X11 run and orderly
release on local Exit on the tested device. It does not establish release at
the internal deadline, after a signal, after an input/read failure, or solely
through descriptor close after abnormal control flow.

## Connected no-X11 runtime trial (2026-11-14)

The connected-runtime trial build passed the full host suite, ARMv7 musl
build, and static verification. Independent MTP readback matched the host
artifact at SHA-256
`5173ad1a5c2b4d714c9894fabbaec188287395fdab9c76ce8ff6557fc1864781`.
The retrieved cumulative log has SHA-256
`c724d510c1881833ea8314b6c2f99ec1eaffc49f23e6c37baa4e853818adc453`;
the status snapshot has SHA-256
`2fead5455234aee9d2909f8525bc5dab7bc5190893b73ddc8681f97309cc15b1`
and reports `STOPPED status=0`.

The operator ran **Trial connected runtime without X11 (60s)** with
PaperSpoon active. The operator confirmed that the application rendered,
remote touches updated it, the underlying Kindle/KUAL UI did not react, local
Exit restored the original screen, and normal Kindle touch worked afterward.
The launcher session ran from `Sat Nov 14 20:05:01 GMT+3:0100 2026` through
`20:05:25`. It records discovery selecting `192.168.0.10:5581`, connection to
PaperSpoon, the connection indicator changing to connected, Mono1 frame 1
covering the 1272 x 1624 remote viewport, multiple exclusive evdev
Press/Release pairs forwarded as remote Down/Up phases, and subsequent Mono1
frame submissions. Local Exit then caused explicit `EVIOCGRAB` release,
restoration of the 2,157,312-byte snapshot, binary status 0, and process-exit
end reason. No `connected to X11` record occurs within that launcher session.

This establishes the connected transport/runtime, Mono1 presentation, remote
touch, exclusive input isolation, local Exit, and orderly restoration without
X11 on the tested device. It does not establish Gray8 presentation,
disconnect/reconnect behavior, the internal deadline, launcher-forwarded
signal cleanup, input failure, or descriptor-close-only grab release.

## Connected no-X11 TERM cleanup (2026-11-14)

The lifecycle action reused the independently read-back connected-runtime
artifact at SHA-256
`5173ad1a5c2b4d714c9894fabbaec188287395fdab9c76ce8ff6557fc1864781`.
The full host suite, ARMv7 musl build, and static verification passed before
the updated KUAL menu was deployed. The retrieved cumulative log has SHA-256
`a59c83823b40627f5fedab63ea52a6dcd5313662c73dedbf8ee1b3a1c309909c`;
the status snapshot has SHA-256
`7b518dd1f30983840b0c2ce28fd7996f09263a71985050d6a0d66397f7d87c8e`
and reports `STOPPED status=0 reason=watchdog`.

The operator ran **Test connected no-X11 TERM cleanup (15s)** with PaperSpoon
active and confirmed automatic visible restoration plus normal Kindle touch
afterward. The launcher session ran from
`Sat Nov 14 20:12:14 GMT+3:0100 2026` through `20:12:29`. It records exclusive
evdev input, PaperSpoon discovery and connection, Mono1 frame 34 presentation,
the launcher reaching its 15-second deadline and sending `TERM` to PID 17839,
the native loop stopping for `signal`, explicit `EVIOCGRAB` release,
restoration of the 2,157,312-byte snapshot, binary status 0, and watchdog end
reason. No `KILL` escalation or `connected to X11` record occurs in the
session.

This establishes launcher-forwarded graceful signal cleanup for the connected
no-X11 runtime on the tested device. It does not establish `SIGKILL`, kernel
hang, power-loss, input-failure, or descriptor-close-only recovery.

## Normal MXCFB action native-runtime cutover (2026-11-15)

The cutover build passed the full host suite, ARMv7 musl build, and static
verification. Independent post-deployment MTP readback matched the host artifact
at SHA-256
`0c286a2e91029b51c49e0bc80f7400b4a1571f4bd42d6eb018dc34a37804f845`.
The retrieved cumulative log has SHA-256
`28edeec12c348ae134c07370f03a5c28882983c16e7a5b4dfbd50f0d45d1e131`;
the status snapshot has SHA-256
`7b518dd1f30983840b0c2ce28fd7996f09263a71985050d6a0d66397f7d87c8e`
and reports `STOPPED status=0 reason=watchdog` after the final run.

The operator ran the existing **Run Paperpad MXCFB (5m, experimental)** action
with PaperSpoon active and confirmed the device result. The first relevant
launcher session ran from `Sun Nov 15 11:59:33 GMT+3:0100 2026` through
`12:00:04`. It records normal `paperpad` mode, the native runtime with
`eviocgrab=true`, `/dev/input/event1`, discovery and connection to PaperSpoon,
Mono1 frame presentation, repeated evdev Press/Release pairs forwarded as
remote Down/Up phases, device-local Exit, explicit grab release, restoration of
the 2,157,312-byte framebuffer snapshot, and binary status 0. No
`connected to X11` record occurs within that launcher session.

A second normal-action session ran from `12:00:37` through `12:05:38`. It
records the same native exclusive-input startup, PaperSpoon connection, Mono1
and Gray8 frame presentation, the five-minute launcher watchdog sending
`TERM`, a signal stop, explicit grab release, full-snapshot restoration, binary
status 0, and no forced `KILL`. No `connected to X11` record occurs within that
launcher session.

This establishes the normal KUAL MXCFB action's X11-free startup, connected
Mono1 and Gray8 presentation, remote touch forwarding, local Exit, graceful
watchdog termination, exclusive-input release, and orderly framebuffer
restoration on the tested device. It does not establish disconnect/reconnect,
pixel fidelity, recovery after `SIGKILL`, kernel hang, power loss, input
failure, or descriptor-close-only grab release.

## Sole native normal action (2026-11-15)

The backend-selector and duplicate-normal-action removal passed the full host
suite, ARMv7 musl build, and static verification. Independent post-deployment
MTP readback matched the host artifact at SHA-256
`aa0bc73c2fbafb064cdc8bc876fab1374f1c9f4ad1162774a16ad07296f6eadb`.
The retrieved cumulative log has SHA-256
`c798fed9cb9337caf5aa2a52a00b63371f4c095d62feef5897bec9c9fd2d63ef`;
the status snapshot has SHA-256
`2fead5455234aee9d2909f8525bc5dab7bc5190893b73ddc8681f97309cc15b1`
and reports `STOPPED status=0 reason=process_exit`.

The operator ran the sole **Run Paperpad (5m)** action and verified the device
result. The final launcher session ran from
`Sun Nov 15 12:23:12 GMT+3:0100 2026` through `12:24:08`. It records normal
`paperpad` mode, native MXCFB startup with `eviocgrab=true`, PaperSpoon
connection, Mono1 and Gray8 presentation, repeated evdev Press/Release pairs
forwarded as remote Down/Up phases, device-local Exit, explicit grab release,
restoration of the 2,157,312-byte framebuffer snapshot, and binary status 0.
No `connected to X11` record occurs within that launcher session.

This confirms that removing the runtime backend selector and duplicate KUAL
normal action did not change the previously validated native runtime behavior
on the tested device. The same forced-termination and input-failure limitations
recorded for the preceding cutover remain.

## Native benchmark lifecycle (2026-11-15)

The native benchmark-lifecycle build passed the full host suite, ARMv7 musl
build, and static verification. Independent post-deployment MTP readback
matched the host artifact at SHA-256
`83ac2f642bfdd5a0c418541d1bbaf55111cd0c2c9315039791511137116c399a`.
The retrieved cumulative log has SHA-256
`3ae4f29a332b97a30638625e7241ea81b10109d9f016b42343d48c96388b8030`;
the status snapshot has SHA-256
`2fead5455234aee9d2909f8525bc5dab7bc5190893b73ddc8681f97309cc15b1`
and reports `STOPPED status=0`.

The operator ran **Benchmark MXCFB GC16 (12)** to completion and confirmed
screen restoration and post-run usability. The launcher session ran from
`Sun Nov 15 12:34:28 GMT+3:0100 2026` through `12:34:33`. It records
`--benchmark-mxcfb`, full-screen GC16 with 12 samples, the native lifecycle at
1272 x 1696 with `eviocgrab=false`, capability-selected `/dev/input/event1`,
all 12 marker-specific samples, restoration of the 2,157,312-byte framebuffer
snapshot, and binary status 0. No `connected to X11` record occurs within that
launcher session.

This establishes native framebuffer-derived benchmark startup, bounded GC16
completion, and orderly restoration without X11 on the tested device. It does
not add new visual-fidelity evidence or establish local Exit, signal stop, or
input-failure cleanup for the migrated benchmark lifecycle.

## Final native-only normal runtime (2026-11-15)

The final cleanup build passed the full host suite, ARMv7 musl build, and static
verification. A fresh post-run MTP readback matched the deployed artifact at
SHA-256
`ff451df482520ae579ad2b54108a52b8adaf19b7d34d025bc8eae2cbd26c5364`.
The retrieved cumulative log has SHA-256
`2a4bd17a90ab98ab9f6f1cd0cdba9c18c6f99eba2e984518c787c50bccc9d43a`;
the status snapshot has SHA-256
`2fead5455234aee9d2909f8525bc5dab7bc5190893b73ddc8681f97309cc15b1`
and reports `STOPPED status=0 reason=process_exit`.

The operator ran **Run Paperpad (5m)** and confirmed connected rendering,
responsive touch, device-local Exit, visible stock-screen restoration, and
normal Kindle usability afterward. The matching launcher session ran from
`Sun Nov 15 19:35:33 GMT+3:0100 2026` through `19:36:26`. It records native
MXCFB startup at 1272 x 1696, exclusive `/dev/input/event1` (`pt_mt`) input,
discovery of `192.168.0.10:5581`, and connection to PaperSpoon. The session
contains 26 evdev Press/Release pairs: 25 matching remote Down/Up pairs and one
final device-local Exit pair. It also records 47 Mono1 and two Gray8 frame
submissions, explicit `EVIOCGRAB` release, restoration of the 2,157,312-byte
framebuffer snapshot, and binary exit status 0.

This establishes the final native-only artifact's connected normal path,
Mono1 and Gray8 presentation, remote pointer forwarding, device-local Exit,
exclusive-input release, orderly framebuffer restoration, and post-run device
usability on the tested PW6. It does not newly establish disconnect/reconnect,
pixel fidelity, `SIGKILL`, kernel-hang or power-loss recovery, input-failure
cleanup, or descriptor-close-only grab release.

## Event-driven TERM cleanup (2026-11-16)

The event-driven cutover commit `03bdf11` passed the host/Linux and ARMv7
verification recorded in `docs/event-driven-runtime.plan.md`. Independent MTP
readback before the run matched the deployed artifact SHA-256
`7732a4dfa03fe1b991515fe4fd715607b0bdab0a0312153f3cb2d4fef683776b`.

The operator ran **Test MXCFB TERM cleanup (15s)** and confirmed the stock
Kindle UI returned normally. The bounded launcher session ended at
`Mon Nov 16 10:44:00 GMT+3:0100 2026`; retrieved log SHA-256 was
`bf98fa2765c46aae13fceb3b83c9d38f2bbce6ccb02c7c2155ec127ff6d3c27a`,
and status SHA-256 was
`7b518dd1f30983840b0c2ce28fd7996f09263a71985050d6a0d66397f7d87c8e`.
The status reports `STOPPED status=0 reason=watchdog`.

The authoritative log records the normal native runtime opening
`/dev/input/event1` with `eviocgrab=true`, connecting to PaperSpoon, and
dispatching two evdev Press/Release pairs. At the deadline the launcher sent
`TERM`; PaperPad stopped with `reason=signal`, explicitly released
`EVIOCGRAB`, restored the 2,157,312-byte framebuffer snapshot, and exited with
status 0 without forced `KILL`. The restoration wait was 287,968 us. The log
correctly records `ioctl_completion_proven=false` and
`visual_completion_verified=false`; the operator observation establishes only
that the stock UI visibly returned after this run.

This establishes signal-path shutdown, native-input dispatch, explicit grab
release, snapshot restoration, and clean watchdog completion for the deployed
event-driven build while connected. It does not establish disconnected idle
wake latency, repeated-signal behavior, local Exit on this build,
active-contact cancellation, input-failure cleanup, driver visual completion,
idle wakeup rate, CPU or battery improvement.

### Disconnected TERM wake

The operator then fully stopped PaperSpoon, reran **Test MXCFB TERM cleanup
(15s)** without touching the screen, and confirmed the stock Kindle UI returned.
The session ended at `Mon Nov 16 10:48:22 GMT+3:0100 2026`; retrieved log
SHA-256 was
`31c3ccf58c2ceae5775a828f6bfdf7b8344d20c01bbf31ede60dad30f42f0543`,
and the unchanged status SHA-256 was
`7b518dd1f30983840b0c2ce28fd7996f09263a71985050d6a0d66397f7d87c8e`.

The authoritative log records `connected=false`, repeated bounded discovery
failures, no `transport: connected`, and no evdev pointer records. At the
deadline the launcher sent `TERM`; the main runtime immediately logged
`stopped reason=signal` before the in-flight discovery attempt finished. It
then explicitly released `EVIOCGRAB`, restored the 2,157,312-byte framebuffer
snapshot, and exited 0 without forced `KILL`. The restoration wait was 287,979
us; driver and visual completion remain unproven as recorded in the log.

This establishes that the deployed event-driven build observes TERM while
disconnected and retrying discovery, then completes orderly input/display
cleanup and returns visibly to the stock UI. It does not provide a numeric
signal-wake latency because individual log records are not timestamped, and it
does not establish repeated-signal behavior, local Exit on this build,
active-contact cancellation, input-failure cleanup, idle wakeup rate, CPU or
battery improvement.

### Disconnected local Exit

With PaperSpoon still stopped, the operator ran **Run Paperpad (5m)**, tapped
the device-local Exit button, and confirmed the stock Kindle UI returned. The
session ended at `Mon Nov 16 17:05:01 GMT+3:0100 2026`; retrieved log SHA-256
was `5b5587d75e5f4d753003d0300e132a20e94873dc70c1ad6de330a0a14aa684aa`,
and status SHA-256 was
`2fead5455234aee9d2909f8525bc5dab7bc5190893b73ddc8681f97309cc15b1`.
The status reports `STOPPED status=0 reason=process_exit`.

The authoritative log records `connected=false`, three discovery probe
windows ending without a valid PaperSpoon response, and the intentional
2,000 ms startup retry. It then records the bottom-strip evdev Press/Release
pair at physical coordinates `(717,1677)` and `(717,1673)`, followed by
`ui action=activate system=exit` and `stopped reason=local_exit`. PaperPad
explicitly released `EVIOCGRAB`, restored the 2,157,312-byte framebuffer
snapshot, and exited 0 without TERM or forced `KILL`. The restoration wait was
287,900 us; `ioctl_completion_proven=false` and
`visual_completion_verified=false` remain explicit limitations.

This establishes that device-local Exit remains independent of PaperSpoon in
the deployed event-driven build, including native input dispatch and orderly
input/display cleanup. It does not establish repeated-signal behavior,
active-contact cancellation, input-failure cleanup, idle wakeup rate, CPU or
battery improvement.

## Typography device photographs (2026-11-16)

The operator reported the completed Mono1/Gray8 typography migration verified
on the documented Paperwhite 6 and supplied two photographs as task evidence:
`IMG_3268.jpeg` (Gray8 Now Playing) and `IMG_3269.jpeg` (Mono1 application
grid). The source photographs remain outside the repository.

The Now Playing photograph visibly shows grayscale artwork followed by a
readable proportional title, artist, album, paused state, progress bar, and
duration. The hierarchy and contrast are legible on the panel, the content
stays inside the negotiated remote viewport, and PaperPad's filled connection
indicator and device-local Exit strip remain intact. The application-grid
photograph visibly shows a readable monospaced title and labels 1-9 centered in
the unchanged button rectangles, again with the local connection indicator and
Exit strip intact.

This is physical visual evidence for normal-state typography readability,
centering, hierarchy, artwork/progress placement, viewport separation, and the
continued presence of PaperPad-owned local UI. It is not evidence for pressed
label inversion, Cyrillic/accent rendering on-panel, reconnect or failed-frame
retention, any specific requested waveform, comparative ghosting, exact panel
luminance, or camera-verified refresh rate. No device log or deployed-binary
checksum was supplied with these photographs; exact Mono1 packing and Gray8
intermediate luminance remain supported by the host tests recorded in
`docs/mono1-gray8-typography-plan.md`.

### Follow-up manual typography checks (2026-11-16)

The operator subsequently reported successful manual verification of the four
remaining typography checks on the same documented Paperwhite 6 and current
build: white-on-black pressed-label inversion, Cyrillic and accented text,
reconnect/failure handling with retention of the previous authoritative frame,
and waveform/ghosting comparisons.

This operator attestation completes the planned manual typography checklist.
No additional photographs, logs, deployed-binary checksum, requested waveform
names, or per-mode qualitative observations accompanied the follow-up. The
record therefore supports successful completion of those checks but does not
support a mode-specific ghosting, latency, refresh-rate, or exact-color claim.

## Native Nix build (2026-11-27)

The operator verified the native Nix build from commit `85dfaca` on the
Kindle Paperwhite 6. Independent MTP readback after updating matched the host
artifact's SHA-256 `bfbf40545347ee4703f256372590d91a9d35d6d14b420334b8f821c714e82126`.
The retained rollback also matched the binary read back before the update.
The operator reported the overall device result, with individual acceptance
checks unrecorded.

## Live Now Playing GC16 baseline (2026-11-27)

On the Paperwhite 6 with firmware 5.17.1.0.4, the independently read-back
PaperPad binary matched the verified native Nix artifact at SHA-256
`bfbf40545347ee4703f256372590d91a9d35d6d14b420334b8f821c714e82126`.
PaperSpoon used its fake provider at a 1,000 ms progress interval over Wi-Fi.
The native device log recorded 177 Gray8 submissions at `1272×1624`.
Among 173 timeline updates, the median rectangle was `1172×65`
(`76,180` pixels). The operator saw a black-gray band blink once per second
across the progress and timer area and provided a photo of the band.

The Kindle log recorded an exclusive evdev open and a native press and
release for **Next**. PaperSpoon logged one successful command and a track
change. Local **Exit** released the input grab, ran framebuffer restoration
for 2,157,312 bytes, and ended with `STOPPED status=0 reason=process_exit`.

### Compact timeline comparison

The compact seek bar and timers shared one centered row in PaperSpoon.
A second independent MTP readback matched the same PaperPad binary.
With the same 1,000 ms interval, the Kindle submitted 19 Gray8 frames in
GC16. The median of 17 timeline updates was `443×20` pixels (`8,860`
pixels), 88% smaller than the baseline. Short operator-run DU and A2
comparisons recorded seven and five timeline updates, respectively,
with the same median area. These rectangles describe kernel submissions.

All three runs recorded a native touch on local **Exit**, released the
input grab, submitted framebuffer restoration, and exited with status 0.

### Pixel-based waveform build (2026-11-27)

The native Nix checks and static ARMv7 verification passed before updating
the Paperwhite 6. Independent MTP readback matched the host binary at
SHA-256 `16e87ac240b9bd757d5260bcd1a7eb0d8623e60cc0e6a7e80ec026621beb514d`.
The retained rollback matched the pre-update binary. The menu readback
matched the host file and lists **Run Paperpad DU (5m)** first.

The operator ran the fake track at the default 1,000 ms interval in DU
mode. Initial artwork used one GC16 submission at `(190,25) 891×891`.
The remaining 19 remote submissions used DU. The seek feedback and
backward seek submitted `(24,1160) 1224×20` and
`(24,1160) 1224×71`, both below the artwork. The user reported that the
black-gray flash was gone. Native evdev recorded Play, Pause, seek, and
local Exit. The runtime released the input grab, restored the framebuffer
with GC16, and exited with status 0.

The A2 comparison used the same fake track and progress interval. Initial
artwork again used one GC16 submission, at the same rectangle. The remaining
31 remote submissions used A2, including six seeks. In both runs, every fast
rectangle was outside the initial GC16 artwork rectangle. The operator
confirmed that the artwork stayed steady when seeking. The median device
write-and-submit time for lower UI regions was 406 µs in DU and 405 µs in
A2. The runs did not capture visible completion timing or a ghosting
comparison. Local Exit completed with status 0 in both modes.

The operator also reported a successful visual check in DU mode with
multiple real Apple Music covers.

## Bad Apple A2 playback (2026-12-01)

The Paperwhite 6 used the existing **Run Paperpad A2 (experimental)** launcher
and negotiated a 1272 × 1624 viewport over Wi-Fi. An independent USB readback
matched the verified static ARMv7 binary at SHA-256
`fbeb40977009bf6706c788eb7769a8332134754523a4f18ee37e7f9fd1ccf22f`.
The installed launcher, menu, and configuration matched the host package.

PaperSpoon sent the full 30 FPS source at 8 FPS using threshold 128, then
replayed a 25-second excerpt starting at 1:28 using Bayer dithering. All video
frames arrived as PPFB v3 Zstandard. The Kindle presented the application grid
after each run.

| Metric | Threshold | Bayer 4 × 4 |
| --- | ---: | ---: |
| Playback time | 219.13 s | 25.00 s |
| Frames published and received | 1,753 | 200 |
| Host drops | 0 | 0 |
| PaperPad display calls | 1,751 | 200 |
| A2 submissions | 1,707 | 193 |
| Unchanged frames | 44 | 7 |
| Mean encoded payload | 1,242 bytes | 2,051 bytes |
| Median Kindle Zstandard decode | 1.26 ms | 1.34 ms |
| Median PaperPad display call | 39.36 ms | 39.59 ms |
| Median steady-playback dirty area | 110,725 pixels | 136,110 pixels |

Two threshold frames arrived in bursts and were superseded before the display
call. All steady-playback submissions stayed inside the 480 × 360 video region
at (396, 632). The first video frame in each run replaced the larger
application grid. The PaperPad display call was the largest measured software
stage, with a 95th percentile of about 45 ms against a 125 ms frame interval.
A2 completion throughput and visible motion quality remain unmeasured.

The native evdev reader opened with an exclusive grab, recorded Press and
Release for the device-local **Exit**, released the grab, and restored the
framebuffer. The launcher reported `STOPPED status=0 reason=process_exit`.

### 10 FPS comparison (2026-12-01)

The same Kindle binary, A2 launcher, and clips were tested with
`--video-fps=10`. The threshold run took 219.10 s and the Bayer excerpt
took 25.00 s. PaperSpoon dropped zero frames and the Kindle received all
2,441 video frames as PPFB v3 Zstandard.

| Metric | Threshold | Bayer 4 × 4 |
| --- | ---: | ---: |
| Frames received | 2,191 | 250 |
| Frames superseded before display | 4 | 0 |
| A2 submissions | 2,133 | 242 |
| A2 submissions per second | 9.74 | 9.68 |
| Unchanged frames | 54 | 8 |
| Median Kindle Zstandard decode | 1.24 ms | 1.33 ms |
| PaperPad display call, median / p95 | 38.69 / 43.68 ms | 38.93 / 44.02 ms |

Threshold submissions rose from 7.79 to 9.74 per second. The p95 display
call stayed below half of the 100 ms frame interval. Every steady-playback
update stayed inside the video region, and PaperPad submitted the grid
after both runs. Evdev recorded Press and Release on local **Exit**, and
the launcher reported status 0. Physical A2 completion and visible
ghosting remain unmeasured.

The operator reported that frame transitions looked more abrupt at 10 FPS
than at 8 FPS, and the video remained understandable.

### Source-rate comparison at 30 FPS (2026-12-01)

PaperSpoon replayed the same 25-second Bayer excerpt at the source's
original 30 FPS using the same verified PaperPad binary and A2 launcher.
The host published all 750 frames and the Kindle received all 750 over
PPFB v3 Zstandard.

| Metric | 10 FPS | 30 FPS |
| --- | ---: | ---: |
| Frames superseded before display | 0 | 22 |
| Unchanged frames | 8 | 29 |
| A2 submissions | 242 | 699 |
| A2 submissions per second | 9.68 | 27.96 |
| PaperPad display call, median / p95 | 38.93 / 44.02 ms | 27.09 / 34.87 ms |

At 30 FPS, the p95 display call exceeded the 33.33 ms frame interval.
The Kindle kept steady updates inside the video region and submitted
the application grid at completion. Evdev recorded Press and Release on
local **Exit**, and the launcher ended with status 0. The A2 counts reflect
update requests accepted by the driver. The panel completion rate was
unavailable.

### DU playback camera recording (2026-12-01)

The operator recorded a physical Kindle running PaperPad DU with PaperSpoon
targeting 30 FPS in Bayer mode. The camera file contains 13,351
video frames at a nominal 59.94 FPS. About 219 seconds elapsed between the
first visible video update and the return of the application grid.

Fast motion produces visible double edges and gray trails around 1:50.
Faint outlines remain on the final black screen around 3:39.7. The
recording captures visible transitions. The rate of distinct video
frames shown by the panel remains unmeasured.
