# Wayfire Acrylic repaint costs

## Recovery under memory pressure

Wayfire 0.11.0-1.92 can draw windows directly when blur buffers are
unavailable. If a required render pass fails, the output keeps its last
complete frame. Retries start after 32 ms and double up to 512 ms per
output. The next frame repaints the entire output with blur suspended.
After one second without another failed frame, Wayfire requests a full
repaint with blur enabled, even on an idle desktop.

Run `make test-wayfire-render-recovery` on Kanso with a working GLES2
render node. Set `WLR_RENDER_DRM_DEVICE` to select a GPU. To test before
installation, pass the extracted package's `usr` directory to
`scripts/tests/test-wayfire-render-recovery.py`. The test simulates failed
allocations, texture imports, render passes and commits in a private
headless compositor. The transform case rejects the 952×1100 ARGB8888
window buffer seen in the December 23 crash while leaving output and blur
allocations available. The suite checks retry timing, repaint coverage, client
pixels and the return of Kawase blur. It does not exhaust physical VRAM
or simulate a driver reset.

## Repaint comparison

On 2026-12-13 we compared Kanso Wayfire 0.11.0-1.74 and 0.11.0-1.75.
The earlier release already reused the two Kawase pyramid buffers. This
investigation covers work repeated across windows and across repaints.
An idle scene stopped submitting frames on both builds.

## Findings

* A tiny update inside an opaque window could trigger blur on every layer
  underneath. Direct drawing now stops scheduling lower layers when the
  entire remaining repaint is inside both the client's opaque region and
  the decoration-safe interior. It leaves visibility and frame callbacks
  alone. Partial coverage, fractional scales, subbuffers and uncertain
  transforms keep the conservative path.
* A static window over moving content still needs a fresh backdrop. Its
  foreground texture can be reused when the transformer's damage is empty
  and the buffer still matches the scaled dimensions. The old path opened
  an empty render pass for each such foreground.
* The compositor gathers draw instructions before executing them in reverse.
  All restore copies from one outer framebuffer therefore see its original
  pixels. Windows can share that storage while keeping separate restore
  rectangles. Nested passes and other targets get private storage.
* The blur shader now exits before sampling the background for fully opaque
  or zero-weight pixels. Each Kawase level fills its viewport, so it needs
  no scissor list. The two textures are configured once per pyramid. Blur
  radius, alignment, color, grain and sampling bounds are unchanged.
* The blend can skip padding that would immediately be restored. Cutting
  every hole in the incoming damage increased draw calls on fragmented
  repaints. Clipping to a single bounding box at integer scale avoided that
  cost. The full aligned kernel area is still rendered underneath.

## Results on the RTX 3070

All times are milliseconds per frame. The table shows median submission time
and the 95th percentile in parentheses. Counts are medians per frame.
The timing sample includes 52–74 frames per build for each GTK case.

| Repaint | 1.74 (p95) | 1.75 (p95) | Buffer passes | Kawase draws |
| --- | ---: | ---: | ---: | ---: |
| Small update in opaque interior | 1.24 (3.24) | 0.21 (0.28) | 10 → 3 | 42 → 0 |
| Update entirely behind opaque cover | 1.29 (3.05) | 0.17 (0.22) | 11 → 3 | 42 → 0 |
| Small update on glass | 1.34 (3.34) | 1.04 (2.81) | 10 → 4 | 42 → 42 |
| Two separated updates | 1.17 (2.95) | 1.04 (2.15) | 10 → 4 | 42 → 42 |
| Whole glass window | 1.35 (3.27) | 1.18 (3.07) | 10 → 4 | 42 → 42 |
| Small update behind glass | 1.14 (2.89) | 1.04 (2.95) | 10 → 4 | 42 → 42 |
| Animated content behind glass | 1.26 (3.25) | 1.13 (2.92) | 10 → 4 | 42 → 42 |
| Moving glass window | 1.32 (3.17) | 1.18 (3.10) | 10 → 4 | 42 → 42 |
| Broad update in front window | 1.22 (3.16) | 1.00 (2.72) | 11 → 4 | 48 → 48 |
| Panel | 0.48 (0.70) | 0.44 (0.53) | 4 → 3 | 12 → 12 |
| Docked popup | 1.35 (3.04) | 1.14 (2.89) | 9 → 2 | 48 → 48 |
| Firefox playback | 0.97 (1.33) | 0.76 (1.09) | 10 → 4 | 36 → 36 |
| Super+Tab selection zoom | 3.48 (5.24) | 3.55 (4.83) | 17 → 17 | 36 → 36 |

The largest win is avoiding whole layers on fully covered damage. When
a small piece of glass changes, blend coverage fell from 4.74 to 3.57
million pixels and texture parameter writes fell from 306 to 96. There
was no reduction in the number of blur levels in that case.

Tracing screen-sized allocations from the restoration code across the
fixture gave 10 → 1 for six glass windows and 26 → 1 for 22. At 1920 × 1080
a 32-bit buffer has about 7.9 MiB of pixel data before allocator overhead.
Those counts cover the full sequence including panels. They do not measure
peak VRAM usage. Other allocations, including the foreground textures,
remain separate.

## Why 1.75 still blurred windows behind Firefox

The playback trace showed a repaint from y = 86 to the bottom of the
display. Firefox declared its content opaque starting at y = 87. The
one-row overlap prevented the direct opaque path. The blur plugin also
expanded the repaint by 108 pixels into the title bars of lower windows
before it knew which layers were covered. Firefox itself used a solid
backing. The 36 Kawase draws belonged to the six windows underneath.

