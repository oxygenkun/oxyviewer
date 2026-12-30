# GPUI focus coverage during zoom

## From merged pixels to a layer

The [existing viewport trace](2026-12-30-gpui-delivery.md#a-draw-for-each-zoom-input)
observed the first visible tile and the first layer covering the entire
target. The middle of the viewport can be complete before the rest.
One saved Z50 JPEG even had its focus callback 242 µs before construction
of the complete viewport layer. In four saved D850 revisits at 500 ms
the pixels were already present. Input to viewport construction took
0.233–0.380 ms, followed by 16.281–16.435 ms until the focus callback.

The [replay](../../apps/desktop-gpui/src/loupe/probe.rs) now observes
the first layer covering the center of each Actual, Pan, PanBack or
Rezoom target. For Actual, also mark the arrival of the last required
Full tile when it arrives after the input. The merge uses the same
centered, pixel-snapped rectangle as the input check. Only a new tile
overlapping the center triggers the coverage check. A mismatched crop
can still hide those pixels. Page jobs keep their own revisions.

On an M1 Mac with a 60 Hz display, use a fresh profile, local camera
files and a Release window with preview and lease traces. Run D850
TIFF, Sony 449 HIF with sharpening off, Z50 JPEG and Z6 TIFF in that
order. Set input delays to 0, 50, 150 and 500 ms respectively. Retain
the first two runs of the probe with the old delivery path. Both missed
the D850 merge because the viewport was empty when the first input
arrived. Capture the scale at input and resolve the viewport at tile
arrival. Never substitute a send time for a missing merge.

| Run | Camera | Focus merge to layer (ms) | Focus layer to callback (ms) |
| --- | --- | ---: | ---: |
| First | D850 | Missing | 16.479 |
| First | 449 | 14.471 | 16.482 |
| First | Z50 | 6.621 | 16.462 |
| First | Z6 | Ready at input | 16.454 |
| Corrected | D850 | 3.894 | 16.417 |
| Corrected | 449 | 16.223 | 16.429 |
| Corrected | Z50 | 10.695 | 16.467 |
| Corrected | Z6 | Ready at input | 16.469 |

A second corrected window measured 4.330 ms from merge to layer for the
D850. The corrected runs also used the next delivery change. Use the
table to locate waits within a run. It cannot establish a speedup.

On a GFX 100RF JPEG, the initial page, 1,024 px pan, return pan and
rezoom each produced a focus layer and a target layer. Fit retained no
tiles and produced only a target layer. All five targets preceded their
callbacks. Neither the page nor Fit reported a new Full tile merge.
No trace entries, read leases or UI leases were lost or left open.

Recomputing the archived window JSON with the [report](../PERF_E2E.md#网格与胶片栏快速检查)
kept all prior values on 366 reports with 3,729 inputs. The same
incomplete mock report still failed. A callback measures progress
through the application. Display scanout remains unmeasured.
