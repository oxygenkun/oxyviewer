# GPUI zoom before the first photo and cancellation during a switch

Local Apple Silicon Mac, 29 December 2026. Starting revision `dfbf3e14`.
Release builds use the same native inputs and the existing worker limits.
The lock and filter checks isolate single stages. The GPUI replays below
measure application callbacks on the local SSD with a warm OS cache.

## Waiting for the same source

While another request owns a source, start one waiting worker, observe its
first cancellation check and release the source after a short hold. Time
from immediately before release to acquisition with a monotonic clock.
The old code slept for 25 ms after an unsuccessful try. The scheduler can
resume a sleeping thread later than requested.

Three pairs of fresh Release test processes ran in AB, BA, AB order.
Values are individual waits in microseconds. A uses the previous loop.
B waits on the mutex with the existing cancellation interval as a timeout.

| Requested hold | A | B |
| --- | --- | --- |
| 1 ms | 33,697 / 33,525 / 33,503 | 7 / 7 / 5 |
| 5 ms | 18,150 / 21,033 / 27,492 | 11 / 10 / 5 |
| 10 ms | 20,005 / 18,149 / 19,999 | 9 / 8 / 6 |

A separate deterministic test changes the selection between the waiter's
first check and acquisition. A returned a live guard. B drops it and
returns cancellation. The same source remains available after a panic.
The empty RAW control and the private copy of `2043.ARW` still skip a
cancelled extraction and let the next reader proceed. The handoff probe
measures no I/O, decoding or time inside a native call.

```sh
cargo test --locked --release -p oxy-media --lib -- source_lock_handoff \
  waiting_for_source_lock file_lock_ cancelled_embedded_lookup \
  --include-ignored --nocapture --test-threads=1
```

## Changing the zoom mode before layout

With a source of 8000 × 6000 at 10% Fit, zoom by 2 around a point
(80, −60) logical pixels from the center and switch to Actual. When
the size arrived after the input, the previous implementation produced
(0, 0). The same input after layout produced (−400, 300).

Preserve the first offset in Fit units through the change of mode.
Apply the 400% limit using the source dimensions, then resolve later pan
and step deltas once. Both orders now agree for Actual and 75%, including
an intervening thumbnail, a capped step, and a source smaller than Fit.
Resetting before layout discards the pending transform. A separate
gesture test keeps a pending Space action and its 20% focus target
through zero, rounded-to-one and cancelled pinch events. Nonzero gesture
start and end deltas still apply at the configured sensitivity.

```sh
cargo test --locked --workspace --features oxy-core/contracts --lib --bin oxyviewer-gpui -- \
  switching_from_relative_to_pixel_zoom loupe::scroll::tests::
```

## Cancelling JPEG Fit between strips

The previous four-strip resize ran to completion even after a switch.
A regression check changes selection after the caller finishes its inner
strip. The outer strip used to contain the input color. It now stays
untouched and the caller returns cancellation after joining the helper.
The helper reads a shared stop flag. The caller alone invokes the
cancellation callback, which can use thread-local state.

In an isolated Release test, decode each camera JPEG once and call the
strip resize in complete, cancel, cancel, complete, complete, cancel order.
The stop check changes on its second call. Temporary test counters recorded
each completed strip and the resizer's internal buffer capacity. The timer
includes destination allocation and the helper join. Pixel comparisons,
decoding, orientation and color expansion are outside the timer.

| Camera JPEG | Complete, ms | Cancelled, ms | Internal bytes per resizer |
| --- | --- | --- | ---: |
| Nikon Z50, 5568 × 3712 | 53.872 / 52.293 / 52.629 | 26.940 / 26.713 / 26.797 | 11,421,045 |
| Canon EOS R6, 5472 × 3648 | 52.497 / 52.075 / 55.145 | 27.338 / 26.579 / 30.797 | 11,224,413 |

All six complete runs wrote four strips and matched the serial filter
byte for byte. All six cancellations wrote two. A helper can start a
third strip before the caller observes cancellation. Buffer capacity
was unchanged within each camera. The readings exclude the shared input
and output and do not establish a process memory reduction.
Removed the counters before the ordinary Release camera checks.

```sh
cargo test --locked --release -p oxy-media --lib -- jpeg_fit --include-ignored --test-threads=1
```

## Coverage at zoom input

The first Actual starts at Fit. Project the centered position at one
source pixel per device pixel, including the snap used by the layer.
Inspect the focus square and the viewport before dispatch. A complete
viewport can precede the final merge. An incompatible crop can also
hide tiles. Record both flags independently of `full_ready` and keep
zero-layout partial coverage unknown. A test with a 768 × 768 source
and a single central 256 × 256 tile covers the focus at 2× and the
whole 200 × 128 logical viewport at 1×. An extra source column changes
the snapped edge and invalidates the focus hit.

Three AB, BA, AB pairs used the preceding Release binary and the build
with the source lock, strip, input and coverage changes. The screen was
locked. Each process replayed Sony FX3 JPEG, DSC01419.HIF, 2043.ARW and
Nikon Z50 JPEG with requested input delays of 0, 50, 150 and 500 ms.
Each zoom included a pan and return. All 24 completed, each return
reached zero offset, and all sessions ended at zero leases, reads and
trace drops. The table gives medians and maxima in milliseconds, with
12 operations per build.

| Callback from input | Previous | Updated |
| --- | --- | --- |
| Response with base, 9 per build | 23.16 / 26.46 | 23.18 / 26.66 |
| Response without base, 3 per build | 31.11 / 37.81 | 32.36 / 38.39 |
| Focus and viewport | 112.14 / 408.44 | 113.47 / 459.03 |
| Pan | 12.94 / 23.24 | 16.35 / 24.10 |
| Return | 22.48 / 30.95 | 22.18 / 30.83 |

