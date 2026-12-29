# GPUI zoom on a prepared JPEG

Measured on 2026-12-30 on an M1 Mac with local APFS storage. A large
neighbor could already have every BGRA tile in memory while the center
still waited behind several screenfuls of edges. The target here is
the interval from a centered 100% zoom to visible detail.

## Choosing an order

Keep the existing 1024 px grid, row-major storage, per-frame byte charges
and six pending large updates. If the last tile touching the central
256 × 256 region would miss the first two batches including Begin,
deliver the focus group, remaining viewport and remainder in that order.
Keep row order inside each group. Otherwise retain ordinary row order.
Only use the view known at Full submission. Read each prepared slot by
coordinate and move its buffer once, checking alignment and edge size.
A later pan leaves this job alone. Paged images keep the region path.

Bind both ready and finishing hints to the selected Fit identity. If its
compressed JPEG is still alive, Full can share it through a weak reference.
Full still validates its own lease, source, projection, processing and
geometry. Taking a prepared entry still requires the matching digest.
A replacement at the same path is rejected even when the bytes expire.

Three trials informed the decision.

* Sharing bytes alone saved a 24,226,941-byte registry read on every
  Nikon run. The viewport was slower in five of six pairs, with medians
  of 126 and 137 ms. Reordering every prepared hit then cut the Nikon
  viewport median from 124.81 to 63.53 ms in three new pairs, but Full
  merge rose from 188.78 to 235.29 ms. On the R6 the same policy raised
  merge from 70.44 to 120.81 ms and footprint from 280 to 320 MiB.
  Keep early focus hits in row order.
* With the reordered tiles, checking the identity but reading the JPEG
  again gave 61.65 and 60.44 ms for Nikon and R6 viewport medians.
  Sharing gave 60.73 and 59.84 ms in the corresponding three pairs.
  Retain sharing for the reduction in copying.
* Waking the producer after consuming six updates, while keeping the
  2 ms fallback, shifted median merge from 219.80 to 222.56 ms on Nikon
  and from 117.94 to 111.62 ms on R6. Removed the extra wake.

## Paired playback

Compare control A (`9523288b`) to B with the selected order and sharing.
Use Release with `quality-check`, a fresh profile per process, a 1040 × 640
offscreen surface and warm OS caches. Run `--perf-rapid --offscreen` with
`OXY_GPUI_SLOW_TOUR=1`, `OXY_GPUI_ATLAS=1`, `OXY_GPUI_HIF_SHARPEN=0`,
`OXY_PREVIEW_TRACE=1` and `OXY_PREVIEW_LEASE_TRACE=1`. Capture the two
streams separately. Use `/usr/bin/time -l` for process peaks.

Pass `sony_fx3.JPG` twice for two 500 ms steps on the same first
selection, then the target. For R6 use `DSCF0075.JPG` once before
the target. Zoom immediately on the last selection. Pair order was
AB, BA, AB for DSC_0293 and R6, BA, AB, BA for GFX and Z50. Repeat
R6 with reversed order after the initial slowdown.

All 30 zooms had a base and a predecode hit. No Full was ready at input.
All 15 B runs shared the live input. Only the DSC_0293 and GFX hits in B
used grouped delivery. Every run ended with zero UI leases, read leases
and dropped trace events. The screen was locked. These are GPUI callbacks
relative to `ZoomInput`, with `FullMerged` measured separately from
viewport coverage. Small samples cannot establish a window latency budget.

| Photo | Median response A / B, ms | Focus | Viewport | Full merge | Median peak footprint, MiB | Fewer registry bytes per run |
| --- | --- | --- | --- | --- | --- | --- |
| `DSC_0293.JPG` | 24.69 / 25.05 | 101.67 / 58.43 | 122.11 / 58.44 | 185.49 / 205.24 | 710.7 / 710.8 | 24,226,941 |
| `fujifilm_gfx_50s_ii.JPG` | 24.84 / 25.68 | 146.66 / 62.10 | 146.67 / 62.11 | 229.54 / 229.41 | 777.2 / 777.1 | 27,664,613 |
| `canon_eos_r6.JPG` | 24.71 / 24.49 | 64.55 / 73.32 | 64.56 / 73.32 | 71.67 / 85.03 | 280.3 / 276.0 | 5,436,387 |
| R6 reversed | 23.95 / 25.22 | 72.75 / 62.92 | 72.76 / 62.93 | 83.41 / 68.79 | 281.2 / 275.3 | 5,436,387 |
| Rotated `nikon_z50.JPG` | 25.55 / 25.53 | 66.44 / 65.25 | 66.44 / 65.26 | 79.53 / 72.51 | 455.5 / 455.5 | 8,975,811 |