Subtracting the opaque interior alone left separated strips along the
edges. Taking the bounding rectangle of those strips still covered most
of the screen. A second prototype narrowed the sample area but increased
the number of scissor draws and the time spent submitting them.

The Super+Tab zoom still resizes and repaints live transformed windows.
These measurements do not establish an additional zoom speedup or rule
out a first-frame stall at presentation. Investigating that would require
tracking GPU completion and actual presentation intervals after a cold
start on a physical output.

## Measurement method for 1.74 and 1.75

The comparison used a private headless Wayfire output at 1920 × 1080,
60 Hz on an RTX 3070 with the GLES2 renderer, Pixdecor and Kanso's Kawase
defaults (three iterations, degrade 3, offset 2). The active session stayed
untouched. Each build ran twice, in A/B/B/A order. An interposer in the
test compositor counted wlroots buffer passes, GL draws by program,
viewports and texture parameter writes. Timing spans primary swapchain
configuration to entry into output commit. It includes driver waits during
submission and excludes presentation and any GPU work still in flight.
Readback tests ran separately.

The glass fixture used a patterned background and six staggered 1251 × 779
GTK windows. Updates included a 16 × 24 rectangle, separated rectangles,
a full window, a 1370 × 763 animated region underneath, a moving window,
an opaque cover, a left panel and an attached popup. A second fixture
played a local WebM in offline Firefox with six terminal windows behind it.
It selected Firefox twice per run through Super+Tab, then repeated the
selection five more times per build in a separate B/A run. Playback samples
start 600 ms after selection. The zoom sample covers the first 240 ms
following each selection.

Across nine selections per build this yielded 423 and 428 playback frames,
and 110 and 111 zoom frames respectively. Frames within an animation are
correlated. Small differences in medians or tails can reflect run-to-run
variation.

## Image checks

Eleven still frames matched byte for byte at 100% scale. For live updates
we read back the output immediately before commit and compared the set of
frame checksums for each of ten alternating fixtures. Those sets matched
on both the RTX 3070 and the integrated AMD GPU. A 48 ms test interval let
both devices display each phase even with synchronous readback enabled.

At 125% scale, repeated runs of the original build sometimes differed by
up to two 8-bit channel values. The new blend clipping and fully covered
repaint shortcuts are disabled at fractional scales. A separate box-blur
spot check also showed small run-to-run variation. Pixel equality claims
here apply to the default Kawase tests at integer scale.

## Static backdrops in 1.76

The new fast path applies to an active, maximized view with solid backing
when it is changing on its own output. It requires the main SDR framebuffer
at integer scale with normal orientation. It bypasses transformed views,
nested passes, subbuffers and active compositor grabs. It also stays off
when Wayfire's optional opaque visibility workaround is enabled.

The render instance observes damage from scene nodes outside its foreground
subtree. Output damage alone cannot reveal an update entirely inside an
already changing video rectangle. A scene update forces a new traversal.
After any such change, or a change to the repaint rectangles, the first
frame renders normally. On a repeat, the plugin saves the background just
before drawing the foreground, provided a lower layer actually ran blur
in that pass. Subsequent matching frames restore those pixels and composite
the current foreground, including the antialiased edges. Layers above the
window still draw normally. Frame callback delivery is unchanged.

This trades one output-sized auxiliary buffer per qualifying render
instance for fewer draw calls. A 32-bit 1080p buffer holds about 7.9 MiB,
and a 4K one holds about 31.6 MiB. The copy only covers the requested
rectangles. A continuously changing background prevents reuse. The cache
is discarded with the render instance or when it takes a different path.

### Follow-up measurements

We compared the packaged plugins in the same isolated 1080p RTX 3070
setup. The first run used the original test page, which updates the
window title five times per second to report playback progress. Each
build had six Super+Tab selections in A/B/B/A order. A second run held
the title fixed and made two selections per build. Playback samples
include only frames with a foreground draw in the settled interval.
Times below measure submission, in milliseconds.

| Scenario | 1.75 median (p95) | 1.76 median (p95) | Frames with zero Kawase draws in 1.76 |
| --- | ---: | ---: | ---: |
| Firefox video, changing title | 0.81 (1.06) | 0.31 (0.94) | 192 of 286 |
| Firefox video, fixed title | 0.85 (1.10) | 0.30 (0.43) | 96 of 96 |
| Selection zoom, changing title | 3.35 (5.10) | 3.38 (5.24) | No cache during transforms |

All 284 changing-title and 94 fixed-title playback frames on 1.75
performed 36 Kawase draws. A title update changes the repaint rectangles,
so some frames on 1.76 still run all 36 draws. These data show a playback
improvement. The zoom results remain within run-to-run variation.

A separate GTK fixture used six glass windows and a maximized solid-backed
window with transparent corner pixels. We changed the color of a layer-shell
background, animated it while the foreground updated, stopped it, opened
and closed a panel popup, and switched between floating and maximized.
The nine sets of pre-commit frame checksums matched on both NVIDIA and AMD
at 100% scale. Continuous background animation and floating mode kept all
36 blur draws. With the background still, the popup retained its six draws
and the 36 lower draws disappeared. At 125% scale the cache stayed off.
Eight scenes matched immediately. The popup matched in an isolated repeat
with extra time for the work area to settle.
