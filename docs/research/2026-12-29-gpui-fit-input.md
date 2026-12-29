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
