# GPUI memory and TIFF zoom

On December 30, start with `d02ba79e` on a 16 GiB M1 Mac. The console
was locked. All timings below use isolated GPUI Release sessions on local
APFS, with no forced filesystem cache eviction. Offscreen timing measures
the response of the application and viewport coverage. The display and
the user's input device are outside this measurement.

## RGB memory during predecode

For a distant JPEG the worker estimated seven bytes per pixel plus the
compressed input. Other formats could pass with room for just the BGRA
output even when their Full artifact decoded to RGB. The original test
failed on the second TIFF tile when the available budget shrank by one
byte. The new check uses the two actual buffer capacities as soon as the
layout is known and repeats before each tile.

| Nikon Z6 Full | Bytes |
| --- | ---: |
| Compressed input | 26,960,927 |
| RGB allocation | 73,011,456 |
| All BGRA tiles | 97,348,608 |
| Required during conversion | 197,320,991 |
| Space left in the test | 98,117,632 |

In `distant_camera_tiff_skips_tiles_when_only_output_fits`, reading the
real artifact and decoding the RGB source succeeded. The worker declined
the first tile. This avoids allocating the 97,348,608 bytes of output
under that condition. A smaller candidate can still run. Synthetic
cases cover padding, a balance that fits exactly, loss of space between
tiles, rotation, cancellation, and the nearest position. A foreground
claim transfers before this check. The nearest position keeps its
retained-output allowance. Neither path enlarges the 256 MiB cache.

## Compressed input and live pixels