The slowest updated HIF spent 395 ms decoding and 95 ms publishing.
The other two spent 329/331 and 67/67 ms, with 352.23/381.32 ms to
focus. All three updated sessions saw only Nikon ready at input for
each of the three flags. In the first, the RAW viewport callback
arrived at 500.205 ms from selection and Full merged at 579.037 ms.
The input at 151.615 ms had missed both. Moving HIF or RAW to the end
also produced no partial hit at input. Do not infer a hit from a later
callback. These samples do not establish a window speedup or a tail
latency budget.

The two paged GFX JPEGs each panned by 1024 pixels, returned to zero,
released all tiles at Fit, and covered the viewport on rezoom in
60.01 and 37.53 ms. An independent slow JPEG to RAW tour also drained.
The report suite passed 91 tests. Reprocessing six historical window
logs of 30 operations each matched the two previous reports byte for
byte. No coverage flags were inferred from those sessions.

```sh
node --test tests/perf/{preview-work,gpui-zoom-report,zoom-smoke}.test.mjs
cargo build --locked --release -p oxyviewer-gpui --features quality-check
c=tests/fixtures/cameras
OXY_PREVIEW_TRACE=1 OXY_PREVIEW_LEASE_TRACE=1 OXY_GPUI_ATLAS=1 OXY_GPUI_PAN=1 \
  target/release/oxyviewer-gpui --perf-zoom --offscreen "$c/sony_fx3.JPG" \
  "$c/DSC01419.HIF" "$c/2043.ARW" "$c/nikon_z50.JPG"
```

## Preview callbacks after returning to a photo

Run Nikon Z50 JPEG, Canon EOS R6 JPEG, Nikon Z50 JPEG with the normal
0/50/150 ms delays in fresh offscreen processes. In two of three old
captures the last selection received two `sample=3` lines. The first
reported 193.07 and 188.60 ms while the respective selection durations
were only 172.78 and 176.56 ms. A timer from the Canon had picked up
the new selection ID and pixels. One old capture also interleaved a
thumbnail diagnostic with the first response on a combined output
stream. The report rejected that capture. Its two intact sample lines
are direct evidence only.

Both callbacks now check the selection that scheduled them. All three
new captures had exactly one sample for selection three and passed
the report checks. Two returned fresh pixels and one reused pixels.
The new captures overlapped a build. This comparison checks the
selection ID only. When recording offscreen, capture stdout and stderr
separately and combine them after a successful exit.

The GPUI test substitutes a selection before each callback in turn
and then upgrades the current photo in place. Only the last timer
fires, reading the larger preview.

```sh
cargo test --locked --workspace --features oxy-core/contracts,oxyviewer-gpui/quality-check \
  --lib --bin oxyviewer-gpui -- preview_frames_reject_both_stale_callbacks
```

## Cancelling a completed HEIF session

The HEIF foreground decode permit and the two Core Full workers have
different lifetimes. In two earlier four-photo pan runs a RAW development
occupied one worker while a completed HIF waited to cache on the other.
The selected RAW queued for 11,388 and 10,805 µs and started 13 and 10 µs
after the HIF session ended. Its dwell still polled at 40 ms intervals.

Give the session token a wake signal before the queue clones it.
Cancellation by selection, replacement or the HEIF service wakes the
same waiter. Keep the 25 intervals of 40 ms, the 20 ms retry interval
for the serial cache permit, and source validation. Only the flag check
and wait use the signal lock. Ordinary jobs allocate no signal. Already
running native calls and writes still hold the worker until return.

For the release test, cancel after 1, 5 and 10 ms in each interval.
Three process pairs, AB, BA, AB, measured these ranges from cancellation
to return. The separate regression uses a stretched 2 s interval and
returned after 1.994 s in the old code. Early cancellation, isolation
between sessions, source replacement during dwell and Metal display
cache contents passed on the updated build.

| Wait | Previous, µs | Wake on cancellation, µs |
| --- | ---: | ---: |
| 40 ms dwell, 9 samples | 27,418–48,513 | 5–20 |
| 20 ms permit, 9 samples | 11,665–28,507 | 7–28 |

Repeat the four-photo pan sequence above with the build at `8a3058b1`
and the updated binary, AB, BA, AB. Both use the source lock fix.
The updated build also rejects callbacks from a previous selection
and checks JPEG tile visibility. The latter limits distant thumbnail
starts. This four-file sequence had no distant thumbnail starts.

| Per run, µs | Previous | Updated |
| --- | --- | --- |
| HIF cancellation to worker end | 32,358 / 3,374 / 4,966 | 744 / 826 / 805 |
| Next RAW Full queue | 14,349 / 27 / 25 | 31 / 33 / 28 |

All six runs drained. RAW viewport callbacks after input were
456.61/347.82/327.56 and 330.33/392.05/303.92 ms. HIF viewport
callbacks were 397.16/379.94/355.38 and 375.31/376.85/399.41 ms.
The slowest response without a base was 40.41 and 41.38 ms. The
improvement is in the cancelled worker's tail. Active RAW development
and HIF decode remain much larger sources of variation.

```sh
cargo test --locked --release -p oxy-media --lib -- session_cache_wait_ \
  cancelled_session_never_starts_artifact_preparation cancelled_transient_session_skips_full_jpeg_cache \
  --include-ignored --nocapture --test-threads=1
```

## The first visible JPEG tile

