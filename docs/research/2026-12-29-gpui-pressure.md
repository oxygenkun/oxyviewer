# GPUI zoom during a selection change or memory pressure

Tests on Apple silicon with isolated profiles and local camera files. The
starting tree was `36636c14`. Each check below names what it can measure.

## Cancelling a RAW neighbor during lookup

An embedded Full for the previous selection and the newly selected Preview
serialize extraction for the same file. If the background worker was waiting
for the disk index after taking the extraction lock, it could start LibRaw
even though the selection had already cancelled it.

Hold the cache file lock, wait for the worker to own the extraction lock,
cancel the neighbor, then release the cache lock. Both the empty ARW control
and a private copy of `2043.ARW` recorded a source start before the fix.
Both now return cancellation without a source start or a cache entry and
release the extraction lock. The following foreground request reads the
1616 × 1080 embedded Preview of the same camera file. The two Release cases
took 0.05 s after compilation.

```sh
cargo test --locked --release -p oxy-media --lib -- cancelled_embedded_lookup --include-ignored
```

A cache hit still goes through normal delivery. A miss rechecks cancellation
before extraction, and an already running extraction rechecks on return
before metadata work or recording a failure. This test counts avoided work.
It does not time an interruption inside a native call.

## Measuring the shared cache

Replayed existing Release logs with `tests/perf/gpui-zoom-report.mjs`.
For each offscreen frame, the recent Preview and neighbor counts come from
the same lock acquisition. The report keeps both from the frame with their
largest sum. The combined peak of all six pixel owners is a separate event.

| Replay | Selection at shared peak | Recent bytes | Neighbor bytes | Shared bytes | Sum of separate maxima |
| --- | ---: | ---: | ---: | ---: | ---: |
| Zoom, d4 | 8 | 268,394,496 | 0 | 268,394,496 | 348,241,920 |
| Slow tour, far b1 | 1 | 33,619,968 | 162,521,088 | 196,141,056 | 229,699,584 |

In the first replay the sampled shared peak left 40 KiB under the 256 MiB
limit. The largest sampled total across all six owners came at selection 27.
These observations omit allocations between samples and exclude temporary
decoder storage and GPU memory.