Reparse the [six F sessions](2026-12-30-gpui-cancel.md#centering-a-tiff-upgrade)
in 21.7 ms after loading the files. The six sessions had 130, 126, 129,
124, 125 and 126 complete offscreen frames. In each session the D850
on selection 2 held 71,150,465 bytes of compressed input while the frame
held 48,601,248 logical bytes. The largest sum during decode was
119,751,713 bytes. Each session had three verified handoffs. The D850
had the largest at 252,914,561 bytes for input plus RGBA. At the last
tile send the separate source and destination measurement was 363,528,192
bytes. These events have different lifetimes. GPU memory and RSS are
independent counters.

Require the selected Full request, one read or validation, input ready,
pixel ready and selection end in order. Check decode start when present.
Exclude native sessions, pages and ambiguous requests. Count input in
a frame only strictly between the ready events. A transfer of prepared
tiles does not create another decoded source.

The probe now tries the shared cache lock once per measured frame. A
unit test holds that lock across the call and checks that the next
sample succeeds after release. Synthetic traces cover mixed and entirely
busy sessions. They retain tile and device observations without inferring
the two missing cache sizes. No busy frame occurred in the first six
new control sessions.

## Distant thumbnails during zoom

A D850 thumbnail can reserve 184,788,480 bytes for conversion while a
Z6 Full needs 91,043,072 bytes. The sum exceeds the existing 256 MiB
limit by 7,396,096 bytes. A second slot cannot guarantee admission.
The opposite direction has the same combined cost. The traces show
job starts, without establishing that each pair held a permit at once.

Run `--perf-zoom --offscreen` with preview and lease traces and atlas
sampling enabled. Disable HIF sharpening. A has the existing JPEG hold.
B extends it to TIFF, which includes HSP. The first image was D850 (d),
Z6 (z) or Panasonic `_PAN0301.HSP` (s). Follow with Canon 200D, 250D,
2000D, 3000D and 4000D native JPEGs, then the other Nikon TIFF (D850
for Panasonic), DSCF0187, DSCF1025 and DSC_0019. Use distinct files and
repeat the 0, 50, 150 and 500 ms input delays. Alternate AB, BA, AB.
For D850 also run BA, AB, BA to check both first-layer orders.

All 12 A sessions started four distant reads before the first visible
detail tile. None of the 12 B sessions did. Every session still started
four by exit. This shifts work out of a sensitive interval. It saves no
reads. All 240 zooms reached coverage. Each process drained with zero
leases, reads, outstanding jobs and dropped events.

| First image | Median response A / B, ms | Median viewport A / B, ms | Slowest subsequent viewport A / B, ms |
| --- | ---: | ---: | ---: |
| D850 | 60.20 / 62.58 | 1086.22 / 1073.24 | 1306.23 / 655.92 |
| Z6 | 40.04 / 34.42 | 436.97 / 431.54 | 818.46 / 805.18 |
| HSP | 37.03 / 38.10 | 1825.87 / 1780.58 | 799.68 / 800.53 |

The D850 first response followed either the thumbnail (34–42 ms) or
Fit (79–95 ms). Each order occurred three times per arm. The first
distant read always came after that response on D850. A0 spent over
one second between base ready and the Full read. The timings do not
isolate the cause. Retain the hold for the reduction in competing starts.
A larger window comparison is still needed for latency.

### First-image samples

All times are in ms. Read gap is base ready to Full read. Merge is from
zoom input. Early counts new distant thumbnail starts before visible
detail. Ready counts Full at input across ten photos. The last two time
columns give the slowest response and coverage among the other nine.
Footprint is the process peak in MiB.

| Run | First layer | Response | Focus | Viewport | Read gap | Merge | Early | Ready | Later response | Later viewport | Footprint |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| d-a-0 | thumb | 40.48 | 1836.72 | 1836.72 | 1032.28 | 2011.18 | 4 | 1 | 32.13 | 1306.23 | 1313 |
| d-a-1 | fit | 79.92 | 1059.06 | 1059.06 | 363.35 | 1222.41 | 4 | 1 | 31.65 | 630.1 | 1312 |
| d-a-2 | fit | 87.44 | 1031.91 | 1031.91 | 320.56 | 1191.46 | 4 | 1 | 31.96 | 660.54 | 1314 |
| d-a-3 | thumb | 39.11 | 1108.07 | 1108.07 | 330.36 | 1284.85 | 4 | 1 | 32.7 | 628.23 | 1315 |
| d-a-4 | thumb | 34.36 | 1101.77 | 1101.77 | 311.44 | 1265.7 | 4 | 1 | 32.14 | 638.18 | 1328 |
| d-a-5 | fit | 92.37 | 1070.68 | 1070.68 | 361.41 | 1220.68 | 4 | 1 | 31.69 | 620.96 | 1327 |
| d-b-0 | thumb | 41.17 | 1074.24 | 1074.24 | 293.97 | 1242.39 | 0 | 1 | 32.13 | 622.09 | 1314 |
| d-b-1 | thumb | 38.42 | 1072.23 | 1072.23 | 296.49 | 1229.6 | 0 | 1 | 31.81 | 638.41 | 1317 |
| d-b-2 | thumb | 40.41 | 1063.3 | 1063.3 | 297.03 | 1239.49 | 0 | 1 | 31.47 | 614.7 | 1315 |
| d-b-3 | fit | 94.23 | 1097.87 | 1097.87 | 385.72 | 1266.13 | 0 | 1 | 31.13 | 655.92 | 1328 |
| d-b-4 | fit | 88.34 | 1076.77 | 1076.77 | 329.04 | 1240.66 | 0 | 1 | 25.02 | 628.63 | 1329 |
| d-b-5 | fit | 83.99 | 1067.49 | 1067.49 | 360.92 | 1235.56 | 0 | 1 | 31.75 | 614.21 | 1328 |
| z-a-0 | thumb | 40.04 | 435.86 | 435.86 | 208.98 | 496.87 | 4 | 1 | 32.22 | 818.46 | 1335 |
| z-a-1 | thumb | 32.32 | 445.85 | 445.85 | 204.92 | 500.19 | 4 | 1 | 31.96 | 796.48 | 1336 |
| z-a-2 | fit | 71.86 | 436.97 | 436.97 | 248.87 | 485.68 | 4 | 1 | 32.37 | 808.03 | 1334 |
| z-b-0 | thumb | 32.94 | 446.46 | 446.46 | 197.66 | 504.77 | 0 | 1 | 31.42 | 792.17 | 1331 |
| z-b-1 | fit | 69.43 | 431.54 | 431.54 | 242.8 | 483.97 | 0 | 1 | 28.31 | 805.18 | 1332 |
| z-b-2 | thumb | 34.42 | 431.02 | 431.02 | 208.35 | 490.1 | 0 | 1 | 31.89 | 796.69 | 1354 |
| s-a-0 | thumb | 36.96 | 1827.63 | 1827.63 | 1527.2 | 1842.06 | 4 | 1 | 34.48 | 777.66 | 1393 |
| s-a-1 | thumb | 37.29 | 1825.87 | 1825.87 | 1523.33 | 1820.37 | 4 | 1 | 24.93 | 782.57 | 1384 |
| s-a-2 | thumb | 37.03 | 1812.5 | 1812.5 | 1532.77 | 1821.64 | 4 | 1 | 24.56 | 799.68 | 1391 |
| s-b-0 | thumb | 35.42 | 1812.91 | 1812.91 | 1519.29 | 1829.29 | 0 | 1 | 25.51 | 800.53 | 1331 |
| s-b-1 | thumb | 38.1 | 1780.58 | 1780.58 | 1508.87 | 1771.46 | 0 | 1 | 31.57 | 787.01 | 1385 |
| s-b-2 | fit | 67.38 | 1747.17 | 1747.17 | 1526.5 | 1740.78 | 0 | 1 | 25.29 | 799.9 | 1387 |

## Each target layer

One selection can have five different targets. Track each input until
the first constructed layer covers that target. At 100% the visible
image area must be covered by original detail. A newly exposed strip
on a pan needs its own check even if the previous page completed.
Fit requires the stable preview to be drawn. The next frame callback
checks coverage and records the page revision. The layer event alone
cannot establish that the GPU presented it.

Replay the two GFX JPEGs in the [pan check](../PERF_E2E.md#选择后立即放大)
with `OXY_GPUI_PAN=step`, tracing and atlas sampling. Both selections
finished with zero remaining reads and leases and no dropped events.
Each row below is in ms from selection. All ten targets emitted exactly
one layer event between input and coverage.

| Image | Target | Input | Layer | Callback |
| --- | --- | ---: | ---: | ---: |
| GFX100RF | actual | 0.1 | 216.895 | 223.375 |
| GFX100RF | panOut | 223.381 | 261.419 | 272.312 |
| GFX100RF | panBack | 272.321 | 302.294 | 309.088 |
| GFX100RF | fit | 309.096 | 603.256 | 613.563 |
| GFX100RF | rezoom | 613.569 | 661.419 | 668.689 |
| GFX100 II | actual | 54.966 | 100.367 | 106.503 |
| GFX100 II | panOut | 106.51 | 141.719 | 146.547 |
| GFX100 II | panBack | 146.556 | 163.344 | 168.294 |
| GFX100 II | fit | 168.303 | 347.477 | 358.486 |
| GFX100 II | rezoom | 358.492 | 389.97 | 395.991 |

Replaying three earlier logs from ordinary zoom, panning and rapid
selection produced byte-identical reports for 4, 2 and 10 selections
respectively. A missing event preserves the historical schema. A
duplicate or out-of-order event yields an unknown layer time.
