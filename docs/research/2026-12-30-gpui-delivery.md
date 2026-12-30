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