The window footer provides a separate registry high water mark for encoded
payload lengths. A saved window run reported 2,541,959 bytes. All six
[mixed window sessions](2026-12-29-native-browse.md#mixed-window-milestone)
reported 307,004 bytes each. Comparing those 180 selections against archived
JSON after removing only the new registry and neighbor producer fields gave
identical results. Missing registry data stays absent, distinct from a
measured zero. File-backed entries do not contribute payload bytes.

## Dragging before the source size arrives

The thumbnail could erase a drag while waiting for source bounds. Two
regressions returned (0, 0) before the change. A direct Actual command now
preserves (42, −30). A half step around (80, −60) followed by one pixel
of pan preserves (41, −30). When the matching Full doubles in both axes the
second offset becomes (82, −60). A 75% request with only six pixels of
horizontal travel and no vertical travel stops at (6, 0).

For a controlled Release check, a temporary offscreen probe withheld
thumbnail and metadata size hints until a photo or Full size was available.
Single-file runs with ARW, HIF and JPEG already had source dimensions at
their first drawable layer and did not exercise this case. With `2043.ARW`
followed by `nikon_z50.JPG`, Actual was issued 56.77 ms after the second
selection. The probe called the normal pan handler on its 341 × 512
filmstrip thumbnail with (42, −30) logical pixels.

The thumbnail stayed centered at (152.5, 28) in a 534 × 400 viewport.
The first 3712 × 5568 source layer at 2× display scale retained the drag
and drew at (−619, −1222), exactly the expected offset from the centered
origin of (−661, −1192). Both selections finished with zero outstanding
leases or reads. The temporary probe was removed. This is a geometry check
with a deliberately delayed hint, separate from the timing samples below.

### Normal offscreen replay

One isolated Release replay before and after, using the unmodified probe
with `OXY_GPUI_PAN=1`. Values in ms are input to the first matching layer
and input to complete viewport coverage, sampled by the offscreen loop.

| File | Target delay | Response before → after | Viewport before → after | Outward offset in both runs |
| --- | ---: | ---: | ---: | ---: |
| sony_fx3.JPG | 0 | 33.96 → 37.21 | 122.43 → 119.18 | 1586 |
| DSC01419.HIF | 50 | 23.65 → 25.53 | 403.26 → 358.35 | 4218 |
| 2043.ARW | 150 | 22.68 → 23.00 | 580.95 → 370.94 | 3442 |
| nikon_z50.JPG | 500 | 21.24 → 21.31 | 21.24 → 21.31 | 1322 |

Every return reached zero. In a separate 500 ms tour from Nikon to ARW,
the final response was 30.56 → 30.57 and viewport coverage was
1164.44 → 1111.16. Both new runs drained all leases and reads with zero
dropped trace events. All four pan responses were slightly slower in this
single pair. This sample cannot establish a latency change or qualify the
window budget. The session was locked.

### Checking the four response times

Repeat just the four-file pan sequence in AB, BA, AB order. Use the
GPUI sources from `36636c14` for A and `a164e5d5` for B. Both use the
same Release compiler arguments and the same new Core and media libraries.
Only the GPUI sources differ. Each process uses a fresh profile, local
SSD files, `quality-check`, preview and lease tracing and atlas samples.
The OS file cache was uncontrolled. Offscreen results below are in ms.

| File | Actual input after selection A / B | Response A / B | Focus and viewport A / B |
| --- | --- | --- | --- |
| sony_fx3.JPG | 0.83, 0.20, 0.20 / 0.75, 0.23, 0.20 | 37.98, 30.23, 36.33 / 34.33, 40.40, 38.34 | 121.02, 135.46, 98.16 / 135.77, 118.46, 129.46 |
| DSC01419.HIF | 51.59, 66.37, 53.83 / 65.41, 70.28, 66.52 | 24.29, 26.77, 22.20 / 27.53, 26.60, 26.93 | 396.05, 356.03, 398.31 / 396.96, 355.65, 372.72 |
| 2043.ARW | 172.11, 161.47, 167.22 / 153.33, 151.30, 168.31 | 23.42, 21.12, 23.28 / 23.28, 22.47, 21.72 | 335.88, 375.84, 341.50 / 323.11, 367.16, 319.31 |
| nikon_z50.JPG | 512.93, 501.21, 503.53 / 507.47, 510.31, 516.47 | 15.03, 21.65, 21.03 / 20.51, 21.79, 21.10 | 15.03, 21.65, 21.03 / 20.51, 21.79, 21.10 |

Only the first input lacked a base and only the fourth already had Full
in all six runs. All 24 pans reached the same outward offsets as above
and returned to zero. Each run peaked at 72,414,336 shared cache bytes
and ended with no dropped rows or outstanding leases or reads.

None of the three pairs repeated the simultaneous four-file slowdown.
The Nikon response was slower in all pairs by 5.48, 0.14 and 0.07 ms.
Its median difference was 0.07 ms. First-file viewport medians were
121.02 and 129.46 ms. Actual input timing also varied, especially on HIF.
Keep the geometry fix. These short checks do not establish equivalence or
an improvement in window latency.

## Idle memory pressure

The macOS callback restricted new work, but existing pixels could remain
until the next selection. A Release service test opened `canon_eos_r6.JPG`
and waited for the neighbor worker to predecode `nikon_z50.JPG` followed
by `sony_fx3.JPG`. It invoked the production handler with a simulated
critical notification, without selecting another file.

| CPU cache bytes | Before notification | Old after 2 s | New after worker wake |
| --- | ---: | ---: | ---: |
| Recent Preview | 33,558,528 | 33,558,528 | 33,558,528 |
| Predecoded neighbors | 130,704,384 | 130,704,384 | 82,673,664 |

The idle worker released the 48,030,720 bytes of the farther Sony. The
next Nikon Full consumed the retained predecode once. After shutdown both
read and UI lease counts were zero. This measures retained CPU allocations,
without inducing system pressure or attributing an RSS change.

The callback tries an empty wake on the existing single-slot channel.
Real work can replace it and performs the same check before processing
the batch. A busy native read can delay the check. The worker reads
pressure, direction and current selection under the cache lock and drops
retired buffers outside it. A stale foreground worker cannot trim a new
selection. Grid and video selections update the protected path even when
they schedule no foreground Preview.

The focused Release run covered ten cases in 1.00 s after compilation,
including changed direction, switching to the grid, pressure recovery,
hidden textures, retained readers, early pan and real camera handoffs.

```sh
cargo test --locked --release -p oxyviewer-gpui --bin oxyviewer-gpui -- \
  actual_keeps idle_pressure_ idle_trim_rechecks pressure_stops_distant \
  critical_pressure_releases_only critical_pressure_preserves \
  next_camera_full_consumes_predecoded_pixels pan_over_a_fitted_thumbnail \
  --include-ignored --nocapture
```

## An outstanding RAW upgrade

An interim Full ends the GPUI neighbor batch while Core may still be
developing a larger image. In `dfead8a1`, critical pressure trimmed CPU
pixels but left this distant subscription in place until completion.
The worker now retains the slot number with the request ID. On observing
critical pressure between batches, it withdraws the distant subscription
outside the selection and cache locks. It leaves the first slot alone.

An isolated Release test obtained the 1616 × 1080 interim image from
`2043.ARW` in the second slot and joined another request to the same
upgrade. The control never observed one remaining subscriber before the
job finished. With the change, the final run observed two subscribers
fall to one 1.16 ms after invoking the critical pressure handler. The
test polls queue diagnostics at 1 ms intervals. This is one observation,
with concurrent build activity. The remaining reader received a satisfied
Full at the original revision. Both read and UI lease counts returned
to zero. This does not measure interruption of native work.

```sh
cargo test --locked --release -p oxyviewer-gpui --bin oxyviewer-gpui -- \
  pressure_after_raw_neighbor_interim --ignored --nocapture
```

The default short suite also checks a simulated interim reply with a
prepared request. Critical cleanup withdraws the second slot, preserves
the first for a subsequent explicit reset and leaves another ID for the
same file usable.

## Pressure during a neighbor read

The nearest position can stay eligible while its pixel allowance shrinks.
GPUI now checks the pressure limit against the known dimensions before
Core lookup and submission, at each 1 MiB copy checkpoint and when the
decoder checks cancellation. The shared-space checks still include the
input capacity when available. A temporary drop in free space can skip
one candidate without revoking the remaining batch. A decode already
claimed by the current Full can finish under foreground ownership.

On the M1 SSD, a temporary Release build based on `5450c8b5` switched
only this guard. Each offscreen `--perf-rapid` process used isolated state,
warm OS pages, the Metal atlas and `OXY_GPUI_SLOW_TOUR=1`. Two 500 ms
selections of `sony_fx3.JPG` preceded `DSC_0293.JPG` (8256 × 5504).
The test injected Critical at a fixed cancellation check, without
creating system memory pressure. A used the previous guard and B the new
one. The measures below count application copies and decoder time.

| Injection | Order | A | B |
| --- | --- | --- | --- |
| After the first block | AB, BA, AB | 24,226,941 bytes in 4865 / 4328 / 4548 µs | 1,048,576 bytes in 817 / 834 / 722 µs |
| After reading, just before JPEG decode | BA, AB, BA | 136,323,072 RGB bytes discarded after 339,057 / 343,820 / 362,182 µs | No pixels returned, 7 / 7 / 7 µs |

The requested file length was identical. Neither arm started a decode
in the first experiment. With the smaller `canon_eos_r6.JPG` at the second
checkpoint, both arms retained 79,847,424 bytes and the following selection
hit the predecode. All 14 traces drained without dropped events, remaining
leases or readers.

| Final selection, ms | Response A → B | Focus and viewport A → B |
| --- | --- | --- |
| First block | 28.30 / 27.81 / 26.61 → 27.62 / 27.48 / 26.97 | 422.31 / 402.33 / 404.65 → 403.11 / 404.85 / 407.68 |
| Before decode | 28.31 / 29.19 / 26.38 → 27.90 / 26.69 / 27.98 | 409.57 / 414.73 / 421.42 → 411.56 / 385.89 / 410.79 |
| Canon control | 26.33 → 26.12 | 71.87 → 67.31 |

This demonstrates avoided work. The short replay cannot establish a
window latency gain, physical disk traffic or interruption of a native
call already in progress. A registry regression tests the exact 128 MiB
limit, one extra row, recovery and generation changes.

## Zoom and pan before the next draw

The mouse and horizontal scroll handlers used the last rendered bounds.
At Fit, a pan immediately after a zoom could reset both axes. Recalculate
the scaled dimensions from the current zoom and the displayed image.
Clamp the zoom anchor first, so a movement back from an edge takes effect
immediately. An effective change of offset or scale also invalidates the
last visible tile for distant filmstrip preloads until the next draw.
The selected photo, visible thumbnails and in-flight work keep their slots.

The regression zooms to twice Fit around (80, −60), then pans by (1, 0).
Without an intervening draw the old result was (0, 0). Both orders now
yield (−79, 60). Near the edge both yield (−348, 267). This covers 1×
and 2× backing scales and a temporary thumbnail. Another regression
checks the filmstrip hold after a pan moves the only visible tile
outside the viewport, then returns to the center and zooms again.

The Release Metal check used the [standalone Nikon Z 50](../PERF_E2E.md#选择后立即放大).
In one window update it switched from Fit to Actual and delivered an
8-point horizontal scroll to the existing layer. The next draw preserved
the offset, selection and original tiles. The earlier attempt with
`L0104435.JPG` failed the pre-existing early-original assertion before
the gesture. This fixture passed the ordinary Full and pan checks below.
All 15 baseline scenes passed. The native loupe, native HIF and zoom
slider PNGs matched byte for byte. Partial and complete edge checks
reported zero mismatches at 1×, 1.25×, 1.5×, 2× and 3×.

One pair on the same local M1 used `OXY_GPUI_PAN=1`, the atlas, preview
and lease tracing with `--perf-zoom --offscreen`. The earlier centered
JPEG build ran first. Values are milliseconds, in selection order.

| Input | Response | Focus and viewport | Pan out | Return |
| --- | --- | --- | --- | --- |
| L0104435.JPG, no base | 395.63 → 318.58 | 883.34 → 891.31 | 16.74 → 13.50 | 23.19 → 21.90 |
| nikon_z50.JPG | 22.68 → 23.08 | 52.32 → 49.80 | 25.35 → 25.57 | 10.83 → 10.92 |
| DSC00449.HIF | 20.33 → 22.98 | 147.17 → 139.51 | 14.13 → 14.06 | 22.70 → 22.36 |
| DSC00529.ARW | 19.90 → 20.69 | 19.90 → 20.69 | 20.57 → 20.70 | 20.82 → 21.26 |

Both runs returned to zero on all four photos and drained all leases,
readers and trace events. These timings cover ordinary panning after
Full and cannot establish a window speedup. A separate pinned camera
run with `--full --enforce-budgets` on these four and `DSC_0293.JPG`
passed native readback and coverage. The slowest first and repeat previews
took 411.778 and 4.914 ms against the 800 and 150 ms service limits.

## Grid selection after the first trim

Under Critical pressure the first idle trim can protect the current
photo and its comparison partner. A subsequent grid or gallery video
selection changes the protected path without scheduling a Fit load.
If either cache still has entries, the existing selection update can
request another nonblocking wake. The neighbor worker rechecks pressure
and the latest selection before trimming. A real batch already queued
also performs the check. No pixels are dropped on the UI thread.

The service regression waits for the first trim to remove the oldest
of three generated 80 × 60 previews, then changes the grid selection
without another pressure event. The old service retained 28,800 bytes
after two seconds. The updated service released the pair. Separate
checks keep the same path protected, restore Normal before a delayed
wake and confirm the next Full can still consume the nearest predecode.

A temporary Release build based on `7268490b` toggled the second wake
in three AB, BA, AB pairs. Each isolated process on the M1 SSD visited
`sony_fx3.JPG`, `nikon_z50.JPG` and `canon_eos_r6.JPG` through the GPUI
preview service. After one simulated Critical notification it selected
`DSC_0293.JPG` in the grid. All six went from 100,737,024 to 67,117,056
cached bytes on the first trim. Without a second wake all three still
held 67,117,056 bytes at 350 ms. With the wake, all three measured
zero within 2.566 / 2.565 / 2.570 ms of selection, sampling at 2 ms
intervals. The held photo still exposed 44,744,704 bytes in all runs.
UI and reader leases drained. The measurement covers the CPU cache,
excluding system memory pressure, process RSS and GPU allocations.

## Successive zoom inputs

The pan correction alone left another case. A second wheel step or
absolute zoom could scale the first step's offset before the layer
clamped it. Store the last displayed image dimensions and backing
scale in the loupe. Use the same geometry for zoom and pan, applying
each zoom's bounds before the next input. A temporary thumbnail can
bound a relative step, while absolute targets still wait for the true
pixel dimensions. The geometry is cleared when the layer goes away.

At 6400 × 4800 in an 888 × 656 viewport, zoom twice by 1.25 around
(320, −240). Before the fix, skipping the intervening draw changed
(−150, 118.75) to (−180, 135). Both sequences now give (−150, 118.75).
Tests cover 1× and 2×, an initial thumbnail, and replacing the second
step with Actual or 75%.

A temporary Release build based on `7268490b` toggled the extra clamp.
With the Nikon Z 50 already at Full, return to Fit before each run.
Dispatch two vertical 5.5-line scroll events at (510, 140) through
the GPUI window in the offscreen Metal check. Both variants reached
0.12827681 from 0.08261494, preserving the selection and original tile.

| Input spacing | Vertical offset, old → new | Drawn top, old → new |
| --- | --- | --- |
| Same update | 99.12265 → 88.29526 | 0 → −11 |
| Draw between inputs | 88.29526 → 88.29526 | −11 → −11 |

The final build passed the same 15 scene comparisons and 40 edge checks.
The four-photo pan replay above returned to zero with no dropped events,
leases or readers remaining. In that order, response times were 340.68,
19.75, 18.13 and 18.87 ms. Focus and viewport took 923.70, 63.43, 160.52
and 18.87 ms. The first three focus times were higher than in the prior
single run. This is a geometry check, with no window latency conclusion.

## The Fit texture behind the grid

The grid and standalone video can keep a selected photo alive without
drawing the loupe. On macOS, check whether its Fit texture can be released
on the next ordinary viewer draw, before choosing which view to paint.
The same checks still protect incomplete Full frames, zoom, pending input,
dragging, paged images and busy caches. No additional redraw is scheduled.

The Release Metal check opens a 4608 × 1024 gradient JPEG in an isolated
profile, draws Fit, completes all five tiles and opens the grid. The test
injects pressure and looks up the existing atlas entry without uploading it.
It then returns to the same selection under normal pressure.

| Mapped Fit bytes | Warning | Critical | Back in the loupe |
| --- | ---: | ---: | ---: |
| Before | 15,859,712 | 15,859,712 | 15,859,712 |
| After | 15,859,712 | 0 | 0 |

The CPU photo and five tile mappings survived. The check took 0.22 s
after compilation. The separate quality run passed 15 scene comparisons
and 40 edge checks in 10.85 s. This measures an atlas mapping under
injected pressure. Process memory, OS pressure and the standalone video
transition were outside this check.

## A neighbor finishing its digest after Full

A neighbor can finish preparing pixels and still be hashing its
compressed source when the user selects it. Register the pending
publication before the last selection check. If the selected Full
arrives first, it revokes that pending write whether it found a
completed entry or will decode locally. Keep the digest and geometry
check for completed entries. The Full carries the selection generation
so an old A cannot consume or revoke work for a later A after A → B → A.

A temporary test used the 19,898,689 byte JPEG from the 2043.ARW
development on this M1. Decode it into an RGBA buffer, register a
pending neighbor, select A, request Full and let the delayed neighbor
complete. With the original conversion-only revocation the neighbor
cache retained all 168,709,632 bytes (7952 × 5304 × 4). With the same
input and ordering it retained zero. This is a forced ordering. It
measures neither how often it occurs nor the process peak. The permanent
small tests also cover a cache hit, an unrelated path and a stale Full
arriving both before and after publication.

## Dragging the navigator between zoom steps

The navigator converted a drag using the dimensions captured by its
last draw. A keyboard step could already have changed the main view.
Use the latest magnification with the displayed source size and device
scale, just as the main canvas does. A drag with no active starting
point cannot restart after Fit or a reset.

For an 8000 × 6000 frame in an 888 × 656 logical viewport at 1×, start
at 20%, increase to 25%, then move the navigator 12 logical pixels left.
Without an intervening draw the previous conversion shifted the image
146.94 logical pixels instead of 183.67. The regression now gets 183.67
in both orders. This exercises the conversion and pan bounds in memory.
The real window was locked, so pointer delivery remains unmeasured.

## Packing Fit while the selection can change

A prepared Fit frame could spend a full frame interval making a
speculative cache copy before delivery. Check the selection, pressure
and shared budget before packing each 256 Ki pixels. Fill equal-length
slices in one pass over the source, reducing alpha while copying BGR.
On any non-opaque pixel, release the partial copy and check the full
four-byte cost before copying BGRA in blocks of at most 1 MiB. The
cache mutex never spans a pixel copy. There is still a final check
before publication. Active readers keep their own references.

On the M1, resize the Sony A7R IIIA JPEG to 4096 × 2732 outside the
timed section, then feed both implementations the same BGRA buffer.
A standalone optimized Rust probe alternated AB and BA, discarded two
warm-up pairs and timed 30 pairs per case, including a budget lock
and disposal of the result. The cancellation case denied the second
admission. Alpha cases changed one byte of the test buffer. Both
round trips matched the complete input. The permanent tests also
cover a chunk boundary inside a row, hidden colors and cancellation
during the four-channel copy.

| Case | Previous P50 / P95 ms | Chunked P50 / P95 ms |
| --- | ---: | ---: |
| Opaque | 17.42 / 17.63 | 1.49 / 1.90 |
| Revoked after 1 MiB | 17.41 / 17.53 | 0.030 / 0.043 |
| First pixel transparent | 18.83 / 19.59 | 1.47 / 2.05 |
| Only last pixel transparent | 18.85 / 19.31 | 2.86 / 3.43 |

Chunking alone left the opaque median near 17.41 ms. A separate
alpha pass took 18.71 ms. Filling blocks of 16 pixels took 5.51 ms.
Keep the direct slice loop for packing. For unpacking, the same change
raised the median from 1.95–1.96 to 2.03–2.04 ms over three independent
runs of 30 pairs, so unpacking retains the old implementation.

### GPUI JPEG replay

Use the [ten JPEGs in this order](2026-12-29-gpui-window.md#distant-thumbnails-before-the-first-jpeg-tile)
with `--perf-zoom --offscreen`, atlas and both traces. One Release
quality build alternated the original packing routine at `46207d27`
(A) and the slice loop (B). Only this temporary build included the
selector and timers. Each process had a new profile. The OS cache
remained populated. All six sessions packed 344,002,560 bytes each
in total, with 10 unique selections, zero drops and no outstanding
leases or reads. The table below reports peak memory separately.

| Metric in ms | A P50 / P95 / max | B P50 / P95 / max |
| --- | ---: | ---: |
| Pack, 30 each | 17.64 / 20.18 / 20.22 | 1.69 / 2.11 / 2.28 |
| Fit pixel work, 30 each | 195.16 / 439.65 / 456.39 | 179.12 / 426.31 / 431.84 |
| Fit frame callback, 30 each | 229.63 / 467.44 / 541.24 | 216.69 / 449.18 / 467.30 |
| Response with base, 27 each | 22.68 / 24.19 / 32.77 | 22.94 / 24.55 / 24.72 |
| Focus and viewport, 30 each | 290.91 / 861.70 / 956.22 | 279.75 / 842.04 / 877.77 |

| Process | Wall s | User + kernel s | Peak RSS MiB | First response without base ms | First and slowest viewport ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| A1 | 7.15 | 7.78 | 1541.53 | 336.10 | 956.22 |
| B1 | 5.89 | 7.56 | 1541.45 | 337.89 | 877.77 |
| B2 | 5.86 | 7.47 | 1549.42 | 325.17 | 842.04 |
| A2 | 6.14 | 7.70 | 1549.80 | 314.59 | 861.70 |
| A3 | 5.84 | 7.61 | 1539.69 | 320.67 | 856.57 |
| B3 | 5.74 | 7.44 | 1539.73 | 318.67 | 840.58 |

Each arm had three focus, viewport and Full hits at input. The change
reduces packing cost. It does not establish better input response or
lower process peaks. At 500 ms planned delay the viewport median rose
from 21.63 to 21.95 ms. The offscreen callbacks cannot establish window
latency. The macOS console remained locked.

After removing the comparison code, Metal quality passed in 10.03 s,
including all 40 edge checks. The Sony A7R IIIA and Canon EOS 800D
passed native readback and preview budgets. Their first and repeat
previews took 280.19 / 4.80 and 267.20 / 4.76 ms. A single five-photo
mixed run finished in 3.40 s with scanning and 3.24 s without. Index
and tag work finished in 532 and 556 ms. Neither run lost trace events
or left outstanding leases or reads.

## Releasing hidden photos after successful removal

The undo window hides the selected paths and moves to a new selection
or clears it. Preserve the recent Fit and the prefetched image during
this window. Only when the operation succeeds and the current session
retires a hidden path, remove its cached pixels and withdraw any
publication still hashing that path. Subsequent batches use the visible
order. An earlier batch registers publication before checking its
selection, so a late digest cannot write the retired path back.

An explicit reopen can start a new Fit while undo is available. Remove
its cache destination on success without cancelling the selection, a
borrowed reader or a Full decode. A later selection can cache the path
normally. The cache releases pixel buffers outside the lock. The file
operation, recovery and undo decisions are unchanged.

With simulated critical pressure the protected pair and nearest
neighbor retained an 8 × 6 Fit and a full image after removal. The new
tests recover those 336 bytes of shared capacity, preserve the other
photo and keep the borrowed Fit readable. A late digest and Fit also
left 336 bytes before this fix and now retain zero. The existing
`standalone_jpeg_interim_yields_to_fit_and_is_not_cached` test uses the
Nikon Z50 JPEG with an isolated profile. After moving to the next grid
selection the recent cache still held 33,558,528 bytes. Simulating the
successful retirement released that entire charge. This test took
0.94 s after compilation. It never requests a filesystem removal.
These figures describe cache capacity. Other holders can keep the
pixels resident.

## Panning before any image

At `83b881dc`, scrolling 42 logical pixels right and 30 up after an
early 100% command left the displacement at (0, 0) unless a thumbnail
had already drawn. Use the same displacement while the stage is empty.
Test 100%, 75% and a twofold zoom around an offset point, both with and
without an intervening 80 × 60 thumbnail. All three pairs now agree
when the 8000 × 6000 source arrives. The first two end at (42, −30)
and the relative zoom at (−38, 30). Clamping, invalid scrolls, pending
Space and reset have separate checks. No extra empty frame is requested.

## Visible tile updates

At 20% on a 2× display, the left edge of the tile at source x = 7168
could be reported inside a 688 point viewport although it drew at
exactly 688. Use the same snapped edges in both paths. A shift to
687.5 still requests a frame. The old notification test failed only
at the first position. A missing initial layout still allows a wakeup.

Separately, cover the photo with the standalone player in a GPUI test
context. Send Begin and two tiles in three independent frames. Observe
three notifications before the change and zero afterwards. Both tiles
are retained. Finished still sends one notification and defers neighbor
work. The Release quality check with a six-second Y4M clip also loaded
HIF Full and details behind the player. Escape restored the selection,
first tile and deferred work. The 15 baseline scenes and 40 edge checks
passed. The missing preview and detached directory probes logged their
expected failures. The display was locked.

With a new profile, replay Z50 JPEG, 2043.ARW, DSC_0090.HIF, Z 6 TIFF
and `_PAN0301.HSP` with `--perf-zoom --offscreen`, panning out and back.
Response proxies in ms were 100.74 without a base and 23.09, 22.30,
23.32 and 28.18 with one. All five returned to zero offset, with zero
lost trace events and no remaining read or UI leases. The HSP viewport
took 3034.26 ms. The trace revealed repeated work on a selection change.
This short run checks behavior only, without a window latency claim.

## Withdrawing a distant upgrade at warning

Warning already prevented new distant work. A RAW neighbor that had
returned an interim image could still hold a subscription until critical
pressure or another selection. Wake the single worker through the existing
bounded channel at either level. A queued batch performs the same check.
Read the current pressure before acting. During normal recovery the next
batch can still be restricted to one slot, even though the delayed wake
should leave existing work alone.

With a fresh profile and `2043.ARW`, wait for two subscribers on one
development. Both warning and critical tests saw the count fall to one.
The remaining subscriber received the final image. The selected photo
stayed current and both UI and read lease counts returned to zero.
A controlled admission test checked the nearest slot and recovery before
the wake. Warning kept resident pixels. Critical pressure still reclaimed
distant pixels while idle.

The same worker now rechecks a pending publication between 1 MiB chunks
of the source digest. In a deterministic 2 MiB plus one byte test, the
selected Full took the path at the second checkpoint. Only the first MiB
was hashed and no entry was published. A subsequent complete publication
matched the one-shot digest on retrieval. Hashing stays outside the cache
mutex and publication still checks the generation and available bytes.