On an 8000 × 6000 image with an 888 × 656 viewport at Actual, the
first top-left tile is entirely outside the viewport. It used to
release distant thumbnail reads. Reuse the existing layer's crop,
intersection and pixel rounding checks. No second pass over tiles is
needed. The regression failed with the first tile, then passed with
the new check. It also covers a central tile received before drawing,
an incompatible crop, Fit, completion and a different selection.

Repeat the [ten camera JPEGs](2026-12-29-gpui-window.md#distant-thumbnails-before-the-first-jpeg-tile)
in the same order with the two binaries from the preceding comparison.
No HIF participates. Three fresh offscreen session pairs in AB, BA, AB
order completed all 60 zooms with zero trace drops or outstanding
leases and reads. Each session started ten thumbnails including four
distant ones. The original first selection had no base at input.

| First JPEG, ms from first merge | Previous | Updated |
| --- | --- | --- |
| First zoom tile in layer | Unmeasured | 94.338 / 70.287 / 70.291 |
| First distant thumbnail start | 1.104 / 0.801 / 1.231 | 95.152 / 71.245 / 71.251 |
| Focus callback | 96.289 / 113.643 / 114.874 | 122.599 / 96.772 / 96.856 |

All three new first starts followed the first visible zoom tile.
Starts before the first focus callback fell from 2/3/2 to 1/1/2.
The hold ends at the first visible detail. The whole focus square
can take another frame. The new trace saw the first zoom tile layer
for all 30 zooms.

| From input, ms | Previous P50 / P95 / max | Updated P50 / P95 / max |
| --- | --- | --- |
| With a base, 27 per build | 22.43 / 25.00 / 25.04 | 22.77 / 24.32 / 27.22 |
| Focus and viewport, 30 per build | 323.92 / 990.80 / 1013.71 | 308.20 / 970.57 / 1078.27 |

Without a base the three responses were 323.30/370.30/315.73 and
339.98/323.66/316.03 ms. Each build had three zooms ready at input.
The slowest updated first image took 545.89 ms to reach BaseReady,
before the hold could start, and 122.60 ms from first merge to
focus. The other two first images reached focus in 955.20 and 970.57 ms
from input, against 983.66 and 990.80 ms. Keep the visible tile check
for admission. The maximum and the 0 ms delay subgroup remain open
for window verification. Do not use this comparison to claim improved
end-to-end latency.

## Centered JPEG at Full submission

The [moving focus trial](2026-12-28-browse-zoom.md#pixel-target-and-tile-order-trial)
increased window latency. Here the viewer takes one snapshot when it
submits Full. Only a known centered 100% JPEG view with valid bounds
qualifies. Pending relative steps, a Fit anchor, a percentage yet to
resolve, a Space cycle or a camera focus request leave the order alone.
Once upright dimensions are known the worker uses the same pixel snapping
as the input coverage probe. It visits existing 1024-pixel cells in three
groups, preserving row order within each group.

1. Cells touching the central 256 × 256 source pixels.
2. Other cells intersecting the viewport.
3. All remaining cells.

Only random-access sources qualify. Prepared frames must follow their
original coordinates. Paged JPEGs still use region requests. The worker
keeps its existing conversion, cancellation and backpressure checks.
There is no extra pixel storage, worker or per-frame sorting. Later input
and panning can reuse every tile without restarting the request.

Compare `941bf936` with this change on the M1 using the same
[ten camera JPEGs](2026-12-29-gpui-window.md#distant-thumbnails-before-the-first-jpeg-tile).
Build both with `cargo build --locked --release -p oxyviewer-gpui --features quality-check`.
Run `--perf-zoom --offscreen` with `OXY_GPUI_ATLAS=1`, `OXY_PREVIEW_TRACE=1`
and `OXY_PREVIEW_LEASE_TRACE=1`. Use fresh profiles in AB, BA, AB order
and repeat the 0, 50, 150, 500 ms input sequence in each process.
All 60 operations completed with no dropped traces or outstanding reads
or leases. Both builds had three zooms ready at input for each of focus,
viewport and Full. Times below measure application callbacks.

| Elapsed ms | Row order P50 / P95 / max | Center first P50 / P95 / max |
| --- | --- | --- |
| Input to response with a base, 27 each | 22.79 / 25.22 / 27.47 | 22.95 / 24.13 / 24.38 |
| Input to focus, 30 each | 320.17 / 937.88 / 985.29 | 287.16 / 868.67 / 889.59 |
| Input to viewport, 30 each | 320.17 / 937.88 / 985.29 | 287.16 / 868.67 / 889.59 |
| Selection to Full merge, 30 each | 405.52 / 1045.33 / 1084.52 | 427.80 / 1099.95 / 1102.11 |

For the first JPEG in each session the interval from first merge to
first visible detail in the zoom layer was 93.902/54.594/57.451 ms in
row order and 0.175/0.220/0.220 ms with the center first. Across all selections,
0/30 and 21/30 respectively reached that layer within 1 ms of first
merge. First responses without a base took 323.67/320.14/314.36 and
323.35/334.69/320.79 ms. First viewports took 985.29/937.88/929.78
and 858.95/889.59/868.67 ms. The new order brings visible pixels forward
while total decode volume stays the same. Whole-image completion was slower.

| Delay, ms | N per build | Focus P50 / max, row → center | Viewport P50 / max, row → center |
| ---: | ---: | --- | --- |
| 0 | 9 | 758.13 / 985.29 → 690.90 / 889.59 | 776.28 / 985.29 → 690.90 / 889.59 |
| 50 | 9 | 328.95 / 418.96 → 296.87 / 308.06 | 328.95 / 418.96 → 296.87 / 308.06 |
| 150 | 6 | 93.84 / 238.55 → 110.84 / 237.07 | 93.84 / 259.96 → 110.84 / 237.07 |
| 500 | 6 | 22.82 / 271.20 → 21.45 / 287.16 | 22.82 / 271.20 → 21.45 / 287.16 |

At 150 ms the third photo had already submitted Full in all six
sessions. Its focus took 91.68/84.77/93.84 and 88.90/95.04/110.84 ms.
The seventh submitted after input and took 232.72/236.43/238.55 and
237.07/209.59/212.44 ms. Both 500 ms photos had also submitted before
input. In three earlier exploratory pairs using a single binary with
a temporary switch, focus P95 fell from 987.29 to 869.86 ms. The 150 ms
median was 111.07 and 110.58 ms and the 500 ms maximum was 287.56 and
280.62 ms. A 32.67 ms response with a base in that trial preceded the
first tile by 59 ms. These subgroups and the slower Full merge need a
window comparison. The console was locked during this run.

The regular tests check odd dimensions, partial edge tiles, exact
coverage and prepared-frame order. A [separate camera regression](../PERF_E2E.md#网格与胶片栏快速检查)
compared every BGRA byte by coordinate and dimensions across both
orders for a rotated Nikon Z50 and a landscape Canon EOS R6. Both passed.
A four-photo JPEG, HIF, RAW and rotated JPEG pan returned to zero on
each selection. After ten distinct JPEGs at 80 ms intervals the last
viewport took 220.65 ms after input. Both sessions drained.

The release Metal quality run passed the 15 scenes against the previous
build. The native loupe, native HIF and zoom slider captures matched byte
for byte. Partial and complete edge checks found zero mismatches at
1×, 1.25×, 1.5×, 2× and 3×. These checks do not measure window presentation.

### Verification for this series

Workspace Rust tests passed 1,427 with 99 ignored. Formatting, Clippy
with and without GPUI quality checks, dependency checks and the standard
Release GPUI build passed. The focused release media tests passed 49
including two GPU tests rerun with Metal access. The reporting tests
passed 91 and six archived window logs covering 180 zooms reproduced
the same reports. The WebView check covered six related suites, 155
tests. The [short GPUI check](../PERF_E2E.md#网格与胶片栏快速检查)
passed 240 with 16 ignored in 1.83 s with a warm build.

## Keeping the existing first batch limit

The Full queue counts the opening dimensions against its first six
updates. To see if this contributed to slower completion, try allowing
the sixth tile behind the dimensions while retaining six queued pixel
buffers, 24 MiB and the six-update UI batch limit. Use a temporary
instrumented build of `6dada682`. Compare the same binary in AB, BA, AB
order with the offscreen settings above. Record the elapsed time inside
the sixth send and the sum across all tile sends for each selection.

The first group uses positions 1 and 6–10 from the previous comparison
with the delays restarted at zero. The second uses `ricoh_theta_v.JPG`,
`canon_powershot_g9_x_mark_ii_other.JPG` and `ricoh_theta_sc2.JPG`.
Four smaller JPEGs with six potential tiles each were already covered
by the Fit image. None entered this queue. All 18 sessions drained.

| Median per image, ms | 70 or 24 tiles, 18 per side, original → trial | 18 tiles, 9 per side, original → trial |
| --- | --- | --- |
| Sixth send | 6.018 → <0.001 | 3.018 → <0.001 |
| All sends combined | 39.42 → 36.29 | 6.32 → 12.31 |
| Conversion and delivery | 52.32 → 48.43 | 30.41 → 32.24 |
| Selection to Full merge | 387.80 → 381.21 | 190.81 → 192.41 |
| Input to viewport | 100.28 → 95.91 | 76.41 → 77.62 |

The sixth send initially waited at least 3 ms on 15/18 and 6/9 images.
The trial let every sixth send through immediately, but later sends
could still stall. The first viewport in the larger group took
871.05/853.96/866.20 and 874.60/877.92/871.71 ms. There was no
consistent improvement across groups. Keep the existing queue limit
and discard the trial and its per-tile timers.

## Full source pixels during tile delivery

The earlier [frame samples](2026-12-29-gpui-pressure.md#measuring-the-shared-cache)
account for six owners. During conversion the worker also holds an RGB,
transposed RGB or RGBA source. Record the instant of the existing warm
cache snapshot inside its lock, then convert it to the preview clock
outside the lock. The UI image set is fixed during that sample. Only
the offscreen diagnostic emits the field when preview tracing is enabled.
This uses no extra trace slots, timers or polling.

For each selection, require a unique source capacity and both ends of
the delivery interval. Keep samples strictly between the pixel and
final-send events, before selection retirement. Match by ID within one
process. The worker still owns the source at each such sample. Skip
prepared frames because each transferred frame becomes a UI tile.
The [report](../PERF_E2E.md#选择后立即放大) keeps the existing logical
peak and separately reports the largest observed sum during overlap.

Run the diagnostic build from `33ddf5de` plus this measurement on the
M1 with the trace, atlas and offscreen flags above. Use four separate
`--perf-zoom` processes and a fifth `--perf-rapid` process with
`OXY_GPUI_SLOW_TOUR=1`. The table lists the file stems in order and
MiB at the frame of maximum overlap in each session. Tiles are already
included in the six owners. RSS is the separate process peak from
`/usr/bin/time -l`.

| Camera files | Overlap frames / all | Source | Merged tiles | Six owners | Sum at overlap | Peak RSS |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| L0104435 then DSCF0187 | 15 / 74 | 172.28 | 217.62 | 293.63 | 465.92 | 1160.86 |
| 2043.ARW | 6 / 62 | 160.89 | 156.03 | 167.68 | 328.58 | 1017.42 |
| nikon_z50 | 2 / 11 | 59.13 | 49.00 | 50.67 | 109.80 | 474.64 |
| DSC01419.HIF | 0 / 27 | — | — | — | — | 1535.02 |
| sony_fx3 then canon_eos_r6 | 0 / 27 | — | — | — | — | 492.61 |

The first JPEG had nine overlapping frames and the second had six.
The six-owner peak of 305.72 MiB in that session occurred on a different
frame. For RAW the 160.89 MiB is the decoded result in GPUI, after
sensor development. Metal device allocations reached 3174.61 MiB in
that run, while the image atlas peaked at 23.16 MiB. The native HIF
delivered its own tiles. FX3's entire conversion ran between samples at
168.832 and 210.010 ms. R6 moved 79,847,424 bytes of prepared frames.
A missing overlap cannot establish zero temporary memory.

The five sessions ended with zero trace drops, outstanding reads and
leases. Recomputing the 201 frame samples independently matched all
three observed peaks. Six older window logs and six older offscreen
logs with 240 zooms reproduced byte-identical reports. The 93 reporting
tests passed, including missing and duplicate events and boundary ties.
Queued tiles, other workers, allocations inside codecs and between-frame
peaks remain outside this measurement.

## Window comparison after centered JPEG delivery

On 30 December, compare the saved visible-tile build (`941bf936`)
with `c78294f2`. The second build includes centered delivery, the
subsequent probes, pressure handling and input fixes. This comparison
measures their combined effect. Use the local M1, warm SSD, normal
memory pressure and a 60 Hz display at 1080 × 1920. These are GPUI
frame callbacks. Physical presentation was not sampled.

Both optimized builds had `quality-check` enabled. Run
`node tests/perf/gpui-perf.mjs zoom 1 <files…>` with preview and
lease traces enabled and HIF sharpening off. Alternate AB, BA, AB
with fresh profiles, cycling 0, 50, 150 and 500 ms from selection.
Combine each arm with `tests/perf/gpui-zoom-report.mjs`. Reuse the
[ten JPEGs](2026-12-29-gpui-window.md#distant-thumbnails-before-the-first-jpeg-tile)
and [thirty mixed files](2026-12-29-native-browse.md#mixed-window-milestone).
Times below are P50 / P95 / maximum in ms. Focus and viewport have
the same distribution. Merge starts at selection, response and detail
at the actual zoom input.

| Observation | Visible tile | Centered delivery and fixes |
| --- | --- | --- |
| JPEG response with base, 27 | 16.65 / 16.66 / 16.66 | 16.65 / 16.67 / 16.68 |
| JPEG detail, 30 | 266.70 / 1015.66 / 1016.79 | 266.66 / 953.25 / 1008.13 |
| JPEG Full merge | 364.59 / 1024.22 / 1036.28 | 363.96 / 990.89 / 1049.17 |
| Mixed response with base, 87 | 16.65 / 16.66 / 16.68 | 16.65 / 16.67 / 16.68 |
| Mixed detail, 90 | 366.67 / 900.01 / 1150.03 | 333.35 / 950.00 / 1033.36 |
| Mixed Full merge | 521.32 / 974.74 / 1323.83 | 522.73 / 1036.02 / 1188.14 |

At input, 3 of 30 JPEGs had Full, focus and viewport ready in both
arms. Mixed Full readiness went from 11 to 12 of 90. Focus and viewport
were ready for 12 in each arm. The first photo in each window had no
base at input.

| Per session in run order | Visible tile | Centered delivery and fixes |
| --- | --- | --- |
| JPEG first response | 416.76, 382.29, 360.08 | 408.11, 361.70, 386.55 |
| JPEG first and slowest detail | 1016.79, 1015.66, 976.79 | 1008.13, 945.07, 953.25 |
| First JPEG tile merge to visible layer | 26.356, 30.273, 31.320 | 7.473, 3.238, 13.923 |
| Mixed first response | 144.48, 154.85, 135.34 | 145.28, 152.81, 164.59 |
| Mixed first detail | 544.47, 554.85, 518.68 | 545.28, 586.15, 577.44 |
| JPEG peak RSS, MiB | 1586, 1588, 1589 | 1584, 1613, 1583 |
| JPEG CPU, s | 7.30, 7.39, 7.25 | 7.24, 7.19, 7.11 |
| Mixed peak RSS, MiB | 2493, 3230, 3228 | 3031, 3228, 3215 |
| Mixed CPU, s | 22.45, 21.79, 22.08 | 21.95, 22.20, 22.08 |

| Scheduled delay | JPEG count | JPEG median / max, before → after | Mixed count | Mixed median / max, before → after |
| --- | --- | --- | --- | --- |
| 0 | 9 | 683.12 / 1016.79 → 683.14 / 1008.13 | 24 | 383.01 / 649.90 → 333.11 / 666.53 |
| 50 | 9 | 283.34 / 383.35 → 283.30 / 333.34 | 24 | 433.36 / 900.01 → 500.02 / 950.00 |
| 150 | 6 | 99.98 / 216.65 → 99.97 / 216.64 | 21 | 433.32 / 1000.02 → 416.67 / 1000.01 |
| 500 | 6 | 16.66 / 199.99 → 16.65 / 233.34 | 21 | 16.65 / 183.32 → 16.66 / 183.29 |

The offscreen JPEG delay at 150 ms did not repeat in windows.
At 500 ms, `DSC_0019.JPG` took 199.99, 199.99, 183.33 versus
200.00, 233.34, 199.99. Both builds used row order because all six
decodes started by 351.49 ms, before input. The longest took 400.30 ms
to decode. Repeating just the first four files in BA, AB, BA order
gave 183.34, 183.32, 183.33 versus 183.33, 199.98, 200.00. A difference
of one frame remains in two pairs.

The mixed P95 rose by 50 ms. At position 14, `nikon_z7.JPG` took
900.01, 900.02, 900.01 versus 916.69, 1033.36, 950.00. The first
input landed one frame earlier, the second decode took 690 ms and the
third base was ready at 420 instead of 379 ms. Replaying positions
13–18 separately in BA, AB, BA order gave 933.37, 916.71, 950.04
versus 916.69, 900.04, 900.04 on that file. Position 27, `2043.ARW`,
took 1150.03, 1000.02, 1000.02 versus 1033.34, 1000.01, 983.36 in
the main comparison. Keep the short repeats separate. The mixed
result does not establish parity.

For a separate pan check compare centered delivery at `6dada682`
with `c78294f2`. After Full, `L0104435.JPG`, `nikon_z50.JPG`,
`DSC00449.HIF` and `DSC00529.ARW` moved 4465, 1569, 2049 and
2049 pixels and returned to zero. Outward callbacks took 16.62–16.67 ms
on both builds. Return took 16.63–16.66 and 16.65–16.68 ms. The twelve
main sessions, twelve short checks and two pan sessions finished with
known targets, zero trace drops and no outstanding reads or leases.

## Centered detail during a RAW upgrade

The selected Full can already be developing the RAW when the first
zoom arrives. Until the dimensions arrive, a RAW draw can update the
active selection with its unambiguous centered 100% view. Fit and pan
clear the suggestion. Skip an update on lock contention. The worker
samples the most recent successful update once after the interim
upgrade, before sending dimensions. A later change cannot interrupt
delivery. Reuse the JPEG focus and viewport partition on random-access
pixels, with the same six-tile limit, storage, cancellation and row
order within each group. Embedded Full without an upgrade stays in
row order. A suggestion can become stale, affecting order only.

Compare `144fe76d` with this change on the M1 in Release, using fresh
profiles, the warm local SSD, offscreen zoom, atlas, preview and lease
traces and no HIF sharpening. First replay positions 25–28 of the
[mixed order](2026-12-29-native-browse.md#mixed-window-milestone)
with the [scan workload](2026-12-29-browse-admission.md#zoom-with-an-index-and-a-tag-scan)
in BA, AB, BA order.

| 2043.ARW at 150 ms, ms | Before | After |
| --- | --- | --- |
| Response | 22.90, 17.76, 20.99 | 23.48, 23.21, 23.23 |
| First tile merged to focus | 77.34, 70.41, 73.20 | 6.68, 8.96, 6.39 |
| Core Full worker | 867.35, 866.10, 869.52 | 1005.05, 864.74, 864.00 |
| Input to viewport | 1026.93, 1023.22, 1038.24 | 1108.07, 961.84, 964.42 |

B1 lost more time in development than it saved at delivery. Compare
again in AB, BA, AB order without background work. Use 2043.ARW through
2046.ARW, DSC00529.ARW, 1332.CR2, 1382.CR2, 1531.NEF, 1532.NEF and
DSC02948.ARW. Each session has four sensor upgrades and six embedded
Full images. These are all the sensor samples, by input delay.

| Photo and delay, focus and viewport ms | Before | After |
| --- | --- | --- |
| 2043.ARW, 0 | 1270.2, 1252.9, 1233.0 | 1164.5, 1171.0, 1203.5 |
| 2044.ARW, 50 | 1029.5, 842.3, 852.2 | 802.0, 770.3, 802.4 |
| 2045.ARW, 150 | 902.4, 831.2, 806.8 | 812.6, 775.4, 769.1 |
| 2046.ARW, 500 | 548.8, 405.3, 386.3 | 332.3, 365.4, 335.3 |

| Ten-photo sessions, ms P50 / P95 / max | Before | After |
| --- | --- | --- |
| Response with a base, 27 | 22.74 / 33.53 / 33.82 | 22.42 / 33.62 / 33.79 |
| Focus and viewport, 30 | 218.99 / 1252.89 / 1270.23 | 225.32 / 1171.04 / 1203.45 |
| Sensor focus and viewport, 12 | 842.35 / 1270.24 / 1270.24 | 775.38 / 1203.45 / 1203.45 |
| Embedded focus and viewport, 18 | 188.17 / 312.83 / 312.83 | 192.97 / 312.78 / 312.78 |
| First tile merged to sensor focus, 12 | 56.29 / 77.37 / 77.37 | 7.03 / 9.93 / 9.93 |

Subgroups use unrounded trace clocks. Position 8 was ready before input
in all six runs. The first responses took 51.36, 52.45, 53.43 versus
53.40, 57.68, 51.96 ms. CPU took 6.06, 6.23, 6.14 versus 6.23, 6.20,
6.22 s. Peak footprint was 3007, 3019, 3006 versus 2839, 2840, 2844 MiB.

All twelve sensor inputs gained earlier detail. The median time from
pixels to Full merge rose from 150.20 to 169.07 ms. Time through the
last send rose from 129.69 to 148.20 ms. Final handoff took 21.13
versus 20.56 ms. The offscreen harness draws every simulated frame.
Between the first nonempty and complete tile samples it usually took
six intervals before and seven after. This does not measure extra window
notifications. Keep the benefit limited to upgrades and recheck response
and Full completion in a real window. Every replay drained with zero
trace drops and no UI or reader leases.

The [camera tile check](../PERF_E2E.md#网格与胶片栏快速检查) confirmed that
the first tile covers the top left of the focus and that all 48 tiles
match a row-order read of the cached result. The native Apple Core
Image run took 1.53 s and the sandbox's LibRaw fallback took 2.53 s.
This compares each backend to its own output. The existing [camera
reference discrepancy](2026-12-29-gpui-handoff.md#leases-during-a-raw-upgrade)
remains separate.

## Timing the centered tiles

When the Full worker has a centered target and random-access pixels,
record the two completed groups in the existing trace. The producer
advances only after a successful send. A failed send therefore cannot
complete its group. If every viewport tile was in the focus group,
the two marks may share a timestamp. The marks are relative to the
same selection as the request and describe that delivery order only.
The viewer checks actual coverage separately. The report leaves old
and row-order records unchanged.

On the M1 replay five photos in Release offscreen with atlas, preview
and lease traces, HIF sharpening off. Run the
[staged control and scan](../PERF_E2E.md#放大时并行索引和标签扫描)
once each. Times below are elapsed ms **from selection** in each
run, control then scan.

| Photo | Pixels | First sent | Focus sent | Viewport sent | Focus callback | Full merged |
| --- | --- | --- | --- | --- | --- | --- |
| canon_eos_800d.JPG | 401.748 / 393.261 | 402.716 / 394.302 | 405.001 / 396.725 | 405.001 / 396.725 | 418.805 / 423.253 | 479.815 / 476.450 |
| sony_a7r_iiia.JPG | 316.431 / 314.367 | 317.074 / 315.326 | 317.654 / 316.048 | 317.655 / 316.048 | 343.804 / 322.193 | 468.977 / 441.407 |
| 2043.ARW | 1139.806 / 1125.129 | 1140.565 / 1126.055 | 1141.214 / 1126.647 | 1141.214 / 1126.647 | 1164.207 / 1147.094 | 1319.947 / 1297.650 |

The Sony JPEG joined the neighbor in both runs. The final two files,
1531.NEF and DSC00449.HIF, used an embedded image and native HEIF
respectively. Neither emitted a centered group. All ten inputs drained
with no drops or outstanding leases. The Metal quality run passed in
9.92 s. The native loupe, native HIF, zoom slider and grid snapshots
matched the earlier baseline byte for byte. These timings validate
the trace only. They do not measure presentation by a display.

## Waiting for the next RAW tile batch

To isolate the slower Full merge, replay 2043.ARW through 2046.ARW
in Release on the M1. Start each process with an empty profile, atlas,
preview and lease tracing enabled and HIF sharpening disabled. For each
pair alternate whether the upgrade uses row order (A) or the centered
target (B). Both orders send the same 48 tiles per image. Time preparation
through RenderImage creation and the channel send separately, retaining
the samples locally until all tiles have been sent. These are elapsed
times including scheduling. The channel still admits six large tiles.

The normal offscreen loop sleeps until the next simulated draw. As a
sensitivity check, also run ready tasks between draws after sleeps of at
most 2 ms, without advancing the virtual clock or adding a draw. This
temporary test changes when the consumer runs. It is unsuitable for
window budgets. The changes to the harness and the per-tile timers were
removed.

Lower medians over twelve upgrades per cell in ms. The count is sends
taking over 1 ms per image. Merge runs from pixels ready to Full merged.
Focus runs from the first tile merged to the focus callback.

| Dispatch | Order | Prepare | Send | Count | Merge | Focus |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Frame | A | 22.28 | 111.15 | 6 | 153.91 | 67.17 |
| Frame | B | 24.34 | 123.69 | 7 | 167.58 | 6.55 |
| Between draws | A | 21.38 | 9.93 | 3 | 35.63 | 22.70 |
| Between draws | B | 20.70 | 9.66 | 2 | 36.81 | 8.26 |

Raw merge times in ms, in photo order. The session order was BA, AB, BA.

| Dispatch | Order | Pair 1 | Pair 2 | Pair 3 |
| --- | --- | --- | --- | --- |
| Frame | A | 153.07, 170.52, 167.48, 143.53 | 147.82, 178.02, 144.42, 166.89 | 152.33, 162.30, 163.44, 153.91 |
| Frame | B | 167.58, 179.92, 180.08, 140.88 | 153.74, 172.60, 166.55, 162.76 | 183.06, 176.01, 174.02, 142.98 |
| Between draws | A | 68.23, 39.52, 33.30, 35.63 | 39.66, 31.65, 35.39, 35.66 | 41.21, 32.91, 39.08, 35.15 |
| Between draws | B | 40.53, 35.77, 37.84, 31.71 | 36.62, 36.62, 36.81, 38.24 | 38.92, 36.49, 37.81, 38.35 |

With between-draw dispatch disabled in the second build, a separate
BA pair gave median merge times of 163.98 and 146.56 ms respectively.
All 14 sessions drained with zero drops and no outstanding leases or
reads. The observed merge gap depends strongly on how often the test
dispatches the receiver. Keep the normal replay and queue limits intact.
Verify the window gap separately before treating this as a release win.

After removing the instrumentation, the [five-photo scan
check](../PERF_E2E.md#放大时并行索引和标签扫描) finished in 3.69 s for
the control and 3.35 s with scanning. Indexing and tag scanning finished
in 524 and 565 ms. Both sessions drained with no drops, leases or reads.
This single pair checks progress only. The Metal quality suite passed
in 10.05 s, including 40 edge checks. The regular Release window check
stopped before launch because the macOS console was locked.

## Preview reuse at the same zoom delay

Use [the saved report commands](../PERF_E2E.md#选择后立即放大).
For each planned delay and, when a photo list exists, each file
extension and delay, split the zoom outcomes by decoded Fit reuse.
The sample must belong to the same selection in the same session.
Missing or duplicate samples remain unknown. A reused Fit can still
arrive after input. The flag alone says nothing about disk residency
or whether the app could draw a base at input.

Compare the old parser at `2fe7b331` with the new one on 178 saved
window JSON inputs. Process each file separately. Both rejected the
same two incomplete mock display reports. For the 176 accepted files,
all previous values matched after excluding the new nested groups.
Of 3,193 recorded zooms, 187 reported reuse, 2,347 reported no reuse
and 659 had no unique observation. The counts include archival copies.
Of 708 per-report format and delay combinations, 52 contained both
observed outcomes. Processing after reading the inputs took about
162 ms per parser. These counts check compatibility only.

Four saved `--pan` runs with 36 zooms each over 2, 4, 8 and 12 JPEGs
took 59.55 s of recorded wall time. Recomputing all four after loading
the files took 8–10 ms. They reused decoded Fit 34, 32, 28 and 11 times
respectively. The twelve-photo loop had these nine JPEG observations
at a planned delay of 150 ms. Every input had a drawable base. The
photo number is its first position in the loop. Times are in ms.

| Photo | Selection | Fit reused | Full ready | Response | Focus and viewport |
| --- | --- | --- | --- | ---: | ---: |
| 3 | 3 | No | No | 16.63 | 166.65 |
| 7 | 7 | No | No | 16.66 | 200.00 |
| 11 | 11 | No | No | 16.64 | 216.66 |
| 3 | 15 | Yes | Yes | 16.66 | 16.66 |
| 7 | 19 | No | No | 16.65 | 183.31 |
| 11 | 23 | Yes | No | 16.62 | 33.31 |
| 3 | 27 | No | No | 16.64 | 66.66 |
| 7 | 31 | Yes | No | 16.66 | 16.66 |
| 11 | 35 | No | No | 16.63 | 216.63 |

Response P95 was 16.66 ms in both groups. Median viewport time was
16.66 ms with reuse and 183.31 ms without. This older run lacks
focus and viewport readiness markers. Full was ready once, and
visits also differ in order and other cache state. The small groups
do not establish how much time reuse alone saved.

## Distant reads before the new viewport is drawn

The last filmstrip callback can refill a thumbnail slot between input
and layout. In this interval neither an old visible tile nor a finished
page establishes coverage. Distinguish a viewport waiting for a draw
from a draw with no visible detail. A pending Space cycle still needs
layout to resolve its level. For paged JPEGs the previous completion
flag can apply to Fit or an old region. Recheck on the next draw
without invalidating the page or incrementing its revision early.
A finished ordinary Full is still available across view changes.

Both regression cases admitted distant reads too early before this
change. For a 7952 × 5304 source at 2× in a 688 × 456 logical viewport,
the top-left tile is visible at 20% and outside the viewport at 100%.
The second Space now holds new distant reads through the draw until a
center tile is visible. A separate paged case holds reads between Fit
and Actual and again during a pan. A covered pan, a failed region and
a completed non-paged image all release the hold. The existing Core
test checks that nearby and visible work can still start.

The M1 Release Metal replay used `OXY_GPUI_PAN=step` with
`--perf-zoom --offscreen`. Both photos moved 1024 px, returned to zero
and released all page tiles at Fit. Times are callback measurements
in ms, one sample each.

| JPEG | Initial response | Viewport | Pan | Back | Fit | Fit preview | Rezoom |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| fujifilm_gfx_100rf.JPG | 138.80 | 213.03 | 49.53 | 37.19 | 12.53 | 313.98 | 56.54 |
| fujifilm_gfx_100_ii.JPG | 23.04 | 51.55 | 43.73 | 21.51 | 17.53 | 183.39 | 37.22 |

The first photo had no base at input. The second had one. Both
completed with zero trace drops, leases and reads. This checks
retargeting and recovery. The exact callback ordering is forced only
in the regressions.

## Pixels held at the last tile send

A fast Full can finish between two offscreen samples. For the regular
[artifact path](../../apps/desktop-gpui/src/loupe/full.rs), the worker
still owns the source at the final send. Each call to
[`bgra_frame`](../../crates/oxy-media/src/preview_pixels.rs) has made a
separate tile. Its pixels are in the channel or in the viewer, which
retains them through the successful merge. A frame after that merge
can establish the total size of the output at the last send.

The [offline report](../PERF_E2E.md#选择后立即放大) requires one ordered
sequence of selection, pixels ready, tiles sent, Full merged and
selection ended. Require a stable positive tile byte count strictly
between the merge and retirement. Skip prebuilt tiles, native HEIF,
pages and ambiguous samples. For each eligible selection, add only
its source capacity and its output tiles. Keep the largest simultaneous
sum. This gives a lower bound on pixel storage during delivery.
The [sampled overlap](#full-source-pixels-during-tile-delivery)
includes four other image owners plus the recent and neighbor cache
alongside the source. It measures a different quantity. Neither measure
covers decoder scratch allocations.

Replaying the [six JPEG sessions and two mixed sessions](2026-12-29-gpui-pressure.md#gpui-jpeg-replay)
took 31–33 ms after reading the logs. No additional events, sampling
or application runs were needed.

| Session | Eligible selections | Peak selection | Source bytes | Copied tiles | Sum MiB |
| --- | ---: | --- | ---: | ---: | ---: |
| Each JPEG run | 10 of 10 | 1, RGB | 180,652,032 | 240,869,376 | 402.00 |
| Each mixed run | 4 of 5 | 3, 2043.ARW | 168,709,632 | 168,709,632 | 321.79 |

Eight JPEG deliveries had no frame while the source was live.
The two HIF deliveries used a different path and remain excluded.
Do not add these sums to other frame totals, compressed input,
device allocations or process memory.
