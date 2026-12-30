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
