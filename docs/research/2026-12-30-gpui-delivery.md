# GPUI zoom callbacks and pending updates

## A draw for each zoom input

In a window, a frame callback can run after a worker response was
merged and before the next layout. The old probe checked the latest
pixels at that callback. It could record coverage, pan again or move to
the next photo before building a layer for the requested view.

The [replay](../../apps/desktop-gpui/src/loupe/probe.rs) now resets
its observation at each input. At layer construction it records whether
there is a drawable base, detail at the focus point, or detail across
the viewport. Only the next callback can report the observed milestones.
Fit can show a thumbnail first. Wait for its preview before zooming again.
These steps run even with the detailed trace off. They only affect
performance replay. There is no OS presentation timestamp here.

The [report](../../tests/perf/gpui-zoom-report.mjs) uses the
`proxy=layer` marker on each input. Keep the historical `state`
measurements for diagnosis. Mixing the two clocks would bias comparisons.
In 22 saved window sessions with trace, 17 of 90 initial inputs had
input, target layer and callback in order. In 45 the callback came
first and 28 had no observed target layer. All 90 remain in the report.

On the 60 Hz M1, one fresh Release window with tracing and the atlas
enabled used nikon_z50.JPG, DSC00449.HIF, DSCF1025.JPG and nikon_d850.tif.
The four inputs were scheduled at 0, 50, 150 and 500 ms. Times below
are ms from each selection. The build ran during this ordering check,
so these are unsuitable for latency comparisons.

| Photo | Input | Target layer | Callback |
| --- | ---: | ---: | ---: |
| Z50 | 2.994 | 635.377 | 650.934 |
| 449 | 66.654 | 483.565 | 499.999 |
| 1025 | 166.700 | 300.196 | 316.673 |
| D850 | 500.019 | 916.881 | 933.361 |

An offscreen step replay on the Z50 and 449 also observed all six
targets in order, including the two return pans. Both sessions ended
with zero outstanding leases and reads.

With tracing off, the offscreen `OXY_GPUI_PAN=step` replay also
completed on fujifilm_gfx_100rf.JPG and fujifilm_gfx_100_ii.JPG. Each
moved 1,024 px and back, released every tile on Fit and waited for its
preview before zooming again. The final actual-size callbacks took
54.60 and 53.55 ms. No reads or leases remained.

## Holding back post-edit refreshes

A large rating, flag or color edit invalidates each successfully written
path. Previously the edit worker then requested every summary at selected
priority and collected a vector of initial projections only to discard it.
Limiting the number merged per UI update left both the queue and the
backlog of distinct paths free to grow with the selection.

GPUI now shares a window of two 256-path batches across edits. The
[edit worker](../../crates/oxy-core/src/metadata/service.rs) finishes
the same writes and invalidations in order, even on partial failure.
Only the subsequent refresh can wait. It takes a
[slot](../../crates/oxy-core/src/metadata/refresh.rs) before acquiring
the path gate and drops each immediate result in turn. It reads the
selected successful target first and checks its result at its original
position. Other batch reads use visible priority so they cannot occupy
the reserved selected worker. Explicit details and single-photo edits
bypass this window.

Each new read and its projection and tag notifications share one slot
until the last reference is gone. This includes optimistic updates and
errors. Replacement, invalidation and consumption release references.
The shared event listener never waits for a slot, and shutdown wakes the
edit worker without draining a hidden window. Receipts stay local to Rust.
Tauri keeps its original scheduling and wire payloads.

A focused test pauses GPUI consumption with two slots. The optional
`batch_refresh_at_view_capacity` repeats it with 512. In the latter run
the edit had 515 valid files and a missing final path. Exactly 512 bulk
projections and the selected final photo arrived before draining. A
foreground read of the next waiting path returned its newly saved rating.
All 515 paths arrived after resuming and the write error was reported.
This isolated run took 496 ms including file writes and recovery.
Shutdown with a retained notification also completed within the 3 s
test bound. The 4,096-mark synthetic burst still merged 256 on its first
turn in 706 µs.

The limit counts post-edit paths. It excludes unrelated foreground
requests, bytes in a single metadata value, and the input list of paths
required to execute the edit. Shared photo tiles have a separate byte
limit. Directory and root notifications retain their own coalescing.

## Reusing each unsharpened HIF crop

