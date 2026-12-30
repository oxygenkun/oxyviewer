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