The two late-focus photos gained 64 and 85 ms of visible detail.
DSC_0293 took about 20 ms longer to finish merging the whole photo.
The R6 change switched signs with order. Across six pairs its viewport
medians were 65.45 and 64.39 ms. Keep the early-hit timing inconclusive.
Registry bytes count completed file reads into the application. Physical
SSD reads were outside this probe.

Each cell below lists response, focus, viewport and merge in ms.

| Photo and pair | A | B |
| --- | --- | --- |
| DSC_0293 1 | 24.19, 101.67, 119.23, 192.45 | 25.39, 58.43, 58.44, 203.07 |
| DSC_0293 2 | 25.17, 102.60, 125.26, 185.49 | 20.28, 42.01, 42.02, 213.49 |
| DSC_0293 3 | 24.69, 99.66, 122.11, 180.84 | 25.05, 60.25, 60.25, 205.24 |
| GFX 1 | 25.80, 154.41, 154.41, 239.76 | 25.68, 62.10, 62.11, 229.41 |
| GFX 2 | 24.74, 129.01, 129.01, 195.70 | 25.74, 62.24, 62.25, 236.46 |
| GFX 3 | 24.84, 146.66, 146.67, 229.54 | 24.77, 60.97, 60.98, 222.64 |
| R6 1 | 24.71, 63.85, 63.85, 70.81 | 26.11, 73.32, 73.32, 85.03 |
| R6 2 | 25.23, 65.32, 65.33, 72.65 | 24.49, 81.31, 81.31, 93.21 |
| R6 3 | 24.49, 64.55, 64.56, 71.67 | 24.02, 61.99, 62.00, 68.08 |
| R6 4 | 23.89, 77.36, 77.37, 88.28 | 26.53, 65.85, 65.85, 77.42 |
| R6 5 | 26.97, 52.73, 52.74, 55.97 | 25.22, 62.92, 62.93, 68.79 |
| R6 6 | 23.95, 72.75, 72.76, 83.41 | 20.41, 50.52, 50.52, 51.29 |
| Z50 1 | 25.28, 59.64, 59.64, 66.22 | 25.53, 76.40, 76.40, 88.02 |
| Z50 2 | 25.61, 66.44, 66.44, 79.53 | 25.08, 64.42, 64.42, 71.81 |
| Z50 3 | 25.55, 84.41, 84.42, 96.80 | 25.65, 65.25, 65.26, 72.51 |

## Verification

For all four targets, match every BGRA byte by position and size against a
cold Full. Also check a partial edge, reversed retrieval, invalid dimensions,
duplicate take, source replacement, pressure and bounded sends in the
[short checks](../PERF_E2E.md#网格与胶片栏快速检查). All four passed
the independent camera reference and service budgets. Metal quality
checks including video passed. All 40 coverage cases had zero mismatches.

In a separate smoke run with five mixed photos and 750 temporary scan
paths, 439 embedded tag reads had been reported at the last zoom at
3.392 s. All 750 completed at 4.055 s. For the larger background workload,
see the [separate scan comparison](2026-12-29-browse-admission.md#scanning-through-the-last-zoom).

## Recomputing Full merge times

Use the [zoom report](../PERF_E2E.md#选择后立即放大) with the saved
captures. At each planned delay, separate Full pixel hits, confirmed
joins, receiver-only evidence and unknowns. Inspect both selection to
Full merge and input to Full merge. Already-ready images contribute to
readiness and can have a selection interval. They have no new merge to
time after zoom. Paged delivery has its own coverage events.

Replaying all ten three-run groups above reproduced the merge medians.
The report reads viewport timings directly from the probe. The table
uses the stage trace for all four intervals, so the last decimal can
differ. Compare each saved window JSON independently against the parser
at `3d00ffa2`, including legacy pan and pan-step captures with the
corresponding option. Both rejected two incomplete mock reports.
All existing JSON fields agreed on 176 accepted files including archival
copies, representing 3,193 zooms. There were seven explicit hits, 27
confirmed joins and 3,159 unknowns. Selection to merge had 544 valid
pairs and input to merge had 498. These counts check compatibility.
Recomputing after file reads took 158 ms on this Mac.