The [previous whole-frame experiment](2026-12-29-heif-delivery.md#rejected-sharing-without-sharpening)
moved cropping to the consumer and hurt zoom. Keep the producer's
independent crops. On macOS the unsharpened native Take session now keeps
each crop in its original vector. An exclusive reader uses the same
allocation for BGRA. A concurrent RGBA reader gets an independent result
and keeps the original channels. Shared protocol reads, sharpening,
Windows JPEG tiles and cache policy are unchanged.

For a complete 7,008 × 4,672 frame this removes two copies of
130,965,504 bytes if every tile is exclusively taken. That is cumulative
copy work. It cannot predict RSS. A pointer check also covers alpha,
an edge crop and concurrent access. Cancelling after taking one 512²
tile released 129,916,928 unread bytes.

### Release comparison

Use a fresh profile per process on the M1 with a local SSD. Run the
[offscreen replay](../PERF_E2E.md#网格与胶片栏快速检查) with the same
layer probe on both binaries. The binaries differ only in the HEIF
implementation. The OS cache was already warm. A is the previous
crop and B is the new one. In preliminary runs the third photo
occasionally cost another simulated frame. Two runs of A alone had
153.5 and 169.3 ms actual input delays and 62.90 and 40.83 ms viewport
callbacks. Keep the pilot separate. Repeat 30 pairs, alternating AB
and BA, and check both orders for a reproducible slowdown.

```sh
OXY_GPUI_ATLAS=1 OXY_GPUI_HIF_SHARPEN=0 OXY_PREVIEW_TRACE=1 \
  OXY_PREVIEW_LEASE_TRACE=1 /usr/bin/time -l target/release/oxyviewer-gpui \
  --perf-zoom --offscreen tests/fixtures/DSC00{449,511,526}.HIF
```

Use `node tests/perf/gpui-zoom-report.mjs` on the combined stdout and
stderr logs for each version separately. Each row below represents
30 samples. Units are ms. Focus and viewport times coincided on every
input. The first photo had no base at input, the other two always did.
Full, focus and viewport were never ready at input. All 180 traced
views were ordered. All 60 processes ended with zero outstanding reads,
leases and dropped events. There were no failures or timeouts.

| File and scheduled delay | Build | Response P50 / P95 | Focus and viewport P50 / P95 | First response / viewport | Worst response / viewport |
| --- | --- | ---: | ---: | ---: | ---: |
| 449, 0 | A | 42.46 / 50.61 | 284.19 / 317.20 | 50.61 / 317.20 | 75.42 / 343.97 |
| 449, 0 | B | 42.40 / 51.97 | 281.03 / 327.26 | 44.51 / 279.28 | 65.34 / 346.18 |
| 511, 50 | A | 21.97 / 22.86 | 161.19 / 179.97 | 22.01 / 179.97 | 23.04 / 181.07 |
| 511, 50 | B | 20.87 / 22.57 | 158.17 / 178.76 | 17.27 / 158.81 | 23.04 / 178.87 |
| 526, 150 | A | 23.07 / 27.16 | 47.85 / 72.85 | 22.87 / 73.69 | 28.03 / 73.69 |
| 526, 150 | B | 22.98 / 25.95 | 45.87 / 52.83 | 19.80 / 41.54 | 28.10 / 67.43 |

For 526, the median paired viewport change was −3.42 ms in AB and
−1.67 ms in BA. The preliminary regression did not recur across orders.
For 449 the P95 increased by 10.06 ms. The paired median shifted
−3.16 ms in AB and +2.26 ms in BA. The slowest sample of each build
spent 325.60 and 329.05 ms reaching native first publication. Keep this
tail open for real window checks. These results establish a memory
benefit only.

Peak RSS fell in all 30 pairs by 10.92–31.27 MiB. RSS P50 / P95
moved from 1,368.94 / 1,376.59 to 1,345.61 / 1,349.09 MiB.
Peak footprint moved from 1,056.66 / 1,064.31 to 1,033.35 / 1,036.80 MiB.
Process CPU P50 / P95 went from 1.08 / 1.17 to 1.05 / 1.10 seconds.
Both median wall times were 1.20 seconds. The separate pinned camera
check with full delivery and enforced budgets passed for all three,
with maximum first preview 403.20 ms and Full 447.00 ms. Windows
verification remains [open](2026-12-30-browse-platforms.md).

The Release Metal quality check matched the saved workspace baseline
and all 40 GPU readback cases. Mean channel differences between HIF
artifact and native paths were 0.896, 0.768 and 0.992 on the 0–255 scale.

## Unread HEIF payloads

The native HEIF store sits before the GPUI Full queue. A service with
tracing enabled updates counts at insertion, replacement and removal,
without walking the map. The existing notice reports them after both
the state and publication locks are released. It uses actual payload
lengths for JPEG and RGBA. Multiple regions in a session can share
a single immutable Display frame. Count it once until its last region
leaves. The cache writer and a reader can still own pixel data after
removal. Allocator overhead, codec working buffers and GPU textures are
outside these counts.

Repeat the three-file Release replay above, once per sharpening setting.
The original 24 MiB queue filled on each photo with sharpening off.

| Photo | Unsharpened peak entries | Peak payload in bytes | Sharpened peak entries | Shared frame in bytes |
| --- | ---: | ---: | ---: | ---: |
| 449 | 85 | 76,677,120 | 139 | 130,965,504 |
| 511 | 92 | 86,310,912 | 139 | 130,965,504 |
| 526 | 85 | 73,293,824 | 139 | 130,965,504 |

In these sharpened runs the shared frame accounts for the entire
payload peak. Each of the six stores emptied through single-consumer
reads. With `--perf-rapid` at 80 ms the first two selections cancelled
before any publication. The last peaked at 85 tiles and 73,293,824
bytes. No lease, read or trace loss remained. The separate cancellation
test on 449 took only the first tile. The observer's discarded bytes
matched the independent sum of 129,916,928 before the store emptied.

These measurements cannot be added to the separate queue peaks.
The producer currently holds the decode permit while cropping regions.
Waiting there for UI consumption could block the next selection. Any
future limit must also preserve cancellation before a reader starts,
cache ownership and the [earlier focus constraint](2026-12-29-heif-delivery.md#rejected-sharing-without-sharpening).

## Rejected RGB row trimming

The [nearest JPEG](2026-12-30-gpui-return.md#releasing-the-nearest-jpeg-input-before-conversion)
can retain up to 128 MiB of BGRA frames under critical pressure. The
temporary sum of RGB input and BGRA tiles can be higher. A prototype
converted tiles from the bottom up and shrank the input once at the
midpoint rounded up to a tile boundary. It checked adoption, pressure
and cancellation between tiles and kept the original publication order.

A first test decoded the stored Z50 raster without applying EXIF. It
reported a drop from 138.0 to 111.5 MiB. The app actually decodes
this file with a deferred 270° rotation, so it skipped the prototype.
A Release replay verified the unchanged 138.0 MiB in both arms.
Use the same artifact and orientation path as the app in future tests.

Repeat with an upright EOS 200D. In one temporary Release build,
inject critical pressure into the neighbor cache immediately before
preparation in both arms. Enable the shrink only for B. Use
`--perf-rapid --offscreen` with `OXY_GPUI_SLOW_TOUR=1`, the atlas,
preview and lease traces, a fresh profile and the same local SSD.
Switch from DSCF0075.JPG to canon_eos_200d.JPG after 500 ms.
The observed buffer capacity dropped from 168,000,000 to 132,864,000
bytes. Each row is one pair. Times are ms from the final zoom input
to its viewport callback. RSS is the process maximum in MiB.

| Order | RSS A | RSS B | Viewport A | Viewport B |
| --- | ---: | ---: | ---: | ---: |
| AB | 376.19 | 438.58 | 40.89 | 54.30 |
| BA | 409.67 | 438.14 | 56.01 | 40.67 |
| BA | 376.31 | 445.47 | 39.84 | 44.38 |
| AB | 376.14 | 435.12 | 39.69 | 39.55 |
| AB | 376.31 | 445.44 | 56.38 | 57.32 |

Every run hit the cache and ended with zero leases, pending reads
and dropped events. Peak RSS and peak footprint were higher in all
five pairs. The traces do not identify the allocator's internal
copies or the exact cause of the process peak. The shrink and the
temporary switches were removed. Reopen only with evidence of lower
process memory and comparable zoom on both orientations. The tests
inject the application signal without applying OS memory pressure.

The retained regression uses the original Full artifact from each
camera with `zoom_artifact_source`. Check normal pressure, critical
pressure before the first tile and critical pressure after one tile
with selection after the second. All six runs matched the respective
upright dimensions and tile digests and consumed the published frames.
Both inputs went to zero capacity before conversion. The combined
capacities were 144,678,912 bytes for the Z50 and 168,000,000 bytes for
the 200D. See the [focused command](../PERF_E2E.md#网格与胶片栏快速检查).

## HIF in a 60 Hz window

Use the same two Release binaries and photos as in the
[offscreen comparison](#release-comparison) on the local SSD. Start
a separate process and profile per run. Use `OXY_GPUI_BINARY` to
select A or B and a different `OXY_GPUI_REPORT_DIR` per run.

```sh
OXY_GPUI_ATLAS=1 OXY_PREVIEW_TRACE=1 OXY_PREVIEW_LEASE_TRACE=1 \
  node tests/perf/gpui-perf.mjs zoom 1 tests/fixtures/DSC00{449,511,526}.HIF
```

Two pilot pairs (AB, BA) gave 394.95 → 348.19 and 339.42 → 339.16 ms
for the first viewport. The two unchanged A runs alone differed by
55.53 ms. On the other inputs a delayed callback sometimes moved the
input itself one frame. Keep the pilots separate, record actual input
delay, compare both orders and inspect the first tile on slow runs.
The measurements still end at the callback following layer construction.

The separate main comparison alternated 15 AB and 15 BA pairs.
All 180 inputs had a target layer before the recorded callback.
All 60 windows closed with zero leases, pending reads and trace drops.
There were no missing samples, failures or timeouts. For 449 the base
was never ready at input. For 511 and 526 it was always ready. None
had Full, focus or viewport ready at input. Times below are in ms.
Input delay starts at selection. The other columns start at input.

| File | Build | Input P50 / P95 | Response P50 / P95 | Focus P50 / P95 | Viewport P50 / P95 | First response / viewport | Worst response / viewport |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 449 | A | 0.18 / 0.36 | 126.43 / 177.87 | 348.52 / 562.82 | 348.64 / 562.82 | 115.65 / 426.79 | 180.71 / 588.65 |
| 449 | B | 0.18 / 0.33 | 115.75 / 181.89 | 364.55 / 555.46 | 364.55 / 555.46 | 139.88 / 364.96 | 188.82 / 645.72 |
| 511 | A | 66.64 / 66.70 | 16.64 / 16.70 | 183.31 / 200.00 | 183.31 / 200.00 | 16.63 / 166.62 | 16.76 / 200.01 |
| 511 | B | 50.04 / 66.71 | 16.64 / 16.67 | 183.29 / 200.00 | 183.29 / 200.00 | 16.65 / 166.67 | 16.67 / 216.63 |
| 526 | A | 150.02 / 166.66 | 16.65 / 16.66 | 66.63 / 83.30 | 66.63 / 83.30 | 16.65 / 66.64 | 16.68 / 83.31 |
| 526 | B | 150.02 / 166.66 | 16.65 / 16.66 | 66.63 / 66.65 | 66.63 / 66.65 | 16.65 / 66.64 | 16.66 / 99.99 |

The first and maximum focus times matched the respective viewport
values. For 511, selection to viewport P50 / P95 was identical at
233.33 / 250.00 ms despite the different input medians. For 526 it
moved from 216.65 / 233.33 to 216.65 / 216.67 ms.

### First HIF and the cost before cropping

For 449, the viewport P95 increase from the offscreen runs did not
recur. The median went up by 15.91 ms and the maximum by 57.07 ms.
The paired medians were +0.98 ms for AB and +1.19 ms for BA. Splitting
the pairs chronologically into three groups of ten gave −15.41,
+0.98 and +1.19 ms. Nine pairs were slower by more than one frame
and eight were faster by more than one frame. Keep the first-image
variance open.

The [Apple ImageIO branch](../../crates/oxy-media/src/heif_service.rs)
finishes its decode timer before cropping. Its median was 310 → 315 ms
and P95 was 509 → 436 ms. In each build's worst viewport sample the
decoder alone took 547 and 601 ms respectively. The two cases occurred
in different pairs. From first native tile publication to the viewport
callback P50 / P95 was 27.78 / 33.54 → 22.98 / 34.23 ms. The paired
medians in that interval were −1.89 ms for AB and −0.17 ms for BA.
No pair added a frame in that interval. First tile publication to merge
P50 fell from 0.22 to 0.17 ms. Do not attribute the earlier wait to a
specific component inside ImageIO without a separate measurement.

Peak RSS fell by 5.56–42.17 MiB in all 30 pairs. P50 / P95 went from
1,395.55 / 1,421.83 to 1,380.80 / 1,387.94 MiB. Process CPU moved
from 1.12 / 1.19 to 1.08 / 1.12 s and wall time from 1.15 / 1.33 to
1.13 / 1.33 s. Retain the memory change. Zoom latency remains
unqualified for the first photo.

## Summary reads awaiting a worker

The [sequential cursor](../../apps/desktop-gpui/src/inspector/management.rs)
can move on after receiving Loading and a tag summary. If a metadata
reader is slow, the event inbox can be empty while the
[Core queue](../../crates/oxy-core/src/resources/metadata.rs) grows.
The inbox rule alone cannot throttle this case.

The submitting worker checks the queue after each batch. More than
32 pending paths pause the next sequential batch. Core registers a
weak one-shot subscription under the same lock as that check. Removing
a batch on a directory change, dequeuing to 32 or fewer, or stopping
collects the subscriptions. Notification runs after unlocking. A
replacement task and a directory reset cancel the old interest.
Visible, selected, filtering, retry and committed edit work can still
run. Other sources can add requests, so two batches are an upper
bound for one idle sequential producer in isolation. This is a count
of paths, separate from the completed inbox and byte limits.

With the serial reader held at a path gate, two batches returned
64 Loading entries. A change of directory scope removed 32 and woke
only the live subscription. Another batch filled the queue again.
Selected details returned with the reader still blocked. After release,
the queue drained to the threshold without consuming projection events.
The GPUI checks also replaced an already signalled subscription,
then invalidated the current subscription during a reset. See the
[focused checks](../PERF_E2E.md#网格与胶片栏快速检查).

One 60 Hz window per build on the same 100 different camera JPEGs
reached the end of both the thumbnail and summary passes. At around
three seconds the sequential cursor was at 69 and 66 respectively.
First grid took 160.11 → 165.47 ms and the warm callback took
5,510.35 → 4,348.96 ms. Both retained all 100 thumbnails. Hot scroll
P95 remained 16.69 ms with no repeat requests, errors, outstanding
leases, pending reads or trace drops. This pair checks ordinary
behavior. Only the blocked-reader test forces a slow path.

## Drawing into the final RGBA buffer

ImageIO determines the output size after applying orientation and
the requested size limit. The macOS [wrapper](../../crates/oxy-media/src/backends/apple_image_io/wrapper.c)
used to allocate a zeroed C raster, draw into it, then return it to
[Rust](../../crates/oxy-media/src/backends/apple_image_io.rs) for a
full copy. For 449 that meant holding two 130,965,504-byte buffers at
handoff. The native and Rust allocators each freed their own buffer.

The same synchronous call now borrows the final Rust vector. It requests
the checked length once after the cancellation checks. Rust reserves
fallibly, initializes the bytes to zero and rejects a second request.
All bands and any alpha correction finish before control returns.
Rust keeps ownership throughout and drops the vector on failure or
cancellation. Success still requires the length to match the reported
dimensions. No change to clipping, orientation, sRGB or sharpening.
This is shared by GPUI and WebView on macOS. Windows remains
[open](2026-12-30-browse-platforms.md). No ImageIO internal allocations
are inferred from the size of the handoff.

### Release and pixel checks

Use the [same three-file offscreen procedure](#release-comparison)
but hold the crop change and summary queue fixed on both sides. A has
the C raster and B the borrowed output. Four pilot pairs gave about
128–139 MiB lower peak RSS each time. In the unchanged A runs the first
viewport ranged from 263.34 to 284.82 ms and the last from 44.88 to
63.88 ms. Keep them separate from the 30 pairs below. Check each
scheduled input and both orders. Report first and slowest callbacks
separately. Keep the earliest photo under review in a real window.

All 180 target layers preceded their callbacks, with no timeouts,
missing views, trace loss, outstanding reads or leases. Each group had
30 independent profiles per build, alternating AB and BA. Only 511
and 526 had a base at input, consistently. No input had Full, focus
or viewport ready. Focus and viewport times coincided throughout.
Times are ms. Input starts at selection, response and viewport at input.
Decode is the native HEIF session interval.

| File | Build | Input P50 / P95 | Decode P50 / P95 | Response P50 / P95 | Focus and viewport P50 / P95 | First response / viewport | Worst response / viewport |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 449 | A | 0.16 / 0.18 | 244 / 260 | 38.91 / 42.41 | 264.52 / 285.86 | 38.50 / 286.76 | 42.47 / 286.76 |
| 449 | B | 0.17 / 0.23 | 237 / 248 | 38.47 / 41.57 | 262.88 / 267.37 | 37.41 / 246.04 | 41.69 / 268.03 |
| 511 | A | 51.78 / 69.66 | 187 / 205 | 19.35 / 20.18 | 160.12 / 165.38 | 19.62 / 160.84 | 20.22 / 180.16 |
| 511 | B | 51.68 / 68.65 | 177 / 192 | 19.45 / 20.09 | 144.10 / 162.25 | 19.60 / 142.30 | 20.41 / 278.54 |
| 526 | A | 153.38 / 170.46 | 186 / 235 | 19.98 / 20.91 | 61.33 / 76.65 | 19.93 / 64.14 | 23.89 / 249.94 |
| 526 | B | 152.13 / 168.75 | 181 / 195 | 19.91 / 23.41 | 44.33 / 63.91 | 19.91 / 44.52 | 24.29 / 64.02 |

Median paired viewport differences (AB, BA) were −3.10 / −2.52 ms
for 449, −15.11 / −5.88 ms for 511 and −18.15 / −1.73 ms for 526.
The worst B case on 511 included 325 ms in decode and 6.34 ms from
tile merge to focus. The worst A case on 526 spent 379 ms in decode.
The last photo's response P95 rose by 2.50 ms. Paired median response
changed by −0.07 and +0.07 ms depending on order. Keep those samples.

All paired RSS peaks were lower by 126.36–140.78 MiB. RSS P50 / P95
was 1,346.45 / 1,355.09 → 1,214.53 / 1,218.28 MiB and peak footprint
was 1,034.17 / 1,039.70 → 888.86 / 892.60 MiB. Process CPU was
1.00 / 1.02 → 0.97 / 1.00 s and wall time 1.15 / 1.21 → 1.12 / 1.18 s.
These process figures include other work. They cannot be assigned to
the raster alone or added to the earlier tile savings.

Two additional 60 Hz window pairs used the same photos. All twelve
views were ordered, with zero outstanding reads, leases or trace drops.
Keep this small check separate from the preceding 30 window pairs,
which predate the new allocation.

| Order | Peak RSS (MiB) | 449 viewport (ms) | 511 viewport (ms) | 526 viewport (ms) |
| --- | ---: | ---: | ---: | ---: |
| AB | 1,380.89 → 1,248.64 | 365.38 → 379.28 | 166.60 → 166.65 | 66.63 → 66.62 |
| BA | 1,378.78 → 1,249.83 | 363.82 → 355.75 | 199.98 → 166.63 | 66.63 → 66.62 |

The [native tests](../PERF_E2E.md#网格与胶片栏快速检查) cover allocation
failure, ownership, cancellation, orientation, straight alpha and
serial vs parallel ColorSync. The Release camera probe produced
byte-identical thumbnail, preview, Full sample and Metal crop PNGs
between builds for all three Sony HIFs plus Nikon DSC_0090.HIF and
Canon AJKL0637.HIF. These samples do not cover every Full pixel.
The three pinned Sony cameras passed with enforced budgets. First
preview took at most 365.96 ms, Full at most 347.72 ms. Workspace
baseline checks and 40 GPU readback cases passed. Repeat full window
latency qualification separately from this memory result.

## A local scan during SSD and SMB zooms

Use the [offscreen scan replay](../PERF_E2E.md#放大时并行索引和标签扫描)
on the Mac with the final buffer change. Read the same three HIF
files from SMB or verified local APFS copies, followed by a local
DSCF0075.JPG. Total source length was 37,937,972 bytes. The copies
and the replay's staging step warmed the source. OS and NAS caches
were uncontrolled. Only temporary copies on SSD were indexed and
scanned. Use independent profiles and stage the same files in control
and scan. Hard links to the private copies increase the path count.
They do not simulate independent files or a tag scan on the NAS.

For four selections and 200 repeats per background input, run in
the order below. Viewport lists all four ms from input, in order.
The last number in each row is also the last JPEG's response and
focus. Intervals refer to simulated frames.

| Source | Load | Viewport callbacks (ms) | P95 interval (ms) | Over 50 ms | Peak RSS (MiB) | Drain after zoom (ms) |
| --- | --- | --- | ---: | ---: | ---: | ---: |
| SSD | control | 408.92, 165.15, 44.53, 17.45 | 24.2 | 1 | 1,242.81 | — |
| SSD | scan | 401.66, 162.54, 43.27, 19.94 | 23.7 | 0 | 1,249.80 | 330.75 |
| SMB | scan | 388.24, 239.04, 148.64, 18.12 | 24.0 | 0 | 1,228.98 | 327.40 |
| SMB | control | 394.48, 230.41, 137.66, 19.24 | 23.2 | 0 | 1,223.53 | — |
| SMB | control | 427.20, 235.86, 136.26, 15.18 | 23.9 | 0 | 1,222.08 | — |
| SMB | scan | 418.64, 247.55, 149.76, 19.86 | 23.8 | 0 | 1,229.52 | 334.44 |
| SSD | scan | 387.24, 159.66, 42.29, 20.52 | 23.4 | 0 | 1,253.47 | 624.38 |
| SSD | control | 389.76, 163.55, 49.84, 17.31 | 23.8 | 0 | 1,243.00 | — |

In all four scans, the cursor at exit reported zero embedded reads.
The index had finished, but the first embedded stage notification
preceded the end of zoom by only 26–95 ms. Reducing the background
load to 600 paths in a separate pair per volume still gave only
109 ms. Their drain times were 192.55 and 183.00 ms respectively.
The [tag reader](../../crates/oxy-core/src/tags/scan.rs) resets its
count on entry, then publishes periodically at 200 ms intervals or
on completion. A zero before then cannot distinguish a wait from
unreported work.

Keep 800 background paths but pass the four photos twice in the
same order with 100 repeats per position. This includes a return to
each photo in the foreground. The following is a separate short check,
one pair per source. Control came first on SSD and last on SMB.

| Source | Load | Zoom sequence (ms) | Last viewport (ms) | P95 interval (ms) | Over 50 ms | Peak RSS (MiB) | Embedded count at exit | Tags complete (ms) |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| SSD | control | 3,151.5 | 21.73 | 24.2 | 0 | 1,667.27 | — | — |
| SSD | scan | 3,065.7 | 19.84 | 24.4 | 0 | 1,668.72 | 514 | 3,178.2 |
| SMB | scan | 3,487.6 | 19.80 | 23.4 | 0 | 1,648.17 | 576 | 3,572.5 |
| SMB | control | 3,841.4 | 18.43 | 23.6 | 1 | 1,660.89 | — | — |

The SSD and SMB foreground runs saw the local index complete at
1,410.5 and 1,579.0 ms. Both reported embedded reads while zooms
continued and finished all 800 paths within 112.55 and 84.85 ms
of the last view. Across the three checks all 80 views in 16 fresh
processes were ordered. No open job, unmatched end, lost trace,
read or lease remained at shutdown.

For the four-photo 800-path runs the second and third HIF viewport
callbacks on SMB were 8.63–13.50 ms later with a scan in both orders.
Ordinary preview jobs on that source queued at most 51 µs, with
peak observed overlap one. That measurement excludes the native
HEIF decoder. The lease trace counted the local 418,612-byte JPEG
and 128,325 bytes of streamed files. It cannot measure physical reads
by ImageIO. In the longer SMB control a native decode alone took
456 ms. There is no consistent evidence for lowering background
concurrency. Repeat with independently stored files, separate
foreground and scan volumes and an actual removable drive.

## Reading the HEIF handoff after native completion

The [GPUI timeline](../../tests/perf/gpui-zoom-report.mjs) adds
`heif.tileHandoff` when the [native session](../../tests/perf/preview-work.mjs)
has one matching generation, one release for a fully taken store, and
a complete queue summary with sent tiles from the same Full. Missing,
ambiguous or inconsistent evidence leaves the breakdown absent. The
original total remains independently available.

The first segment runs from native completion to the store release
notice. The notice can wait for the publication callback to return.
The second segment is the signed difference between that notice and
the queue summary. A negative value means the notice arrived later.
The summary follows the last tile and Complete and precedes sending
Finished. The third segment ends at the UI merge. It includes delivery
and scheduling. These clocks cannot identify GPU time, the exact
last take or physical presentation. In five window samples the Full
worker ended after the merge.

Reprocessing 132 original logs yielded 408 reconciled totals in integer
microseconds. All previously reported fields were unchanged. The
[60 Hz window](#hif-in-a-60-hz-window) and [offscreen](#release-and-pixel-checks)
groups each contain 180 observations. The other 48 were mixed workloads.
The two experiments use different A/B pairs. Keep them separate.
Each row below gives P50/P95 in µs for 30 independent visits.

| Mode | HIF | Build | Complete to notice | Summary minus notice | Summary to merge | Total |
| --- | --- | --- | ---: | ---: | ---: | ---: |
| Window | 449 | A | 145/735 | 15/32 | 7/35 | 183/824 |
| Window | 449 | B | 52/309 | 12/66 | 7/18 | 75/327 |
| Window | 511 | A | 76/150 | 14/26 | 3/12 | 98/174 |
| Window | 511 | B | 50/91 | 10/13 | 4/10 | 65/107 |
| Window | 526 | A | 74/196 | 14/27 | 3/34 | 93/219 |
| Window | 526 | B | 58/117 | 10/11 | 4/11 | 74/132 |
| Offscreen | 449 | A | 66115/72246 | 13/15 | 17206/18501 | 83884/90249 |
| Offscreen | 449 | B | 70631/76283 | 24/29 | 17085/18353 | 87012/94128 |
| Offscreen | 511 | A | 69183/83532 | 13/15 | 16702/18895 | 85720/100246 |
| Offscreen | 511 | B | 70131/83903 | 14/15 | 17141/18693 | 88323/101161 |
| Offscreen | 526 | A | 72580/84300 | 13/15 | 17379/18830 | 89645/101251 |
| Offscreen | 526 | B | 70080/78678 | 13/16 | 17359/18660 | 87075/96580 |

The final interval has a median of 3–7 µs in these windows and
16.7–17.4 ms in the offscreen replay. Keep the window measurements
for frame decisions. A slower offscreen tail alone cannot justify a
change to how many tiles the live viewer receives per frame.

## Index progress after a provisional page

The first page of a large directory can list names before file attributes
are known. The previous [completion worker](../../crates/oxy-core/src/browse/snapshots/deferred.rs)
could wait indefinitely for quiet while the only index plan needed the
same listing. With two isolated files, a forced name page and continuous
foreground activity, the initial regression test reached the two-second
timeout without completing the listing.

The [index worker](../../crates/oxy-core/src/library/index/stages.rs)
signals demand only when it reaches the deferred wait outside the
migration gate. A queued hint alone has no effect. Under continuous
activity the requested listing can reuse the existing 300 ms yield and
8 ms scan slice. An earlier scan already holding the shared scan lock
can finish in slices too. New unrelated scans wait outside the lock and
recheck on entry. The counters expire when the wait ends, including
cancellation and a change of root. No queue lock spans a filesystem read.

The [regression](../../crates/oxy-core/src/library/scheduling/worker/tests.rs)
now exercises the worker's deferred turn and waits at the actual resume
boundary. The listing completed after at least one yield and within two
seconds. A third file introduced after completion stayed out of that
scan. The index committed the original two entries during browsing.
Final cleanup still requires idle time. A second runnable root, cancelled
demand, a competing validation and an explicit foreground read passed
in the same focused run. The full 12-test group took 3.30 seconds.

The test forces the provisional state without creating thousands of
files. Production uses a directory size hint on non-Windows systems,
including APFS. Windows skips this entry point. Its enumeration and
continuous indexing need a separate machine check.

## Cancelling verification of a prepared photo

After [Warm](../../apps/desktop-gpui/src/loupe/warm.rs) transfers an
entry to the selected [Full](../../apps/desktop-gpui/src/loupe/full.rs),
the cached byte counter falls. The worker still holds the pixels and
encoded input while checking the full fingerprint. Previously a change
of selection during that check left the worker reading the entire file.

Both producer and consumer now check between 1 MiB chunks outside
the cache lock. The consumer also checks after the final chunk and
returns cancellation directly when the selection or output is gone.
A live selection still verifies every byte. A digest mismatch falls
back to normal decoding. Memory pressure alone cannot withdraw an
active selection.

The fixture test injected a selection change at the second checkpoint.
The reported bytes are live buffers released by this worker, irrespective
of whether the allocator returns pages to the OS.

| Photo | Previous bytes checked | New bytes checked | Prepared bytes discarded |
| --- | ---: | ---: | ---: |
| Nikon Z50 | 8,975,811 | 1,048,576 | 82,673,664 |
| Canon EOS 200D | 6,163,133 | 1,048,576 | 96,000,000 |

For a short Release check, use `OXY_GPUI_SLOW_TOUR=1` and
`OXY_PREVIEW_TRACE=1` with `--perf-rapid --offscreen` on
`DSCF0075.JPG` followed by `nikon_z50.JPG` from the camera fixtures.
A is the preceding ImageIO build and B includes cancellation, the new
mark batches and listing fix. All 12 visits hit the prepared Z50,
completed with zero reads and leases in flight and reported zero trace
loss. Each row preserves the run order. Values are ms.

| Order | Input to viewport A | Input to viewport B | Full bytes to pixels A | Full bytes to pixels B |
| --- | ---: | ---: | ---: | ---: |
| AB | 44.19 | 79.49 | 5.697 | 7.068 |
| BA | 63.46 | 45.68 | 6.842 | 5.611 |
| BA | 62.34 | 45.76 | 8.047 | 6.260 |
| AB | 63.69 | 44.78 | 6.743 | 5.583 |
| AB | 60.80 | 60.47 | 7.889 | 8.287 |
| BA | 63.09 | 62.27 | 7.549 | 7.027 |

On the first B visit the first tile spent 15.077 ms between send
and merge and another 19.989 ms before its layer. The latter interval
was 2.350–2.934 ms in the five later B visits. Both happen after
verification. Keep the outlier and the small sample separate from
formal zoom acceptance. The measured improvement here is less work
after cancellation.

## Byte budgets for queued marks and tags

The [ordinary GPUI inbox](../../apps/desktop-gpui/src/inspector/management.rs)
keeps one path, status, revision, rating, flag, color and any edit
receipt. The selected-photo stream retains the full projection.
Applying an ordinary update moves its color into the photo's marks
and resolves its index once. Failures, recovery and superseded
revisions retain the same behavior.

Use the first of two limits per UI turn in each of the two independent
maps. They are 256 entries or 128 KiB of key/value storage including
owned path and color capacities. This trial allowance averages 512
bytes per slot. Pull the selected path into the first batch and let
an oversized entry through alone. Replacements retain the original
key allocation. A shorter replacement can end a deferral before the
estimated number of turns, so the last batch wakes the summary cursor
even if all marks are duplicates.

At the [Core refresh window](../../crates/oxy-core/src/metadata/refresh.rs)
keep 512 paths and give GPUI two batches of estimated projection
storage, 256 KiB. Reserve the fixed projection and path before
acquiring the path gate. When publishing, raise that read's estimate
to the largest observed projection including all its string buffers.
The last reference releases both reservations. Large results already
being read can exceed the estimate. Only new background refreshes
after batch edits wait. This preserves the selected reader, writes,
partial failures, event delivery and shutdown. The limits exclude
other event sources, tree and allocator overhead, tag notifications
in Core and full copies in transit.

| Isolated check | Result |
| --- | --- |
| 64 paths, each with a 4 KiB source revision and 4 KiB color | Retained pairs and owned buffers fell from 534,784 to 267,136 bytes |
| Selected color larger than 128 KiB plus 64 long paths | First turn retained the selected mark alone and delivered 43 tag updates including the selection. Both maps drained |
| Replace the oversized value before draining | New revision won, charge fell below 1 KiB and the deferred cursor resumed |
| 4,096 ordinary marks and tag updates | First turn applied 256 including the selection in 613 µs in the debug check |
| Pause consumption at one byte, two paths or full capacity | One oversized, two or 512 ordinary results plus the selection arrived. All 4, 5 or 515 valid paths drained and the missing final path still reported failure |

For everyday changes run `mark_batch_`, `batch_refresh_allows_one`,
`largest_projection_holds_back` and `later_tag_edits_`. Include the
ignored `batch_refresh_at_view_capacity` when changing credits or
their return. The compact fixture measures owned data, excluding RSS.

A short 60 Hz window check used the preceding ImageIO Release and
the combined build with the new queue, cancellation and listing
changes. On 100 distinct local JPEGs the first grid callbacks were
242.24 and 178.25 ms. Warm scroll P50 was 16.67 ms for both, P95
16.68 and 16.69 ms and maximum 16.70 ms for both. Both retained all
100 images, with zero duplicate requests, errors, open reads, leases
or trace loss. All 40 scale comparisons in the separate Metal quality
check reported zero mismatches. This single pair checks continuity.
It cannot establish a speedup or a 120 Hz budget.

### Filtering the summary reply

The summary task used to send its entire immediate result back alongside
the tag rows. Initial Loading results reached the UI even though they
could neither update marks nor record a failure. The worker now uses
the [same conversion](../../apps/desktop-gpui/src/inspector/management.rs)
as the ordinary inbox. It omits Loading, keeps the revision and failure
flag for errors, and moves the color of a Ready mark without a second
string allocation. Selected-photo updates still carry the complete
projection. Nothing changes when requesting the read or applying tag rows.

In `summary_rows_drop_loading` a 32-entry Loading batch leaves an empty
mark vector with zero capacity. The mixed batch retains the Ready color
allocation, records one error, and ignores a stale error. These checks
cover the transfer to the UI. Core requests and tag replies still exist.
The focused GPUI group ran 13 tests in 0.37 s with the optional 515-path
run excluded.

Two short 100-JPEG window pairs compare the preceding batch limits (A)
with the filtered summary (B). Times are ms. Background changes specific
to Windows were present in the workspace during the second macOS build.

| Order | First grid A | First grid B | Warm A | Warm B | Hot scroll P95 A / B |
| --- | ---: | ---: | ---: | ---: | ---: |
| BA | 137.83 | 289.39 | 4337.95 | 5872.92 | 16.69 / 16.69 |
| AB | 172.64 | 147.58 | 4522.82 | 4347.65 | 16.69 / 16.69 |

The first B run was slower to warm. This did not repeat in reverse
order. Keep both runs and make no claim about warm-up speed. All four
retained 100 thumbnails with zero repeat requests, errors, outstanding
reads and leases. No measured scroll interval exceeded two frames.

## Independent HIF inputs during a local scan

Repeat the [mixed workload](#a-local-scan-during-ssd-and-smb-zooms)
with eight distinct HIFs, 97,513,472 input bytes. Use the original
three followed by five others from the same sequence. Compare each
file with its APFS copy by SHA-256 and check all eight digests differ.
Use the same order in a fresh process and profile for each row. Set
`OXY_GPUI_ZOOM_SCAN_REPEATS=1` so every background input is a separate
file under the private local profile. Staging happens before timing
on both arms. No hard links and no index or tag writes on SMB. The
source files were read ahead of each pass. Physical block sharing,
OS caching, and NAS caching remain uncontrolled.

All runs used one macOS Release build with the filtered summaries.
The [offscreen procedure](../PERF_E2E.md#放大时并行索引和标签扫描)
uses the same input delays for each position. The rows below are in
execution order. Times are ms except the ordinary queue maximum
in µs. Focus matches viewport at reporting precision. Intervals
are simulated frames. Drain begins at the last view and ends at
the final background event.

| Run | First response | First native decode | Viewports in input order | Interval P95 | Over 50 ms | Peak RSS MiB | Queue max µs | Tags done | Drain |
| --- | ---: | ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 0-ssd-control | 145.84 | 429 | 446.94, 162.16, 41.54, 19.54, 223.20, 178.98, 50.84, 16.61 | 27.983 | 3 | 1868.67 | 192 | — | — |
| 1-ssd-scan | 111.98 | 465 | 481.88, 152.67, 49.96, 19.72, 215.73, 160.79, 50.81, 19.45 | 29.368 | 2 | 1923.02 | 173 | 942.306 | 294.669 |
| 2-smb-scan | 122.48 | 437 | 475.84, 255.73, 122.36, 21.12, 270.18, 222.92, 100.05, 20.50 | 24.773 | 2 | 1908.67 | 204 | 641.7 | 289.345 |
| 3-smb-control | 123.61 | 437 | 457.52, 243.96, 145.36, 21.28, 285.40, 223.66, 92.34, 16.67 | 26.861 | 2 | 1908.77 | 69 | — | — |
| 4-smb-control | 527.96 | 795 | 843.62, 490.31, 278.06, 30.93, 356.90, 398.67, 572.66, 11.57 | 43.766 | 7 | 1248.27 | 772 | — | — |
| 5-smb-scan | 194.90 | 525 | 562.89, 388.28, 294.35, 7.34, 437.53, 333.75, 312.79, 11.40 | 31.395 | 3 | 1335.41 | 62 | 640.557 | 279.69 |
| 6-ssd-scan | 204.15 | 828 | 888.69, 498.64, 154.42, 19.80, 364.07, 289.21, 167.01, 13.43 | 31.694 | 4 | 1207.77 | 2597 | 2728.56 | 295.108 |
| 7-ssd-control | 192.44 | 566 | 591.54, 417.65, 263.47, 8.36, 481.56, 252.36, 271.41, 19.80 | 34.882 | 4 | 983.61 | 752 | — | — |

All 64 views reached their target, each process sent 1,120 tiles,
and all eight views per process have a reconciled HEIF handoff.
No trace loss, open jobs, unmatched ends, reads or leases remained.
The trace counted 189,805 streamed bytes and 245,349 cache write
bytes per process. It cannot attribute physical reads inside ImageIO.
User plus kernel CPU seconds in order were 3.09, 3.12, 3.18, 3.16,
5.29, 5.14, 5.13 and 5.25.

All four scans reported eight tag reads by the end of browsing.
Directory discovery completed at 306.900, 324.623, 315.674 and
347.917 ms respectively. Each final index event followed the last
view by 279.690–295.108 ms. The [final reconciliation](../../crates/oxy-core/src/library/index/stages.rs)
can defer until foreground activity stops. These events alone cannot
time the last row commit or distinguish that wait from other work.

### First local HIF remains open

Both SSD pairs had a slower first viewport with the scan, by 34.94
and 297.15 ms. ImageIO attempt to first tile rose from 430.055 to
465.502 ms and from 566.585 to 828.800 ms. The first HEIF job
waited 0.024, 0.015, 1.428 and 0.010 ms in its queue in SSD
execution order. There was no measured native gate wait. The SMB
first viewport changed by +18.32 ms in the first pair and −280.73 ms
in the reverse pair.

Keep runs 4–7 separate. Memory use, CPU and elapsed times all shifted
between passes. After the second pass macOS reported pressure level
2 and 2,331 MiB of swap in use. Disk free space fell below 300 MiB.
Those snapshots cannot assign pressure to any particular view.
Stop further large replays under these conditions. Retain the slow
samples and repeat the same-build noise check with stable available
memory and disk space before testing a change to background admission.
Record system conditions at each run boundary. Keep the first HIF
separate and check time inside the native decoder before changing
queue concurrency. This comparison covers an SSD background root
with two foreground sources. A removable device and an independent
background volume still require their own measurements.

### Repeating the local start after pressure subsided

The next targeted check retained the macOS Release binary, input
order, per-process profiles and private one-copy staging. First use
the first two photos (25,468,928 bytes), then all eight. Within each
set run two control repeats before one control/scan pair and one
scan/control pair. Read host conditions before and after each process,
outside the measured loop. The one-minute load average is background
context and includes the replays themselves.

| Photos | macOS pressure level | Swap used MiB | Free disk MiB | One-minute load |
| --- | ---: | ---: | ---: | ---: |
| 2 | 1 | 2,331 | 1,706–1,715 | 3.76–3.91 |
| 8 | 1 | 2,331 | 1,589–1,782 | 3.67–7.48 |

These boundary samples cannot rule out a transient during a process.
All 60 views had reconciled HEIF timing. There was no missing target,
trace loss, unmatched job, open read or lease. Both scan pairs in
each set completed all tag reads before the last view. Times use
the same definitions as the preceding table.

| Run | First response | First native decode | Viewports in input order | Interval P95 | Over 50 ms | Peak RSS MiB | Queue max µs | Tags done | Drain |
| --- | ---: | ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 0-two-control | 179.84 | 389 | 422.29, 192.80 | 27.948 | 1 | 1124.81 | 465 | — | — |
| 1-two-control | 138.20 | 368 | 394.50, 199.17 | 27.537 | 0 | 1119.06 | 67 | — | — |
| 2-two-control | 150.12 | 393 | 417.22, 191.47 | 28.801 | 1 | 1119.67 | 43 | — | — |
| 3-two-scan | 156.74 | 398 | 429.47, 195.91 | 28.723 | 1 | 1119.47 | 82 | 334.034 | 276.91 |
| 4-two-scan | 141.79 | 379 | 404.94, 202.28 | 27.291 | 0 | 1119.31 | 232 | 325.45 | 284.378 |
| 5-two-control | 136.13 | 385 | 399.86, 198.05 | 28.452 | 0 | 1119.13 | 50 | — | — |
| 0-eight-control | 125.56 | 503 | 520.16, 212.84, 93.91, 20.23, 272.39, 228.72, 158.58, 20.86 | 29.096 | 2 | 1812.22 | 77 | — | — |
| 1-eight-control | 154.11 | 545 | 567.94, 213.96, 169.45, 7.12, 265.89, 206.50, 90.87, 20.36 | 30.235 | 6 | 1984.27 | 907 | — | — |
| 2-eight-control | 127.12 | 482 | 520.08, 221.77, 116.91, 20.20, 269.49, 221.38, 110.97, 19.88 | 29.845 | 2 | 1559.00 | 1672 | — | — |
| 3-eight-scan | 152.47 | 521 | 545.49, 209.19, 110.25, 11.15, 512.88, 363.63, 264.90, 24.11 | 31.013 | 4 | 1232.03 | 586 | 961.094 | 270.582 |
| 4-eight-scan | 219.74 | 880 | 980.02, 471.84, 281.99, 20.22, 235.61, 178.78, 92.42, 17.51 | 42.099 | 8 | 1664.25 | 1400 | 1369.29 | 291.06 |
| 5-eight-control | 123.51 | 507 | 524.67, 195.22, 88.94, 22.85, 242.54, 178.75, 96.82, 19.66 | 29.847 | 2 | 1938.67 | 74 | — | — |

For two photos the first two controls differed by 27.79 ms on the
first viewport. The paired changes with a scan were +12.25 and +5.08
ms. With eight photos the two controls differed by 47.78 ms. The
paired changes were +25.41 and +455.35 ms. Two repeats give a scale
for the variation and cannot set a percentile or a release threshold.

In the slowest case, 4-eight-scan, ImageIO attempt to first tile
rose from 507.762 to 881.331 ms. First tile to merge rose from 4.129
to 40.854 ms, and merge to viewport from 7.706 to 40.496 ms. The
HEIF queue accounted for 1.606 ms. Conversely, in 3-eight-scan the
large delays came later. The fifth selection began 1,905.436 ms
after the first selection. The replay started before selection one
and the tag scan finished 961.094 ms after replay start. The active
tag read therefore cannot explain the full later slowdown.

Keep the eight-photo case as the reproducer. The two-photo shortcut
does not establish equivalent behavior. The next discriminating
check is separate indexing and tag reading with matched host load,
keeping staging and inputs fixed. Until then retain existing admission
and the original Full start time.

## Separating indexing from tag reads

Use [the same eight SSD files](#independent-hif-inputs-during-a-local-scan)
and [one private copy per input](../PERF_E2E.md#放大时并行索引和标签扫描).
The [offscreen probe](../../apps/desktop-gpui/src/diagnostics/offscreen/scan.rs)
now accepts `OXY_GPUI_ZOOM_SCAN=index`. This mode registers the staged
root, waits for the full index count and rejects unexpected manual tag
progress. The same operation in `scan` also starts a manual tag scan.
The control only stages files. Index versus control measures registration
plus indexing. Scan versus index measures the incremental effect of tag
reads during indexing. Neither requires a production scheduling change.
A standalone tag scan on a previously registered root is a different
workload.

The [report](../../tests/perf/gpui-zoom-report.mjs) keeps modes separate,
validates their required stages and omits tag fields for index-only runs.
The original 20 reports covering 124 selections were identical after
reprocessing. To check the probe alone use `zoom_scan_` in the GPUI
quality tests and the Node pattern `offscreen scans|index-only zoom`.

A single Release binary ran the three modes in both orders on local
storage. Host pressure level was 1 and used swap was 2,331 MiB at
all 12 process boundaries. Free disk was 1,299–1,309 MiB and one-minute
load was 8.98–9.51. Times are ms except the ordinary queue maximum (µs).
Frames are simulated. All 48 targets were covered, with no trace loss,
unmatched jobs, outstanding reads or leases.

| Run | First response | First native decode | Viewports in input order | Interval P95 | Over 50 ms | Peak RSS MiB | Queue max µs | Tags done | Drain |
| --- | ---: | ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 0-ssd-control | 118.86 | 485 | 510.55, 162.55, 70.87, 19.73, 242.51, 180.71, 46.81, 19.44 | 28.316 | 2 | 1926.91 | 127 | — | — |
| 1-ssd-index | 119.90 | 471 | 491.39, 157.37, 60.51, 19.86, 206.57, 190.51, 71.09, 19.19 | 29.845 | 2 | 1947.09 | 284 | — | 295.718 |
| 2-ssd-scan | 147.37 | 488 | 514.19, 156.80, 85.85, 20.14, 214.21, 161.46, 46.37, 19.24 | 30.847 | 2 | 1930.61 | 210 | 1005.634 | 291.525 |
| 3-ssd-scan | 114.05 | 477 | 493.80, 322.73, 84.05, 19.64, 219.37, 157.50, 50.53, 19.39 | 31.064 | 3 | 1939.23 | 82 | 648.439 | 292.051 |
| 4-ssd-index | 114.10 | 454 | 484.23, 176.35, 68.07, 19.55, 216.66, 157.32, 42.04, 22.15 | 28.93 | 2 | 1929.28 | 73 | — | 291.804 |
| 5-ssd-control | 120.07 | 482 | 501.45, 170.62, 65.21, 19.87, 219.00, 169.31, 68.68, 17.44 | 29.273 | 2 | 1930.22 | 47 | — | — |

On the first viewport, index versus control was −19.16 and −17.22 ms.
Scan versus index was +22.80 and +9.57 ms. Scan versus control was
+3.64 and −7.65 ms. Index completions in execution order arrived at
3,638.006, 3,648.125, 3,738.945 and 3,566.117 ms. Both scans finished
all eight tag reads during the zooms. CPU totals were 3.08, 3.09, 3.13,
3.16, 3.00 and 3.00 s. Each run recorded 189,805 streamed bytes and
245,349 cache write bytes through the observed paths.

Keep the second viewport in run 3. It took 322.73 ms. The first tile
merged 37.065 ms before its layer and the focus callback followed
119.242 ms after that layer. Its ImageIO attempt took 205.054 ms to
the first tile, close to the next index-only run's 210.666 ms. That
sample calls for a window timing comparison if reproduced. It cannot
justify changing decoder concurrency.

This short sequence did not reproduce the earlier first-photo penalty
against the control in both orders. Keep normal admission. Use the
three-arm check after a change to index or tag scheduling. Preserve
the earlier outliers for formal testing and keep the separate-volume,
removable, person analysis and playback workloads open.

## Filters that only use the path

GPUI could send every photo in the loaded prefix to the metadata reader
at filter priority when a folder of JPEGs was filtered to videos. Neither
the extension nor the video check needs a rating or a tag. The
[summary reader](../../apps/desktop-gpui/src/inspector/management.rs) now
uses the same [membership test](../../apps/desktop-gpui/src/workspace.rs)
as a batch of arriving marks. A local filter on rating, flag, color, tags or
tag presence still requests the loaded prefix immediately, including
when combined with a path filter. Visible work and retries retain their
priority. Other photos follow ordinary warming and its existing limits.

The isolated test held the reader wake with 96 JPEG names, no selection
and no matching tiles. The first video-only request used to advance the
cursor by **32**. It now advances by zero for both video-only and an
absent extension. The current wake restores one batch of 32 even with
an empty grid. An older wake has no effect. Five focused tests took
0.06 s after compilation. This measures submissions. It does not bound
outstanding work for filters that require metadata.

### Filters applied by the catalog

The [indexed catalog](../../apps/desktop-gpui/src/browsing/catalog.rs)
already applies tag and rating criteria in Core. Incoming marks cannot
change membership of these pages. GPUI no longer promotes their entire
prefix a second time. With 96 matches for a tag and filename, no visible
tiles and a blocked reader, the old cursor advanced by 32. It now stays
at zero and advances by 32 on wake. Indices 70–72 in view still bypass
the wait, as does a selection in the next batch. The same filter in a
local directory with no known matching tags still requests 32 entries
immediately. Six focused tests took 0.10 s. These counts describe
requests at admission, before metadata and file caches.

### Reusing a vocabulary between batches

The first version below used the database-wide version. See the
[scan comparison](2026-12-30-gpui-foreground.md#reading-summaries-during-a-tag-scan)
for the replacement and the remaining cost after an assignment edit.

Each group of 32 GPUI summaries formerly called `list_tags`, counting
every assignment in the database, resolving paths and building the
ID-to-position index again. [Core](../../crates/oxy-core/src/tags.rs)
now shares the ordered vocabulary and index while a consumer holds
them. A weak reference expires when the last view and reply let go.
Each request still loads its own assignments and embedded versions in
one transaction. Only the fixed read-only WAL connection is eligible.
It checks [SQLite data_version](https://www.sqlite.org/pragma.html#pragma_data_version)
in that snapshot. Commits from the app writer or another process invalidate
reuse. An in-memory store writes on the same connection and always reads
fresh. The browse revision alone misses changes to assignment times
and sort order. There is no change to the schema, writes or IPC.

The picker takes the returned reference even when fresh statistics equal
the previous ones. GPUI skips comparing the list and rebuilding the parent
map for an identical reference in the same folder. It still checks saved
filter IDs against the index. A new session or direct replacement rebuilds
parents. Epoch and tag revision checks precede this work.

Run `summary_vocabulary_cost` explicitly following the [short checks](../PERF_E2E.md#网格与胶片栏快速检查).
The isolated test created 1,000 tags with 100 assigned paths each. Each
of the 32 consecutive batches read 32 different paths. The test then
changed the assignment times for one tag and checked its new last use.
Times are from one default Cargo test run per version on the same Mac,
in milliseconds. These are worker times, including the SQLite queries.

| Version | First | Next 32 median | Next 32 P95 | Slowest of 32 | Sum of 32 | First after write |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Recount every time | 61.615 | 60.160 | 61.525 | 62.390 | 1930.722 | 60.203 |
| Share an unchanged list | 60.916 | 0.167 | 0.197 | 0.278 | 5.512 | 60.675 |

These figures apply to a stable database. Even a projection write can
require a recount. A busy scanner and a cold folder remain separate cases.
The regression tests also cover another writer, changes outside the
requested paths, the empty picker batch and release of the final reference.

After a directory scan resets the cursor, an explicit retry ahead of
the cursor now counts as a request for that position. The 96-row test
retries index 70 in the first batch and sees each index exactly once.
With 96 retries and indices 64–95 visible, the first 64 requests cover
0–31 and 64–95. Only 32–63 remain. A subsequent failure at 70 and edit
at 71 still reach the next batch. These counts measure admission.

One pair of Release GPUI window checks used the same 100 distinct local
JPEGs, a new empty profile per run and preview tracing on a 60 Hz M1.
First grid callbacks were 192.12 and 199.90 ms. Folder warming took
5608.91 and 4516.74 ms. Both runs had a warm scroll P95 of 16.69 ms,
a maximum of 16.70 ms, no repeated requests, no errors and zero
remaining UI and read leases. This verifies ordinary browsing with
no populated vocabulary. One pair cannot establish a speedup.

## Closing a grid of small originals

The [NTFS shutdown case](2026-12-30-windows-browse.md#目录播放和人物分析)
prompted a smaller reproducer. GPUI can close with a PNG registered
after the worker's last cancellation check but before the UI can read
its reply. The queue cancels the request and releases its waiters. A
rejected producer used to leave the original's initial five-second
publication grace in the final count. This does not establish a
permanent leak.

[Direct JPEG, PNG and WebP replies](../../crates/oxy-media/src/pipeline/artifact.rs)
carry Original and NotApplicable. A waiter joining the same running
work checks the cache again and registers its own original. Only a
persistence-skipped handoff may reuse the producer's ID directly. A
pixel reader joining the producer holds its own read lease. Extend
the existing [Full rejection check](../../crates/oxy-core/src/resources/preview/worker.rs)
to the direct thumbnail and preview, including cancellation during
the SQLite write and a stale source. The registry ends only the
fresh producer's grace. Reuse or renewal wins under the registry lock.
Keep active reads, accepted replies and unrelated entries intact.

With a live original, rejected reply and renewed reply for the same
64 × 64 PNG, the old thumbnail check found all three UI leases. The
expected result is the first and third only. The test also reads the
second address through a lease held across cancellation. It repeats
at Preview level without a sleep.

### Three seconds with four thumbnails pending

Mac mini M1, 16 GiB, 60 Hz, local APFS, fresh temporary profiles.
Release with quality checks enabled. Binary prefixes 403761c6 and
14cd50ad. Run `--perf-grid-exit DIR`. All listed runs had four requests
in flight, zero thumbnail errors and zero final reads. The existing
[exit check](../../tests/perf/scroll-report.mjs) still rejects a single
remaining UI lease.

| Folder and order | Thumbnails delivered | Final UI leases | Join time (ms) |
| --- | --- | --- | --- |
| 12,288 PNGs, old × 3 | 6526, 6136, 6427 | 1, 1, 1 | 3.57, 3.13, 2.20 |
| Same, new × 3 | 5108, 6064, 4956 | 0, 0, 0 | 1.95, 3.26, 0.41 |
| Same, new / old / old / new | 6632, 5915, 6463, 6324 | 0, 0, 1, 0 | 0.89, 2.99, 0.66, 0.62 |
| 100 different JPEGs, new / old / old / new | 71, 73, 72, 73 | 0, 0, 0, 0 | 0.99, 2.45, 4.12, 12.46 |

The synthetic files are independent copies of one 312-byte RGB PNG.
At 4,096 paths the old build finished all thumbnails before the timer.
That preliminary trace overflowed the 16,384-row limit. The larger
case used the final registry counters without event tracing. JPEGs
ran with both preview and lease traces, with no dropped rows or
unfinished producers. JPEG first callbacks took 164.13, 147.64,
164.85 and 153.79 ms. The smaller PNG count in the first three new
runs did not repeat in the interleaved check. Keep the 12.46 ms join
as the slowest JPEG case. No claim about throughput, the first frame
on NTFS or the cause of every previous nonzero exit. The subsequent
[100,000-file NTFS runs](2026-12-30-windows-browse.md#退出时的两处交付检查)
separate pre-publication rejection from shutdown after a memory-map
update but before either delivery channel accepts the descriptor.

## Photo delivery behind a standalone video

A standalone player covers the workspace. The [photo receiver](../../apps/desktop-gpui/src/app.rs)
still applies the zoom hint and base, drops replaced pixels and records
timing. It skips the shared redraw request for those successes while
covered. Escape draws the latest photo. Gallery playback can still
show workspace content. Keep its notifications and keep the error
and Full completion paths active for cleanup.

In an isolated GPUI test, start the 4097 × 16 JPEG preview, then open
the standalone player before either reply reaches the UI. Notifications
while hidden fell from **one to zero**. The interim image expired.
Escape restored the 4096 × 16 base and zoom state with one wakeup,
and the next visible update could still request a frame. UI and read
leases returned to zero. Seven related checks took 1.63 s after
compilation. No playback rate or presentation timing was measured.

## Cancelling a cached JPEG before ImageIO draws

This macOS optimization remains [half complete](2026-12-30-browse-platforms.md).
It covers GPUI's selected and neighboring photos when the stored facts
prove JPEG re-encoding, applied orientation and conversion to sRGB. Keep
the compressed CFData copy. After opening the source, after creating the
image and before drawing, check that the consumer still needs pixels.
Check cancellation again when the call returns. An unsupported image
can use the portable decoder. Cancellation skips that fallback.
An executing CGContextDrawImage still has to return.

The [wrapper](../../crates/oxy-media/src/backends/apple_image_io/wrapper.c)
now checks the image size before asking for final pixels. It shares the
[one-shot Rust allocator](../../crates/oxy-media/src/backends/apple_image_io.rs)
with the ordinary RGBA path. Its first version manually zeroed the
reserved bytes. The final one requests a checked, zeroed allocation from
Rust and transfers the same layout and capacity to the vector. Reject
empty, overflowing and repeated allocations. Width and height limits,
geometry and the 64-megapixel native JPEG limit stay in place.

The isolated 2043.ARW test developed a 19,898,689-byte JPEG. Withdrawing
it before allocation at 1.087 ms left capacity zero. A current request
returned **168,709,632 bytes** at 7952 × 5304. In one debug run the two
checks bracketing allocation were 1.144 and 14.005 ms with manual zeroing,
then 1.050 and 1.058 ms with allocator zeroing. The latter can defer page
faults to the draw. Neither subtraction measures total page cost.
Synthetic JPEGs cover withdrawal before opening the image, before and
after allocation, and after drawing. The test also checks that a single
cancellation does not start a second decoder.

### Two RAW photos in ordinary decode order

Release with quality checks. Run `--perf-zoom --offscreen` on 2043.ARW,
then 2044.ARW, with atlas, preview and lease tracing on. Use a fresh
profile per row. Decode spans are FullDecodeStarted to FullPixelsReady.
Each pair of numbers follows photo order, in ms. Focus and viewport
callbacks coincided. The timing is synthetic. All 28 selections finished
with no dropped records, outstanding reads or UI leases.

| Run | Build | Decode (ms) | Viewport (ms) | Peak RSS (MiB) |
| --- | --- | --- | --- | ---: |
| A | old | 456 / 654 | 2946 / 1926 | 797 |
| B | manual | 715 / 534 | 2417 / 1761 | 813 |
| C | manual | 793 / 595 | 2183 / 1709 | 812 |
| D | old | 412 / 418 | 1844 / 1449 | 839 |
| E | manual | 252 / 233 | 1366 / 998 | 1270 |
| F | old | 248 / 228 | 1420 / 813 | 1109 |
| G | old | 236 / 230 | 1210 / 793 | 1270 |
| H | manual | 259 / 235 | 1243 / 833 | 1110 |
| I | zeroed | 285 / 286 | 1460 / 1129 | 1254 |
| J | old | 240 / 526 | 1219 / 1133 | 1271 |
| K | old | 248 / 263 | 1623 / 983 | 1112 |
| L | zeroed | 256 / 246 | 1357 / 835 | 1272 |
| M | old | 247 / 233 | 1321 / 801 | 1268 |
| N | zeroed | 240 / 236 | 1211 / 798 | 1271 |

A–D were followed by a system warning and six concurrent compilers.
E–N each began and ended at normal system pressure with no compiler
observed. These builds bypassed the system pressure subscription in
offscreen mode. Keep the two sets separate. E–H gave two slower second
viewports with manual zeroing. Retired that version. I–N show both
directions for the first photo, including a 240 ms slower viewport in I.
No repeatable second-photo slowdown in the last three pairs. Retain the
cancellation saving only. No general speed, RSS or release claim. Binary
prefixes are 403761c6, 14cd50ad and 57ed9031 respectively.

Using the last binary, 40 Metal comparisons were identical. The three
HIFs 449, 511 and 526 passed camera checks. Their largest first preview
and Full times were 382.82 and 277.39 ms. For 2043.ARW these were
24.27 and 1246.23 ms. The independent Full RGB error remains **4.95 > 3**
as in the [previous run](2026-12-30-gpui-return.md#camera-guard).
Do not relax the threshold or treat these individual timings as format
P95s.

## Playback between two zooms

The [optional video step](../../apps/desktop-gpui/src/loupe/video/replay.rs)
uses a standalone GPUI player during the existing
[isolated scan replay](../PERF_E2E.md#放大时并行索引和标签扫描).
Wait for the first viewport and Full, play a silent six-second
320 × 180 Y4M at 24 fps, seek to 2500 ms, return through Escape and
zoom the next photo. The session echoes an accepted seek immediately.
Only a later playing status beyond 2500 ms counts. This is a player
observation. Screen presentation and audio remain unmeasured.

The first copy of the executable could not locate its private libmpv.
Launch beside the prepared `video` directory. The next attempt timed out
at 10 s with just three packets. The [macOS presenter](../../crates/oxy-media/src/video/apple.m)
hands off its three IOSurfaces on the main queue, which a simulated
GPUI frame alone does not dispatch. In video runs the offscreen driver
now gives the system run loop a nonblocking turn outside GPUI updates
and again after shutdown. This uses the existing pinned Core Foundation
binding only in the macOS quality build. Native windows are unchanged.

### Separating playback from background work

Release GPUI on an M1, local SSD, 60 Hz simulated frames. Use the Canon
EOS 800D and Sony A7R IIIA JPEGs in that order. Stage 400 names per
private copy before opening. Each session has 800 paths and **two**
different files. Keep atlas, preview and lease tracing on. The table
records milliseconds. Scan progress is the most recent event before
leaving the second photo. Drain time covers the remaining background work.

| Run | First viewport | Open to dimensions | Seek to progress | Second response | Second viewport | Gaps over 50 ms | Tag progress | Drain |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| A scan with compilation | 723.11 | 219.91 | 28.40 | 18.38 | 685.77 | 3 | 485 | 780.71 |
| B control | 445.26 | 87.83 | 136.10 | 21.96 | 360.97 | 0 | – | 0 |
| B index | 439.46 | 87.41 | 127.92 | 22.55 | 371.66 | 0 | – | 0 |
| B scan | 536.16 | 118.66 | 20.70 | 20.19 | 543.52 | 1 | 338 | 1196.34 |
| C scan | 446.40 | 98.69 | 80.80 | 22.11 | 437.25 | 0 | 351 | 842.85 |
| C index | 469.25 | 72.51 | 160.62 | 21.63 | 403.86 | 2 | – | 0 |
| C control | 467.32 | 91.01 | 139.48 | 20.78 | 385.71 | 1 | – | 0 |
| C scan without video | 735.90 | – | – | 25.89 | 761.99 | 1 | 411 | 1027.46 |

In B the index ended at 509 ms during playback. With tags it ended
at 544 ms, before playback started at 598 ms. Embedded reading was
observed at 791 ms, before Escape at 970 ms. In C the scan overlapped
both playback and the following zoom. The system pressure level was
1 before B and 2 before C. A compiler was active in A and at the end of
C. All sessions drained, every observed seek reached 2542 ms, and all
four scans completed 800 paths. Repeating scan then index at level 1
gave second viewports of 486.70 and 340.27 ms. The extra wait occurred
with a cached projection. The raw numbers motivate checking the work
after that hit. These different loads cannot establish a release regression.

### Foreground protection after a direct original hit

An experiment held Core's existing continuation guard for the selected
direct original inside the active base worker. Pending requests had
no guard. Returning from the callback added no quiet period. The aim
was to shorten the second zoom's wait for detail while the scan could
still advance. Both builds used the preceding playback replay, 800
staged paths and the same two JPEGs. The second projection was a hit
in every run. Materializing the bytes took 0.91–1.71 ms across the six
pairs below. Other concurrent development included Windows and RAW
backend edits. These are local diagnostics with pinned executables.

The left entry of each pair uses ordinary admission, the right entry
uses the extended protection. Times are milliseconds. Progress uses
the last reported embedded count before the second zoom ended.

| Pair and order | Second response | Second viewport | Progress | Scan complete |
| --- | ---: | ---: | ---: | ---: |
| 1 ordinary first | 18.95 / 18.30 | 476.29 / 358.07 | 313 / 108 | 2531.68 / 2612.85 |
| 2 protected first | 18.01 / 19.85 | 416.02 / 434.27 | 264 / 153 | 2247.11 / 2629.15 |
| 3 protected first | 20.14 / 20.18 | 427.24 / 357.90 | 252 / 175 | 2579.18 / 2684.21 |
| 4 ordinary first | 20.03 / 19.97 | 376.43 / 362.72 | 288 / 183 | 2208.52 / 2526.51 |
| 5 protected first | 19.71 / 19.47 | 359.08 / 358.36 | 294 / 169 | 2189.04 / 2437.01 |
| 6 ordinary first | 19.75 / 17.96 | 393.49 / 341.81 | 287 / 173 | 2224.84 / 2631.87 |

The first original run had a slow first viewport of 693.65 ms. Keeping
it, the second viewport median fell from 404.75 to 358.22 ms. The
full scan median rose from 2235.97 to 2621.00 ms, and remaining work
after leaving rose from 760.09 to 1167.90 ms. Process CPU medians
were 4.75 and 4.70 s and peak footprint medians 960 and 958 MiB.
With the staged files and no scan, second viewports were 340.20 and
343.48 ms. Two additional scan pairs during Clippy had second
viewports of 497.40 / 539.79 and 763.95 / 419.31 ms. In the latter
protected run embedded reads began at 2007 ms, after leaving at
1528 ms. The concurrent control pair was 447.18 / 361.12 ms.
Keep that overlap separate. All runs finished with no trace drops,
open producers or UI and read leases.

**Removed the experiment.** All six pairs delayed scan completion
and reported less progress at exit. The full callback covers much
more than the direct read. Revisit only if a trace can isolate
contention during the actual conversion or a tag read on the same
volume. Compare zoom, progress and drain together before adopting
a narrower change.

## Memory pressure during a replay

The ordinary macOS window created a dispatch source in its bootstrap.
[Offscreen replay](../../apps/desktop-gpui/src/diagnostics/offscreen.rs)
starts its own services and bypassed that subscription. It now holds
the same [system monitor](../../apps/desktop-gpui/src/app/memory_pressure.rs)
through the replay. This is a macOS change. Windows still needs a
separate offscreen check against its host subscription.

When `OXY_PREVIEW_TRACE=1`, the bounded producer trace records the
subscription, each signal at the host handler and each level the grid
actually applied. No timer, memory scan or registry lookup is added to
the handler. The latest level can replace a pending one before the GUI
turn. Neither the order of two callbacks on different threads nor an
equal count proves an individual pairing. Keep raw timestamps. A
subscription record alone says nothing about the current pressure.

Both [preview work](../../tests/perf/preview-work.mjs) and
[zoom reports](../../tests/perf/gpui-zoom-report.mjs) expose the
process-local `memoryPressure` list, including `traceUs`, `stage`
and a level when observed. Old reports and incomplete traces omit it.
An injected test on eight real JPEGs observed five host signals and
four grid updates. Warning admitted indices 0 and 1. Critical pressure
and a folder change kept the separate selection 6 eligible. The grid
applied only the warning from a rapid Normal / Warning pair. The final
recovery allowed all eight, with 6,113,280 retained pixel bytes.

Release with quality checks, build 668494a8, Z50 JPEG and 2043.ARW.
The offscreen and window subscription records arrived at 1,494 and
388 µs on their respective process clocks. Neither trial reported a
level change. Both finished both photos with zero UI and read leases,
and zero dropped events. Viewport callbacks took 189 / 1204 ms in
offscreen replay and 459 / 1333 ms in the window. Keep these clocks
separate. A system reading made before or after a process cannot
establish that the app received a notification. Actual recovery and
repeat decoding during a sustained system warning remain open.
