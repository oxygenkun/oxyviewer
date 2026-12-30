# GPUI selection counts, mark delivery and tile release

Local macOS arm64, SSD, scale 1, 16,666,667 ns refresh interval. Start
from 6911f0bd with the same pre-existing workspace edits. Use separate
temporary profiles and leave the OS file cache in place. Times are in
ms. Real windows record preview and lease traces. Response, focus and
viewport times end at GPUI callbacks. GPU presentation and physical
memory pressure were outside this check.

## Filtered selections

An edit can change the session revision while the visible list stays
short. On the next summary or count, visit the visible indices and
check selection membership if that list is shorter. Otherwise keep
searching the sorted visible list for each selected index. The
inspector still aggregates only the intersection. This change does
not reorder targets of batch commands.

The [Release check](../PERF_E2E.md#网格与胶片栏快速检查) selects 100,000
synthetic paths and keeps every thousandth path visible. Change one
rating before each of 32 comparisons. Alternate the previous count
loop and the new status count including the cache update. Verify all
counts are 100 and all 32 queries missed the cache. This isolates the
count from filtering, tag aggregation and paint.

| Count path | First | Median | Maximum |
|---|---:|---:|---:|
| 100,000 binary searches | 0.484833 | 0.466375 | 0.493083 |
| 100 selection lookups | 0.012917 | 0.001084 | 0.012917 |

All 32 queries took less time. The one-frame filter budget still
requires a full frame measurement.

## Last mark delivered

The GPUI backlog test now replaces revisions on 4,096 paths, including
already delivered rows and rows still waiting. Follow each replacement
with an older conflicting rating. Check every row against its own
revision and rating, including unchanged ratings. Verify the selected
row, filtered length, outstanding tag reads and empty event inbox.

In one temporary Release build, replay the [36 waves of marks and tag
changes](2026-12-30-gpui-focus.md#marks-and-tiles-in-the-same-window).
Record each path index and monotonic time immediately after applying
revision 1,000,035 with rating 4, even when the visible value does not
change. Store timestamps in memory until close. No files were edited.
This measures synthetic inbox delivery alongside real zoom requests.
It bypasses metadata writes and receipt limits.

All 768 indices from 4 through 771 appeared exactly once. The first
final revision arrived at 1426.721, the producer ended at 1432.092
and the last revision arrived at 1437.914, 5.822 later. The last
batch containing tags took 159 projections and 158 tag invalidations
and returned at 1437.941. This marks delivery to the UI, before any
subsequent tag reread. All paths still matched before the lease check
at 3735.401 and at close at 9149.871. UI lease samples went from
one to two to zero, with zero read leases. The 5414.45 grace check
includes filmstrip warming. Its duration cannot establish the release
time of any single lease.

| File | Requested delay | Preview | Response | Focus and viewport |
|---|---:|---:|---:|---:|
| D850 TIFF | 0 | 167.35 | 138.40 | 366.77 |
| DSC00449.HIF, sharpening off | 50 | 233.33 | 16.67 | 433.34 |
| Z50 JPEG | 150 | 249.97 | 16.66 | 183.32 |
| Z6 TIFF | 500 | 66.66 | 16.66 | 16.66 |

All four preview callbacks met the 800 ms cold limit. The first
input preceded layout without a base. Z6 was ready at input. The
other three needed detail. Keep the first photo and HIF separate.
An ordinary Release smoke window on 800D JPEG and DSC00449.HIF
returned previews in 504.20 and 396.22 ms. Both metadata records
arrived, each file opened once and shutdown returned zero leases.

## Pending Full tiles

The asynchronous GPUI task keeps its own receiver. Dropping only
the Loupe receiver allowed a late send and retained queued pixels
until that task ran. Close before draining on reset and window
close. No draw or upload is needed for discarded images. Keep
the 24 MiB limit and the six-message merge limit for live updates.

In a temporary Release copy, fill a channel with independent BGRA
buffers, drop the sender and keep a second receiver. Alternate dropping
the first receiver alone and closing and draining the channel. Check
each image via a weak reference before dropping the second receiver.
All 32 pairs per layout retained 24 MiB on the old path and zero
queued pixels on the new path at that boundary. The old path released
the images when the second receiver was dropped.

| Layout | Old first drop, median | New close and drain, first | New median | New maximum |
|---|---:|---:|---:|---:|
| 24 × 512² | 0.000042 | 0.065458 | 0.002563 | 0.065458 |
| 6 × 1024² | 0.000042 | 0.001667 | 0.000667 | 0.002500 |

This moves release work into reset. The longest close and drain was
below 5% of one 60 Hz period (0.833 ms). The measurement excludes
allocation, worker cancellation, the second receiver's destruction
and texture retirement. It does not measure when the allocator
returns memory to the OS.

## Rapid selection

Use ordinary Release with the original build A and the two changes B.
Run `rapid 1` with Z50 JPEG, D850 TIFF, Instax Mini Evo JPEG, Z6 TIFF,
800D JPEG and RX0 II JPEG. Leave after a nominal 80 ms per visit,
then immediately zoom the last photo with a thumbnail. All four
inputs preceded layout. All ended with zero UI leases, reads and
trace drops.

| Run | Layer, pt | First leave | Response | Focus and viewport | Peak RSS, bytes |
|---|---|---:|---:|---:|---:|
| A1 | 574 × 480 | 132.74 | 16.48 | 366.52 | 475873280 |
| B1 | 574 × 480 | 84.54 | 16.51 | 333.19 | 527728640 |
| B2 | 574 × 480 | 104.21 | 16.50 | 316.51 | 528154624 |
| A2 | 574 × 481 | 103.18 | 16.51 | 316.51 | 492355584 |

Only A1 and B1 passed the display check. Both shared the Full input.
Foreground decode alone differed by 31.684 ms. A1 skipped all five
visits before completion. The other runs completed the third image.
Only A2 recorded tile sends on Z6 before the last photo. The reverse
pair differed in window height by one point. Both B peaks were higher.
The replay confirms cancellation and shutdown but cannot establish
lower RSS or faster zoom. Keep the ownership result separate from
whole-process memory and repeat under matched pressure at qualification.
