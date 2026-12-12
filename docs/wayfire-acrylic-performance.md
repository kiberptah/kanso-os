# Wayfire Acrylic repaint costs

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

## Remaining cost

Maximized Firefox uses Kanso's solid backing. Its video frame in this test
also produced damage at the header and screen edges. That damage exceeded
the strictly opaque interior, so the six windows behind it still ran six
Kawase draws each. Skipping empty foreground passes reduced work, but
skipping those backdrops unconditionally could break transparent edges
or a docked popup. Any further culling needs to account for each visible
edge and the blur samples it reads from neighboring pixels.

The Super+Tab zoom still resizes and repaints live transformed windows.
These measurements do not establish an additional zoom speedup or rule
out a first-frame stall at presentation. Investigating that would require
tracking GPU completion and actual presentation intervals after a cold
start on a physical output.

## Measurement method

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
