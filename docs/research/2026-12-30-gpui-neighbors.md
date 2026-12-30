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

### Input capacity before a distant decode

The RGB conversion check runs after decode. A Full PNG with an ICC
profile can return RGBA directly, so that check never sees its input.
We tried subtracting the actual input capacity before decoding
every distant candidate. The trial kept seven bytes per JPEG pixel
and four for other formats. We withdrew the extra restriction after
the [return test](#returning-to-a-distant-tiff) below.
The nearest photo and a selected Full keep their existing allowances.

In an isolated GPUI test, generate a Full preview of `nikon_d850.tif`.
With a 4096 × 2048 RGBA neighbor resident, the 256 MiB cache had
234,881,024 bytes free. The D850 output alone fit at 181,764,096 bytes.
The 71,150,465-byte input brought the sum to 252,914,561 bytes, exceeding
the available space by 18,033,537 bytes. The trial skipped the decode.
The final [D850 test](../../apps/desktop-gpui/src/loupe/warm.rs)
decodes the artifact, publishes the RGBA buffer as a distant neighbor,
checks that only that buffer reduces the remaining capacity and takes
it back by path, content and geometry. The 32 MiB neighbor survives.
Z6 also passed its existing RGB tile check. Six Core tests covered the
retained-pixel boundary, a one-byte deficit and a smaller candidate
across TIFF, RAW, HEIF, PNG and WebP.

For a separate Release check, leave the EOS 800D and FX3 after about
500 ms each, then zoom the D850. The initial and revised builds both
planned the D850 only as the nearest neighbor. The first build recorded
three preview callbacks at 409.59, 149.96 and 83.31 ms. The second
switched away before the 800D callback and recorded 283.33 and 83.29 ms
for the remaining photos. The D850 response and viewport took 16.55 and
799.91 ms before, 16.51 and 249.85 ms after. The last selection stayed
open for 800.03 and 1316.71 ms respectively. Both exits were clean.

That short tour did not exercise the changed rank. The callback
difference cannot be attributed to it. A pilot with consecutive clicks
in the ordinary zoom runner finished with zero leases and reads but
the report rejected the repeated selections. Exclude it and use the
navigation runner, which records clicks separately from selections.

### Returning to a distant TIFF

Run [the ten-click tour](../PERF_E2E.md#网格与胶片栏快速检查) in
independent temporary profiles with preview and lease traces. Visit
DSCF0075, EOS 800D three times, DSCF0075 again, EOS 800D three times,
Instax Mini Evo and D850. Consecutive clicks add 500 ms each without a
new selection. Only the last photo receives the zoom input. The first
visit to the 800D gives Core time to finish the D850 artifact. The second
visit is selection 4. The small Instax is rank 0 and the D850 is rank 1.
All four windows had 223,817,728 bytes free then, with the same 71,150,465
input bytes and 181,764,096 RGBA bytes. They retrieved the same Full
job within each session. The combined cost exceeded that allowance by
29,096,833 bytes.

| Order | Admission | D850 neighbor decode (ms) | Selected Full decode (ms) | Response (ms) | Focus and viewport (ms) | Peak RSS (bytes) |
| --- | --- | --- | --- | ---: | ---: | ---: |
| 1 | Retained pixels | 600.295 at rank 1 | Already prepared | 16.43 | 166.41 | 942637056 |
| 2 | Subtract input | 615.488 at rank 0 | 571.95 | 16.56 | 666.60 | 942702592 |
| 3 | Subtract input | 610.757 at rank 0 | 575.69 | 16.59 | 683.28 | 943456256 |
| 4 | Retained pixels | 593.339 at rank 1 | Already prepared | 16.45 | 166.46 | 942866432 |

The restriction moved the decode to the Instax selection. Both nearest
attempts were stale by completion. The selected Full then needed its
own decode. In the other two runs the distant decode completed in time
and both selections reported a prepared hit. An earlier 800D hit
differed in the first pair. Both windows in the reverse pair had that
hit. The viewport penalty repeated and peak RSS did not fall. All
four windows finished with zero leases, zero reads and no trace loss.

In the rebuilt executable with the original rule restored, selection
4 decoded the 71,150,465-byte input in 613.850 ms. Selection 6 reported
a prepared hit. Response was 16.41 ms, focus and viewport 166.40 ms,
peak RSS 973,733,888 bytes and the longest preview 316.66 ms. Exit
leases, reads and dropped events were zero.

Keep the original predecode rule. Charge retained RGBA to the shared
cache and measure temporary input separately. Preserve the existing
JPEG input check, post-decode RGB conversion checks and pressure
responses. Treat pressure as a separate constraint. The following
experiment keeps the original admission policy.

### Joining an in-flight TIFF decode

Leave out the second visit to the 800D. Run the [shorter
tour](../PERF_E2E.md#网格与胶片栏快速检查) with DSCF0075, the 800D
three times, Instax Mini Evo and D850. Selection 3 now starts the
nearest D850 decode. Both that request and selection 4 hit the same
Full artifact within each process. In the previous build the neighbor
took 612.672 ms, lost its selection and retained no pixels. The
foreground decoded the same artifact again. Response was 16.55 ms
and viewport 666.60 ms. With the original cache rule restored, this
still happened, at 16.56 and 699.94 ms.

[Allow the existing handoff](../../apps/desktop-gpui/src/loupe/warm/recent.rs)
for a satisfied, native-detail TIFF primary with a decoded Full
artifact. Keep it out of the fitted cache. The normal selection still
has to read the artifact through its own lease. The transfer requires
a matching revision, source facts, geometry, processing and exact
input bytes. The worker compares bytes outside the cache lock.
Failure or a missed claim retains the normal Full path. Direct strip
reads, interim previews, system renditions and embedded previews are
ineligible. The producer and waiter still use the same cancellation
and selection generation checks as the other Full transfers.

Use the restored build as A and the handoff build as B, with independent
temporary profiles, tracing on and the order A B B A A B. The first A
is the restored run above. The earlier build was also checked before
the first B and is excluded from these pairs.

| Pair | Neighbor decode A / B (ms) | Response A / B (ms) | Focus and viewport A / B (ms) | Peak RSS A / B (bytes) |
| --- | --- | --- | --- | --- |
| 1 | 624.102 / 613.223 | 16.56 / 16.56 | 699.94 / 199.92 | 1007665152 / 942194688 |
| 2 | 635.061 / 610.342 | 16.58 / 16.56 | 716.59 / 216.57 | 1008173056 / 870367232 |
| 3 | 616.128 / 610.197 | 16.55 / 16.57 | 683.27 / 216.58 | 1007173632 / 870400000 |

All three B producers reported `handed_to=4` and the selected Full
reported `predecoded=joined`. It never started another decode. The
time from selection to Full pixel readiness fell from 670.75, 672.88
and 652.23 ms to 159.97, 175.07 and 174.95 ms. The longest preview
callback among these six windows was 349.97 ms. The ten-click control
still reported `predecoded=hit`, with a 16.47 ms response and 166.47 ms
focus and viewport. All seven windows ended with zero UI leases, reads
and dropped events. The D850 and Z6 tile comparison also passed.
It checks tile ordering and pixels separately from the in-flight
transfer. These macOS window checks establish the mechanism. They
are too few for the release gate. Check Windows artifact identity
and timing separately.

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

## Color conversion on the original RGBA buffer

The D850 generates a PNG with a 492-byte camera profile. Its decoded
source and all copied tiles still use 181,764,096 bytes each. At a
centered 100% zoom, recheck the selected TIFF upgrade when it reaches
the ICC transform. Use the existing optional JPEG helper if it is idle,
the machine has at least four available CPUs and the image has at least
32 × 1024² pixels. No change to the decoder limits, worker pool or tile
queue. The helper and caller transform separate whole pixels with private
Little CMS state. Both must finish. Cancellation or failure on either
side discards the output. Otherwise, when the helper is unavailable, the
existing serial conversion remains valid.

Repeat the [four-camera sequence](2026-12-30-gpui-cancel.md#mixed-camera-samples)
with a temporary switch in one Release executable. Alternate CP, PC,
CP, PC, CP, PC. C requests serial color. P allows the idle helper.
The switch has been removed. All timings are in ms, measured from zoom
input. Medians describe six independent sessions per arm. These samples
do not establish a P95 or physical display latency. No Full was ready at
input. Every zoom reached coverage. All sessions drained without residual
leases, reads, jobs or lost trace events.

| Camera | Response C / P | Focus C / P | Viewport C / P | Earlier viewport with helper |
| --- | ---: | ---: | ---: | ---: |
| Nikon Z50 JPEG | 31.48 / 32.20 | 198.27 / 194.90 | 198.27 / 194.90 | 3/6 |
| Nikon D850 TIFF | 26.99 / 25.66 | 902.96 / 713.68 | 902.96 / 713.68 | 6/6 |
| Nikon Z6 TIFF | 23.21 / 23.05 | 164.94 / 166.22 | 164.94 / 166.22 | 3/6 |
| DSC_0090.HIF | 19.21 / 19.89 | 327.10 / 326.17 | 327.10 / 326.17 | 4/6 |

D850 decode to pixels ready fell from 589.91 to 404.23 ms. Pixels ready
to final merge fell from 197.15 to 189.30 ms. Peak footprint medians
were 1,412 and 1,413 MiB. Retain the change for earlier D850 coverage.
The Z6 viewport and the Z50 and HIF responses were slightly slower at
the median. No general improvement in these controls is established.

The D850 test checks the ICC length separately, confirms the zoom
predicate was reached, then compares every BGRA tile against a serial
RGBA decode. The Z6 check confirms it has no ICC. Both passed. The
GPUI comparison of centered and row-order delivery also passed for
both photographs. Separate tests check RGB and RGBA at an odd split,
cancellation on either side and a partial final band.

### Retained comparison

Cells for individual photographs give response, focus and viewport
coverage, in that order. The column suffix is the requested input
delay. Decode is from Full decode start to pixels ready. Merge is from
pixels ready to final merge. Peak is process footprint in MiB.

| Run | Z50 at 0 | D850 at 50 | Z6 at 150 | HIF at 500 | D850 decode | D850 merge | Peak |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| rgba-c-0 | 31.72/208.46/208.46 | 27.11/895.03/895.03 | 23.24/165.53/165.53 | 20.14/320.69/320.69 | 589.1 | 153.14 | 1413 |
| rgba-p-0 | 31.53/193.74/193.74 | 14.23/678.73/678.73 | 23.3/166.8/166.8 | 20.07/327.34/327.34 | 403.68 | 186.81 | 1414 |
| rgba-c-1 | 38.27/193.29/193.29 | 27.34/907.31/907.31 | 18.02/159.11/159.11 | 20.09/327.76/327.76 | 590.73 | 201.63 | 1411 |
| rgba-p-1 | 32.47/195.79/195.79 | 25.86/706.36/706.36 | 23.23/165.63/165.63 | 20.11/314.57/314.57 | 404.66 | 183.98 | 1412 |
| rgba-c-2 | 29.14/201.69/201.69 | 27.52/902.83/902.83 | 23.36/183.4/183.4 | 17.47/326.43/326.43 | 592.98 | 164.59 | 1411 |
| rgba-p-2 | 34.12/201.38/201.38 | 14.59/730.85/730.85 | 23.44/182.65/182.65 | 24.15/325.0/325.0 | 406.99 | 195.05 | 1412 |
| rgba-c-3 | 31.25/201.42/201.42 | 10.41/909.05/909.05 | 23.2/181.65/181.65 | 16.06/323.08/323.08 | 594.27 | 192.67 | 1414 |
| rgba-p-3 | 30.43/208.38/208.38 | 25.45/723.2/723.2 | 22.58/162.26/162.26 | 19.24/330.31/330.31 | 402.28 | 199.48 | 1415 |
| rgba-c-4 | 32.5/195.13/195.13 | 26.87/903.09/903.09 | 23.17/164.35/164.35 | 19.59/343.54/343.54 | 588.45 | 202.4 | 1418 |
| rgba-p-4 | 31.92/193.94/193.94 | 26.39/721.0/721.0 | 20.42/161.21/161.21 | 19.72/331.6/331.6 | 405.61 | 191.79 | 1418 |
| rgba-c-5 | 28.97/193.45/193.45 | 16.47/880.75/880.75 | 23.22/164.26/164.26 | 18.84/334.07/334.07 | 588.37 | 203.57 | 1410 |
| rgba-p-5 | 38.44/194.01/194.01 | 27.24/705.2/705.2 | 22.86/185.8/185.8 | 17.74/321.8/321.8 | 403.79 | 169.12 | 1412 |

### Final binary

Rebuild the normal probe without any comparison switch. The same four
inputs had response / focus / viewport of 30.43 / 198.84 / 198.84,
18.10 / 667.90 / 667.90, 23.22 / 143.32 / 143.32 and 24.62 / 340.34 /
340.34 ms. D850 kept the RGBA layout and took 401.43 ms from decode
start to pixels ready. The new trace contained 4 target layers and
ended with zero leases, reads, dropped events or unfinished jobs.

On this build run `tests/cameras/check.py --full --enforce-budgets`
with those four pinned fixtures. All passed the service budgets and
reference checks. The Sony HIF still produced two metadata ordering
warnings. The table shows service times independently of zoom. MAE
is the largest per-channel mean absolute error.

| Input | First preview ms | Repeat preview ms | First Full ms | Full MAE | Metal MAE |
| --- | ---: | ---: | ---: | ---: | ---: |
| Z50 | 172.81 | 4.73 | 168.85 | 0.193 | 0.023 |
| D850 | 64.81 | 0.84 | 943.84 | 0.021 | 0 |
| Z6 | 61.89 | 0.84 | 295.91 | 0.062 | 0 |
| DSC_0090.HIF | 406.78 | 4.74 | 924.03 | 0.272 | 0 |

The Metal check with video ran in 10.87 s. All 40 edge comparisons
returned zero mismatched pixels. The native loupe snapshot matched the
preceding build byte for byte.

### Rejected packed color conversions

Try retaining the tagged D850 as RGB after applying its ICC transform.
The input and decoded pixels at handoff fell from 252,914,561 to
207,473,537 bytes. At the last tile send the source and copied tiles
fell from 363,528,192 to 318,087,168 bytes. The entire process footprint
showed no consistent decrease. All D850 tiles matched the old RGBA
result. Check the next photos independently.

| Trial | Pairs | D850 viewport C / trial | HIF viewport C / trial | HIF slower |
| --- | ---: | ---: | ---: | ---: |
| Parallel RGB, separate builds | 10 | 911.73 / 630.97 | 328.94 / 340.02 | 9/10 |
| Serial RGB, separate builds | 6 | 909.78 / 769.48 | 325.23 / 342.98 | 5/6 |
| Parallel RGB, same executable | 6 | 909.78 / 651.75 | 337.47 / 352.41 | 4/6 |

In the first trial D850 improved in all ten pairs, but the following HIF
took longer in nine. Removing the helper preserved the HIF difference
and raised the Z6 viewport median from 165.59 to 181.62 ms. A temporary
switch in one binary still showed a longer HIF median. These traces do
not isolate a cause. Reject the packed color change. Only the existing
untagged PNG optimization remains.

The following trials used the same columns as the retained comparison.
`zoom` and `within` alternate CP and PC. `rgb` alternates XC and CX.
C is the ordinary RGBA control. X and P are serial and parallel RGB.
All sessions reached coverage and drained. Keep slow and first samples
in these tables. No trial had Full ready at input.

<details>
<summary>Individual sessions for the discarded variants</summary>

| Run | Z50 at 0 | D850 at 50 | Z6 at 150 | HIF at 500 | D850 decode | D850 merge | Peak |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| zoom-c-0 | 34.96/197.21/197.21 | 26.91/920.49/920.49 | 22.74/167.95/167.95 | 20.53/323.61/323.61 | 594.61 | 201.5 | 1413 |
| zoom-p-0 | 29.97/196.62/196.62 | 17.89/623.63/623.63 | 23.1/183.65/183.65 | 19.51/328.07/328.07 | 331.26 | 197.04 | 1414 |
| zoom-c-1 | 29.27/200.41/200.41 | 24.6/925.67/925.67 | 23.13/185.98/185.98 | 21.69/323.17/323.17 | 597.5 | 180.52 | 1411 |
| zoom-p-1 | 30.42/191.46/191.46 | 16.04/642.62/642.62 | 17.25/222.89/222.89 | 19.62/338.15/338.15 | 331.65 | 163.3 | 1411 |
| zoom-c-2 | 29.41/193.27/193.27 | 27.23/938.72/938.72 | 23.34/167.5/167.5 | 32.78/426.48/426.48 | 624.94 | 169.43 | 1419 |
| zoom-p-2 | 53.45/227.17/227.17 | 26.72/634.65/634.65 | 23.41/160.72/160.72 | 24.18/346.35/346.35 | 330.0 | 177.09 | 1416 |
| zoom-c-3 | 29.73/205.22/205.22 | 26.81/913.92/913.92 | 18.29/161.63/161.63 | 19.86/322.09/322.09 | 597.82 | 190.68 | 1413 |
| zoom-p-3 | 33.31/202.11/202.11 | 17.86/619.22/619.22 | 23.09/167.78/167.78 | 18.87/332.41/332.41 | 328.55 | 206.12 | 1415 |
| zoom-c-4 | 30.39/192.38/192.38 | 26.62/907.68/907.68 | 17.31/159.66/159.66 | 17.6/331.94/331.94 | 594.53 | 186.77 | 1411 |
| zoom-p-4 | 30.46/190.4/190.4 | 27.27/638.94/638.94 | 23.23/166.61/166.61 | 19.65/336.24/336.24 | 331.33 | 192.57 | 1423 |
| zoom-c-5 | 30.37/207.05/207.05 | 27.66/934.9/934.9 | 23.14/165.99/165.99 | 19.7/327.28/327.28 | 596.88 | 194.66 | 1413 |
| zoom-p-5 | 30.42/190.65/190.65 | 27.22/644.93/644.93 | 23.22/159.98/159.98 | 20.05/346.51/346.51 | 327.88 | 201.79 | 1416 |
| zoom-c-6 | 102.59/272.52/272.52 | 26.01/909.55/909.55 | 23.12/166.77/166.77 | 17.8/333.47/333.47 | 590.45 | 188.01 | 1407 |
| zoom-p-6 | 37.7/205.55/205.55 | 17.87/604.31/604.31 | 23.35/207.49/207.49 | 20.51/341.9/341.9 | 326.87 | 194.2 | 1413 |
| zoom-c-7 | 32.52/201.79/201.79 | 26.89/905.84/905.84 | 23.33/191.26/191.26 | 20.22/330.61/330.61 | 592.47 | 192.46 | 1413 |
| zoom-p-7 | 37.51/193.13/193.13 | 21.0/629.34/629.34 | 23.22/164.17/164.17 | 17.56/333.13/333.13 | 326.52 | 195.69 | 1420 |
| zoom-c-8 | 32.47/198.18/198.18 | 27.05/899.21/899.21 | 23.11/191.47/191.47 | 19.89/319.48/319.48 | 595.77 | 188.57 | 1414 |
| zoom-p-8 | 38.36/195.39/195.39 | 27.48/632.6/632.6 | 23.36/167.48/167.48 | 17.38/348.47/348.47 | 327.54 | 153.5 | 1414 |
| zoom-c-9 | 29.38/196.51/196.51 | 23.32/903.41/903.41 | 23.35/178.56/178.56 | 19.37/402.82/402.82 | 597.93 | 194.57 | 1419 |
| zoom-p-9 | 31.43/199.15/199.15 | 17.63/613.11/613.11 | 19.48/157.42/157.42 | 19.43/528.29/528.29 | 326.65 | 202.85 | 1409 |
| rgb-c-0 | 30.43/194.63/194.63 | 26.93/918.19/918.19 | 22.99/163.09/163.09 | 19.19/318.35/318.35 | 611.42 | 152.01 | 1412 |
| rgb-x-0 | 45.22/197.55/197.55 | 27.21/772.19/772.19 | 23.06/183.94/183.94 | 24.8/326.95/326.95 | 465.09 | 172.53 | 1413 |
| rgb-c-1 | 29.85/193.06/193.06 | 27.49/914.62/914.62 | 23.17/166.34/166.34 | 19.77/322.5/322.5 | 593.97 | 209.18 | 1413 |
| rgb-x-1 | 32.12/207.24/207.24 | 17.82/732.08/732.08 | 23.12/181.6/181.6 | 23.61/339.39/339.39 | 463.26 | 190.22 | 1412 |
| rgb-c-2 | 29.47/192.24/192.24 | 27.13/898.75/898.75 | 23.38/180.26/180.26 | 20.17/324.72/324.72 | 596.59 | 153.57 | 1409 |
| rgb-x-2 | 29.79/193.08/193.08 | 26.86/777.86/777.86 | 22.81/167.13/167.13 | 19.7/435.72/435.72 | 462.62 | 153.2 | 1412 |
| rgb-c-3 | 30.13/203.53/203.53 | 27.19/897.77/897.77 | 22.99/162.35/162.35 | 20.75/362.64/362.64 | 593.24 | 190.16 | 1411 |
| rgb-x-3 | 38.42/226.24/226.24 | 18.08/733.34/733.34 | 20.61/181.63/181.63 | 21.03/335.45/335.45 | 461.45 | 193.26 | 1418 |
| rgb-c-4 | 30.93/200.56/200.56 | 26.79/912.3/912.3 | 23.17/185.77/185.77 | 17.31/325.73/325.73 | 603.02 | 196.68 | 1415 |
| rgb-x-4 | 30.48/208.96/208.96 | 27.34/766.77/766.77 | 23.28/165.05/165.05 | 19.02/369.97/369.97 | 461.74 | 194.87 | 1407 |
| rgb-c-5 | 30.58/200.23/200.23 | 27.39/907.27/907.27 | 23.15/164.85/164.85 | 20.65/333.19/333.19 | 596.81 | 177.67 | 1412 |
| rgb-x-5 | 39.72/199.65/199.65 | 27.09/772.55/772.55 | 23.0/209.4/209.4 | 19.2/346.57/346.57 | 465.5 | 167.38 | 1415 |
| within-c-0 | 46.33/199.08/199.08 | 24.82/926.18/926.18 | 22.99/159.87/159.87 | 23.3/324.88/324.88 | 611.61 | 186.33 | 1412 |
| within-p-0 | 29.52/190.71/190.71 | 18.02/623.67/623.67 | 23.07/161.79/161.79 | 19.41/348.79/348.79 | 338.82 | 201.43 | 1415 |
| within-c-1 | 29.49/205.45/205.45 | 27.14/907.93/907.93 | 23.4/162.19/162.19 | 18.96/339.69/339.69 | 594.44 | 191.04 | 1419 |
| within-p-1 | 31.38/201.5/201.5 | 27.35/655.54/655.54 | 23.39/167.03/167.03 | 17.8/389.53/389.53 | 339.85 | 194.56 | 1411 |
| within-c-2 | 28.95/207.99/207.99 | 17.92/870.3/870.3 | 23.13/185.18/185.18 | 19.58/343.33/343.33 | 595.68 | 184.97 | 1414 |
| within-p-2 | 28.82/194.09/194.09 | 22.75/633.65/633.65 | 23.2/194.55/194.55 | 20.29/356.03/356.03 | 330.93 | 169.39 | 1422 |
| within-c-3 | 32.37/194.06/194.06 | 27.05/911.63/911.63 | 22.78/181.16/181.16 | 19.14/385.23/385.23 | 594.26 | 201.76 | 1417 |
| within-p-3 | 32.24/206.22/206.22 | 27.01/647.96/647.96 | 23.25/167.64/167.64 | 19.97/309.56/309.56 | 329.05 | 187.77 | 1411 |
| within-c-4 | 30.5/198.1/198.1 | 17.44/891.78/891.78 | 20.48/185.48/185.48 | 21.52/327.47/327.47 | 595.9 | 208.7 | 1421 |
| within-p-4 | 30.19/197.34/197.34 | 26.82/657.67/657.67 | 23.19/167.32/167.32 | 15.84/550.97/550.97 | 336.32 | 199.57 | 1415 |
| within-c-5 | 31.63/199.76/199.76 | 27.46/911.71/911.71 | 23.29/186.22/186.22 | 19.97/335.24/335.24 | 597.19 | 198.75 | 1412 |
| within-p-5 | 32.56/220.63/220.63 | 25.73/660.82/660.82 | 23.49/182.95/182.95 | 20.2/322.27/322.27 | 329.14 | 202.11 | 1414 |

</details>

## Replacing a queued page

On top of `fec295d6`, send two revisions of one selection followed
by the first revision of a second selection into a one-place queue
before the worker receives a job. Previously two reply channels closed
without any cancellation event. Record both displaced revisions at
replacement. The worker still receives just the newest job. A closed
queue returns the original error.

The offline report keeps cancelled revisions with their own selections.
For a page replaced before start, the start time is unknown. A worker
can also report cancellation after selection exit. Neither event is
evidence of a new target becoming visible. The two regression traces
cover revision reuse, cancellation after preparation, contradictory
histories and a dropped event. All 59 GPUI report checks passed. The
real GFX step replay above waited for coverage and cannot exercise a
queue replacement.

## Pressure while waiting for Core

At `fec295d6` the single GPUI neighbor worker received the pressure
wake only after its own blocking Full lookup had returned. Inject
Warning after the last eligibility check and the distant request
still reached Core. On a fresh profile with `2043.ARW`, one reader
had already received Interim and two more joined the upgrade. The
worker ran with a skipped video in the nearest slot and the ARW in
the second slot. The three subscriptions survived until development
finished.

Mark Full lookups as waiting until the reply. On Warning or Critical
take the distant waiting ID and withdraw it outside the selection
lock. The cache-only probe and first slot remain eligible. An Interim
reply can only update an existing subscription. Between batches the
worker still rechecks the latest pressure before withdrawing a
remaining Interim subscription. Recovery still increases admission
one slot at a time.

With the wake held, both pressure levels prevented admission of the
distant ID. The nearest ID completed under Critical. In the real
shared upgrade the count fell from three to two in 42.292 and 42.417
microseconds in two debug checks. The independent waiting reader
received a satisfied Full with the original revision. UI and read
leases were zero after shutdown. The separate Interim tests went
from two subscribers to one on warning, critical pressure and a
selection change. These are subscription timings. Native decoder
occupancy ends only when that call returns.

## A gesture between navigation and layout

After selecting photo 19 in the filmstrip, load photo 18 and send a
four-line wheel zoom within the same window update. The previous
stage is 574 × 400 logical pixels. A pointer 80 pixels right and
60 pixels above its center used to register at (367, 140). Selecting
the new photo had cleared the viewport before the next draw.

Pass the rendered column widths and stage height to the existing
scroll and pinch listeners. Both now retain the center that received
the event. The photo, offsets and pending zoom state still reset on
navigation. The same GPUI Release check measured (80, −60) before
the first photo arrived. The check runs inside the existing filmstrip
stage. No extra window or camera replay is required.

The Metal check captured 136 snapshots across 36 workspace stages,
passed the 15 fixed style comparisons with the existing fading
scrollbar mask, and reported zero mismatches in 40 rendering checks.
The two GFX JPEGs each reached all five zoom and pan targets. The
test dispatches an event to GPUI. It cannot measure hardware input
latency or a physical display while the console is locked.

## Holding distant reads before the first base

The filmstrip can fill its visible and nearby slots before the
selected image supplies any pixels. At that point an explicit zoom
was already pending but a distant thumbnail could start. The GPUI
test held a new HSP in the first UI update, with indices 0 and 1
visible and 2 and 3 nearby. The old pump requested 4 as well.
Now it starts 0, 1 and 2, keeps 3 and leaves 4 available for later.
The same test covers a missing JPEG thumbnail and resumption on Fit.
Keep the rule scoped to JPEG and TIFF, including HSP. Existing reads,
slot count, RAW and HEIF admission stay unchanged.

Compare two Release builds with the same cancellation, pressure and
trace changes. A uses the prior filmstrip rule and gesture anchor.
B also includes the anchor fix. The timed replay uses keyboard zoom
so the wheel handler is idle. Both use the atlas and both preview
traces. The first delay is zero. The ten-photo control order above
with D850 then Z6, and separately HSP then D850, did not hit the
race. Each build issued the four distant reads only after visible
detail. First response / viewport in ms were 84.99 / 888.02 and
40.41 / 912.47 on D850, 37.50 / 1827.30 and 68.08 / 1732.63 on HSP.

To isolate the race, follow D850 with five small JPEGs, DSCF0075,
Instax Mini Evo, Mini LiPlay Plus, Square SQ20 and Mini Evo Cinema.
Finish with Z6 TIFF and Z50 JPEG. Run AB, BA, AB, BA, AB, BA, BB,
AA, AB, BA. Extend the first three pairs because B had slower first
responses. Compare the number of new distant requests before the first
layer and starts before visible detail. Keep latency and readiness
separate.

| Metric | A | B |
| --- | ---: | ---: |
| Distant requests before first layer | 7 | 0 |
| Distant starts before first visible tile | 7 | 0 |
| Total distant starts | 20 | 20 |
| First response median, ms | 73.40 | 77.66 |
| First viewport median, ms | 877.47 | 872.62 |
| First response worst, ms | 133.28 | 120.33 |
| First viewport worst, ms | 898.10 | 1569.93 |
| Ready viewports at input across all eight positions | 50/80 | 50/80 |
| Completed zooms | 80/80 | 80/80 |

The first response sometimes followed Fit and sometimes the thumbnail.
The selected thumbnail itself finished in 13–78 ms on either build.
The direction of the response difference changed in the additional
runs. B6 spent 1057 ms between the interim Core result and the Full
read. No distant thumbnail had started. A similar [long wait on
the earlier control](#distant-thumbnails-during-zoom) occurred
before the change. Its cause remains open. Retain the narrow rule for
the measured reduction in competing requests. The runs establish
neither a latency win nor a tail guarantee. Both groups drained with
no leases, reads, unclosed jobs or dropped events.

<details>
<summary>First image in each eight-photo process, ms from zoom input</summary>

| Run | First layer | Thumb start | Thumb finish | Fit bytes | First layer time | First distant request | First distant start | Visible detail | Response | Focus | Viewport |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| a0 | Photo | 2.27 | 70.41 | 26.15 | 68.74 | 66.25 | 70.18 | 865.79 | 76.0 | 873.98 | 873.99 |
| a1 | Photo | 2.28 | 69.82 | 26.15 | 66.07 | 63.09 | 64.2 | 858.8 | 73.39 | 866.4 | 866.41 |
| a2 | Thumbnail | 1.19 | 13.42 | 76.08 | 21.55 | 863.22 | 864.01 | 863.16 | 43.22 | 871.52 | 871.53 |
| a3 | Thumbnail | 1.14 | 13.45 | 67.94 | 22.02 | 871.32 | 872.36 | 871.23 | 46.35 | 880.93 | 880.94 |
| a4 | Thumbnail | 1.35 | 13.45 | 73.48 | 21.49 | 874.28 | 875.72 | 874.23 | 43.54 | 882.76 | 882.77 |
| a5 | Photo | 1.82 | 73.97 | 26.06 | 65.18 | 62.34 | 63.96 | 876.39 | 73.41 | 884.8 | 884.81 |
| a6 | Thumbnail | 0.82 | 33.65 | 62.18 | 121.95 | 121.17 | 125.88 | 889.98 | 133.28 | 897.87 | 897.88 |
| a7 | Photo | 2.25 | 75.21 | 26.35 | 66.97 | 63.96 | 68.52 | 888.93 | 74.52 | 898.08 | 898.1 |
| a8 | Photo | 2.24 | 70.59 | 26.23 | 68.52 | 65.23 | 65.56 | 848.93 | 75.87 | 856.72 | 856.73 |
| a9 | Photo | 2.15 | 67.91 | 26.17 | 65.25 | 62.72 | 65.77 | 858.34 | 72.51 | 866.67 | 866.69 |
| b0 | Thumbnail | 2.59 | 68.61 | 54.44 | 75.03 | 1026.3 | 1026.98 | 1026.24 | 93.31 | 1034.46 | 1034.47 |
| b1 | Thumbnail | 2.37 | 65.07 | 26.25 | 74.37 | 845.71 | 846.79 | 845.62 | 83.05 | 856.35 | 856.35 |
| b2 | Thumbnail | 3.43 | 75.41 | 46.35 | 105.44 | 885.43 | 886.35 | 885.36 | 120.33 | 893.64 | 893.65 |
| b3 | Photo | 1.94 | 77.5 | 26.12 | 65.62 | 862.86 | 863.7 | 862.79 | 73.39 | 871.14 | 871.14 |
| b4 | Thumbnail | 1.14 | 13.12 | 73.75 | 22.12 | 853.26 | 854.1 | 853.2 | 43.17 | 861.53 | 861.54 |
| b5 | Photo | 2.33 | 69.67 | 26.2 | 65.58 | 865.7 | 866.6 | 865.64 | 73.42 | 874.08 | 874.09 |
| b6 | Thumbnail | 1.52 | 63.2 | 29.67 | 72.99 | 1558.65 | 1559.58 | 1558.57 | 81.9 | 1569.92 | 1569.93 |
| b7 | Thumbnail | 1.03 | 13.13 | 81.17 | 21.39 | 867.58 | 868.5 | 867.52 | 44.48 | 875.62 | 875.63 |
| b8 | Photo | 1.93 | 70.99 | 25.74 | 73.08 | 858.62 | 859.3 | 858.56 | 84.23 | 867.0 | 867.01 |
| b9 | Thumbnail | 0.87 | 13.23 | 70.73 | 22.05 | 848.31 | 849.22 | 848.23 | 43.98 | 859.92 | 859.93 |

</details>

### Mixed work and camera checks

Replay Canon 800D JPEG, Sony A7R IIIA JPEG and DSC_0090.HIF,
with 256 staged copies per photo in both modes. Only the scan arm
registered the isolated tree. These are two processes on B. Each cell
in the photo columns gives response / focus / viewport in ms.

| Mode | Canon | Sony | Nikon | Foreground ms | Simulated frame intervals over 50 ms | Peak footprint MiB |
| --- | --- | --- | --- | ---: | ---: | ---: |
| Control | 101.68 / 424.00 / 424.01 | 23.04 / 287.89 / 287.90 | 23.30 / 691.25 / 691.26 | 2028.90 | 1 | 1559 |
| Scan | 107.37 / 433.03 / 433.04 | 17.80 / 291.83 / 291.84 | 26.03 / 697.14 / 697.15 | 2041.77 | 0 | 1554 |

Indexing completed at 652.68 ms. At zoom exit, 134 embedded reads
had been reported. The scan finished all 768 paths at 3203.77 ms.
The two runs drained cleanly. One pair cannot establish a performance
difference. Physical I/O and display intervals were unavailable.

The six pinned Release camera checks with Full and budgets gave
first / repeat preview maxima of 421.335 / 4.839 ms, below the
800 / 150 ms limits. The highest repeat thumbnail was 5.186 ms.
D850, Nikon Z8 HIF, Sony 7CR HIF and Z50 passed. The command failed
two color checks at the existing threshold of 3. Panasonic S5 HSP
matched the [prior 4.36 native and 5.07 Full errors](2026-12-29-browse-admission.md#tiff-and-hsp-conversion-priority).
Sony 2043.ARW matched the [prior 4.95 Full error](2026-12-29-gpui-handoff.md#leases-during-a-raw-upgrade).
Keep these failures open and preserve the output transforms and
reference thresholds.

## Timing the TIFF upgrade

Repeat the eight-photo sequence from [the first-base test](#holding-distant-reads-before-the-first-base)
with the selected D850 first and the Z6 seventh. Use six isolated
processes, the same GPUI quality build settings, preview and lease
tracing and `/usr/bin/time -l`. Each pair of rows belongs to one process.
The first three processes split the worker into seven intervals.
The last three also measured file writes below the PNG output buffer.
These runs check attribution. They do not compare two optimizations.

Each worker total equals the sum of the next seven values in µs.
The first interval includes any interim reply. The source interval
covers opening the mapping and parsing the strip. The uncompressed
RGB strip has no native pixel decode. Row access can fault in pages
during streaming. Write time is part of streaming, and counts only
file write calls. File bytes measure logical output. Publication can
return before persistence. The viewport column is time from zoom
input to coverage in ms. Page faults are per process, repeated for
both images.

| Run | Faults | Camera | Worker | To stage | Staging | Permit | Source | Stream | Publish | To end | Write µs | Bytes | Viewport ms |
| --- | ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| trace 0 | 13631 | D850 | 1037416 | 24010 | 2747 | 1 | 49 | 1009411 | 646 | 552 | – | – | 1566.49 |
| trace 0 | 13631 | Z6 | 614612 | 1637 | 333 | 0 | 55 | 611423 | 609 | 555 | – | – | 640.509 |
| trace 1 | 0 | D850 | 289603 | 1028 | 3545 | 1 | 60 | 283928 | 644 | 397 | – | – | 853.032 |
| trace 1 | 0 | Z6 | 151346 | 1475 | 286 | 1 | 49 | 148637 | 513 | 385 | – | – | 163.179 |
| trace 2 | 0 | D850 | 315143 | 11904 | 4096 | 0 | 44 | 298028 | 602 | 469 | – | – | 851.136 |
| trace 2 | 0 | Z6 | 167523 | 12762 | 306 | 1 | 48 | 153460 | 528 | 418 | – | – | 214.785 |
| write 0 | 0 | D850 | 278221 | 20649 | 390 | 0 | 47 | 255950 | 636 | 549 | 33267 | 71150465 | 869.427 |
| write 0 | 0 | Z6 | 143797 | 1718 | 486 | 1 | 61 | 140604 | 548 | 379 | 12994 | 26960927 | 164.736 |
| write 1 | 0 | D850 | 315410 | 4566 | 497 | 1 | 42 | 309009 | 681 | 614 | 81717 | 71150465 | 833.582 |
| write 1 | 0 | Z6 | 147595 | 1682 | 344 | 1 | 54 | 144656 | 506 | 352 | 13006 | 26960927 | 164.922 |
| write 2 | 0 | D850 | 319951 | 1599 | 465 | 1 | 62 | 316812 | 618 | 394 | 85780 | 71150465 | 841.197 |
| write 2 | 0 | Z6 | 143683 | 1316 | 256 | 0 | 40 | 141166 | 548 | 357 | 12872 | 26960927 | 161.224 |

On the slow run the D850 spent 1,009.411 ms streaming and 1 µs waiting for
the conversion permit. The earlier b6 process reported 13,099 page faults.
The slow follow-up reported 13,631. None of the other five follow-ups
reported page faults. This cannot identify the file that caused a fault.
The slower run predates the write counters, so its write time is unknown.
On the last three runs the D850 writes took 33.267 to 85.780 ms.
The Z6 writes took 12.872 to 13.006 ms. All six sessions drained with
zero leases, active reads and dropped events. The old b6 replay still
produced the same zoom report.

### Checking the output buffer

A separate local Rust check replayed the size and call pattern of 1,085
64 KiB IDAT chunks after an 818 byte prefix. The data was synthetic.
Write an unlinked temporary file, count accepted bytes and calls under
`BufWriter` and time through flush. Alternate the default capacity with
263,216 bytes, enough for four chunks and framing. The output size was
71,120,398 bytes in each case. Calls fell from 2,171 to 272. Elapsed
times in µs, default / larger, were 52,742 / 40,058, 51,863 / 54,954,
44,182 / 72,857, 52,269 / 56,161, 76,562 / 39,292 and 62,544 / 39,836.
Three pairs favored each size. This test excludes source reads, compression,
publication and GPUI. Keep the default buffer. It avoids another
allocation increase without relying on a timing win from the call count.

## Promoting the next Full call

Start with `6f73d7fe`. In an isolated Core queue, seed only the
D850 thumbnail. Dispatch a Full preload and join it with a Loupe
request before the interim reply. Both received the same address
and revision, and a single 8256 × 5504 result followed. Before this
change the upgrade still used the original preload tier and left
the foreground gate idle. This failed the selected-work assertion.

Snapshot the highest live subscriber position at the handoff from
Interim to the next Full call. Preserve any higher dispatched priority.
Release the request lock before entering the foreground gate or calling
the media layer. Keep the original token and revision. The real-camera
test now passes with foreground protection. The ordinary queue test
checks Nearby → Loupe → Nearby on withdrawal, then Loupe again on
rejoin. Removing a waiter retains the other subscription. Both surviving
waiters get the original job's reply. The five focused tests ran in
2.81 s after compilation, including two opt-in camera tests.

### Switching to a different selection

This handoff requires a subscriber on the running job. Keep selection
changes and late arrivals separate. On a GPUI Release replay with
Z50 JPEG, D850, Z6 and 2043.ARW, each first drawable layer was a thumbnail.
Times from input to viewport coverage in ms were 203.009, 733.255,
639.632 and 832.075. The last three neighbor jobs were cancelled after
4.130, 5.238 and 3.963 ms. The selected TIFF requests arrived 79.233
and 53.096 ms after the old workers exited. The previous RAW did not
enter a decoder. There were no active joins in this run.

Two more isolated Release sessions used a 500 ms interval from the Z50
to a second photo. The D850 preload ran 77.376 ms before cancellation
and returned 1.964 ms later. Its selected viewport took 1464.10 ms.
With the Sony RAW, the selected request reused the earlier development
and the viewport took 1080.12 ms. Only the neighbor entered the native
decoder. All three sessions closed with zero reads, leases, open jobs
and dropped events. These single samples do not show a latency change.

Never keep an old TIFF conversion alive just on a path match.
The same-source lane serializes new conversions. D850 Full and
Preview reserve 405,171,888 bytes together, and Z6 needs 269,585,584.
Both exceed the 268,435,456 byte budget. The first selected Preview
could wait for the entire conversion. The [RAW transfer](2026-12-29-native-browse.md#selecting-a-raw-during-development)
requires a live, independently validated foreground consumer.

## Stopping a partial TIFF write

At `31446cca` the row loop checked for cancellation. On early return
both the PNG writer and the buffered file could still flush. Feed one
row to a 128 × 64 RGB stream, check the file is empty and cancel
before dropping the stream. The resulting file grew to 83 bytes.
With a cancellation check immediately before the file write, it stays
empty. After a completed 64 KiB write and 64 more buffered bytes,
cancellation leaves the length at 64 KiB with and without tracing.
In-flight OS calls can still finish. The encoder returns cancellation
to its caller, and the private output is discarded. The normal write
path retains its buffer, filter, compression and final flush.

Repeat the Z50 to D850 switch above three times at 500 ms. Use an
independent GPUI Release process each time. Record actual writes
from the original preload, including bytes accepted before cancellation.
These bytes are a cost of the abandoned attempt. They do not measure
the bytes avoided by the cancellation check. Each selected request
still wrote 71,150,465 bytes. No lease, active read, job or dropped
event remained at shutdown.

| Trial | Abandoned file bytes | Write µs | Cancel to worker exit µs | Zoom response ms | Viewport ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1 | 38,935,834 | 20,148 | 3,553 | 22.65 | 788.56 |
| 2 | 38,280,354 | 20,048 | 3,815 | 25.03 | 770.11 |
| 3 | 46,015,018 | 21,768 | 3,370 | 24.75 | 763.82 |

The earlier run saw 11,396 process page faults and had no partial-write
counter. The new three saw 636, 0 and 0. These runs cannot establish
a zoom speedup or a reduction in total writes. The controlled regression
isolates the extra flush on cancellation.

## A preview ahead of a TIFF preload

Rejected on the Z6. After the 512 px interim, a trial made a separate
1620 px Preview before resuming the neighbor Full. Compare against
`2e6a642c` on the same M1 mini. Use separate GPUI Release processes with
the quality probes, Metal offscreen, fresh app state and OS caching left
alone. Replay `nikon_z50.JPG`, then the TIFF at 500 ms with immediate
Actual on selection. Alternate order, starting with the baseline on
D850 and the trial on Z6. Times are ms. Focus and viewport coincided.

| Camera | Build | Base ready | Zoom response | Viewport |
| --- | --- | --- | --- | --- |
| D850 | Baseline | 63.63, 61.30, 80.82, 62.02 | 26.28, 24.67, 24.83, 24.55 | 1401.54, 762.41, 790.38, 770.14 |
| D850 | Extra preview | 66.59, 40.27, 39.35, 39.08 | 23.93, 24.67, 24.97, 23.23 | 790.73, 745.20, 788.35, 739.08 |
| Z6 | Baseline | 85.34, 87.15, 64.72 | 23.88, 24.94, 25.59 | 235.15, 240.08, 212.77 |
| Z6 | Extra preview | 23.76, 23.88, 23.02 | 28.31, 28.56, 27.97 | 684.00, 284.88, 297.72 |

D850 median abandoned writes fell from 43,622,516 to 28,906,990 bytes.
Z6 finished its earlier Full in all three baseline sessions and in none
with the extra preview. Median viewport time rose from 235.15 to 297.72.
Keep the first observations with 9026 and 4486 process page faults. Both
other Z6 trials also missed the handoff. No preloading change shipped.

## Preserving the camera JPEG

The next trial targeted bytes published and selected Preview service
time. Keep the existing TIFF qualification and the complete single-scan
decode. Copy only an upright, untransformed 1620 × 1080 camera JPEG.
Refuse APP markers, comments or an extra EOI. Carry the unmodified
parent RGB profile as one APP2 segment when present. A profile that
cannot be carried keeps the PNG path. A failed camera decode still
allows the primary strip fallback. The 512 px thumbnail, conversion
reservation, cache identity and full-resolution PNG do not change.

| Photo | Old PNG bytes | New JPEG bytes | ICC bytes | Preview first / repeat ms | Full ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| D850 | 3,457,147 | 880,375 | 492 | 47.025 / 0.881 | 944.531 |
| Z6 | 1,677,234 | 397,035 | 0 | 32.665 / 0.860 | 301.625 |

The full camera check accepted both photos and their preview budgets
of 800 / 150 ms. It used a separate isolated process. The regression
also compares every displayed RGBA pixel on cold delivery and cache
hit with the previous PNG. An analysis check exposed a difference at
512 px on D850 when the JPEG decoder chose a reduced IDCT. Decode the
original camera samples before the existing RGBA resize for both file
and in-flight analysis inputs. Both 1600 and 512 px cached analysis
results match the PNG reference byte for byte. The embedded preview
still cannot satisfy native detail.

### Immediate zoom after the switch

Repeat the same two-photo tour. Run the baseline and the JPEG version
in both orders. The initial offscreen pairs used the display change
before the small analysis input fix. All three real-window pairs used
the final analysis path. No background analysis was requested.
These are short checks with the Release quality probes. Do not combine
offscreen and window timings or infer P95s from them.

The table records all three real-window runs per arm in ms. The first
layer at input was a thumbnail. Focus and viewport coincided. None of
the twelve preloads had finished Full before the selection changed.
All runs closed with zero leases, reads and dropped trace events.

| Photo | Preview | Preview service | Base ready | Response | Viewport |
| --- | --- | --- | --- | --- | --- |
| D850 | PNG | 33.04, 23.62, 23.79 | 74.73, 59.04, 59.80 | 16.49, 16.56, 16.50 | 1583.41, 783.24, 816.71 |
| D850 | JPEG | 10.76, 10.58, 30.37 | 40.35, 40.86, 89.20 | 16.50, 16.48, 33.20 | 766.55, 799.87, 966.56 |
| Z6 | PNG | 21.46, 21.81, 24.91 | 42.37, 43.19, 46.31 | 16.50, 16.49, 16.46 | 316.51, 333.18, 316.35 |
| Z6 | JPEG | 7.27, 7.81, 7.18 | 18.29, 18.79, 16.56 | 16.48, 16.51, 16.44 | 749.88, 333.20, 300.01 |

Peak RSS ranges in MiB were 1013–1015 and 1008–1010 on D850,
612–613 and 606 on Z6. The faster base does not establish faster
zoom. Keep the 33.20 ms response and the first Z6 viewport in view.
The switch is driven by `node tests/perf/gpui-perf.mjs tour 1` with
the Z50 and either TIFF path, an isolated report directory per run and
`OXY_PREVIEW_TRACE=1 OXY_PREVIEW_LEASE_TRACE=1`. OS caching was uncontrolled.

#### Offscreen controls

The first D850 series had six pairs. Preview service medians changed
from 22.84 to 10.10 ms. Z6 had seven pairs, from 36.79 to 17.41 ms.
First thumbnail layers took 2.12 and 1.84 ms on D850, 1.37 and
1.37 ms on Z6. The following pairs list response / viewport in ms.
The first D850 baseline had 11,345 process page faults, the first
Z6 JPEG run 4456. Each used the same input geometry and timing.

| Photo | PNG | JPEG |
| --- | --- | --- |
| D850 | 26.85/1430.14, 24.61/786.92, 25.04/748.12, 24.84/778.03, 27.09/767.73, 22.17/747.25 | 36.39/740.49, 24.78/755.32, 27.48/755.60, 25.67/755.04, 26.26/745.85, 25.40/742.28 |
| Z6 | 21.15/210.12, 24.60/204.19, 24.92/341.88, 25.11/232.08, 27.02/224.99, 22.65/214.27, 25.11/214.72 | 27.85/656.62, 26.91/215.20, 28.24/282.78, 24.78/207.43, 25.21/181.52, 25.89/160.59, 23.67/183.27 |
| D850, ordinary zoom replay | 18.33/695.93, 27.22/727.74, 24.73/731.16 | 17.01/694.63, 17.37/690.45, 17.04/700.56 |
| D850 after Instax, no neighbor starts | 26.08/779.83, 24.95/852.23, 24.66/815.69 | 24.43/802.29, 24.71/766.16, 25.12/799.09 |
| D850 after FX3 | 27.03/796.41 | 27.04/792.34 |

The roughly 1 ms increase in the first two response medians prompted
three baseline-to-baseline pairs before the next comparison. Absolute
paired response differences were 3.60, 4.24, 2.38 ms on D850 and
9.20, 0.78, 2.96 ms on Z6. Repeat with the analysis fix included.

| Photo | PNG | JPEG |
| --- | --- | --- |
| D850 | 22.94/803.84, 23.24/768.98, 24.14/820.71 | 23.45/748.24, 365.02/1266.78, 35.68/792.92 |
| Z6 | 22.51/207.68, 22.67/226.99, 21.87/233.27 | 23.23/185.02, 24.78/184.32, 22.68/196.92 |
| D850 follow-up | 35.04/3004.48, 29.64/1304.48, 27.27/1116.47, 26.87/1147.52, 24.31/953.95, 27.47/1163.54 | 29.98/1067.11, 30.09/868.84, 25.44/1235.67, 22.67/989.33, 24.11/978.54, 34.03/1671.89 |

The 365.02 ms run drew a thumbnail layer at 7.87 ms, spent 276.41 ms
between decoder entry and media return and saw 8883 involuntary context
switches. Its paired baseline saw 1566. The follow-up had three neighbor
starts in six baseline runs and five in six JPEG runs. Host load was
high and changed during these trials. The response spike did not repeat.
Retain the slow samples without attributing them to a particular cause.
Limit the conclusion to smaller preview artifacts and lower median
preview service time on these two real photos. A release gate still
needs longer window series separated by cache state and load.

## Switching zoom modes at the edge before the first layer

Use an 888 × 656 logical stage and an 8000 × 6000 source. Zoom to 1.25
times Fit at (320, −250) relative to center, then switch to Actual or
75%. The intermediate image is 1000 × 750. Its maximum displacement
is 56 horizontally and 47 vertically. Without an intervening layer
the old path kept (−80, 62.5) and landed at (−640, 500) for Actual at
1×. A drawn layer had already limited the first offset to (−56, 47).

Use the same per-axis bounds before converting that pending center.
Only the saved relative displacement needs these limits. Apply the
subsequent movements in their own zoom mode. Wait for source size
and keep the pending center when the stage is unknown.

| Display scale | Actual | 75% |
| --- | --- | --- |
| 1× | (−448, 376) | (−336, 282) |
| 2× | (−224, 188) | (−168, 141) |

The same values now hold with no layer, an 80 × 60 thumbnail without
source size, or a layer with known source size. The 29 Loupe state tests
also cover later dragging, changing modes again, and reset. They drive
the input and layout code directly, independent of display refresh.

## A page reply between pan and draw

A page replacement could evict the left tile after the user had
already reversed to the left. The active request still had the right
selection and revision because layout had yet to retarget it. An
isolated GPUI test loads a 2048 × 8 JPEG and shows the left edge on a
512 × 8 stage. Pan right and request the next tile, reverse in the same
update, allow the receiver task to complete and draw again. Before the
fix the old right-hand reply replaced the left tile and the last draw
started another read. The test now verifies immediate coverage and the
identity of the original left tile.

Only a view awaiting layout retains the current job's one reply.
Recheck the snapped visible area after resolving the transform and
before building the layer. If only the margins changed, install the
same missing tiles on this draw with their original revision. Retargeting
drops obsolete replies, reports cancellation for prepared pixels and
keeps stale errors out of the current view. The worker still uses
one bounded channel. Normal completions merge immediately.

### GFX window check

Run `pan-step` with GFX 100RF followed by GFX 100 II in separate
GPUI Release windows. Use the same quality features and preview tracing
on both builds. Baseline includes the TIFF change. Trial includes the
edge clamp and page fix. Alternate the order for each pair. Each replay
waits for the first pan to finish before reversing, so the deterministic
test above supplies the overlapping-input coverage. All times are ms.

| Photo | Build | Response | Viewport | Pan 1024 px | Return | Rezoom |
| --- | --- | --- | --- | --- | --- | --- |
| 100RF | Baseline | 214.67, 165.05, 144.50 | 331.33, 188.04, 194.49 | 33.30, 33.32, 33.33 | 33.32, 33.32, 33.32 | 49.99, 49.97, 49.98 |
| 100RF | Trial | 179.48, 145.45, 145.95 | 229.30, 203.61, 195.95 | 33.48, 25.23, 33.38 | 99.81, 33.25, 33.25 | 50.00, 49.99, 66.68 |
| 100 II | Baseline | 16.89, 16.66, 16.62 | 50.14, 49.99, 33.28 | 33.33, 33.34, 33.36 | 33.31, 16.64, 16.63 | 33.32, 33.30, 33.35 |
| 100 II | Trial | 16.65, 16.66, 16.65 | 49.98, 49.98, 49.99 | 33.31, 33.35, 33.32 | 16.65, 33.31, 33.32 | 33.36, 33.32, 33.31 |

Focus and viewport coincided. The 99.81 ms return spent 86.464 ms in
region decode and 0.037 ms from tile preparation to merge. The 100 II
trial missed one more 16.7 ms frame on two returns. Its three return
decodes took 14.116, 14.160 and 14.345 ms, with merges under 0.05 ms.
All twelve selections made four region requests and dropped every
native tile on Fit. Each process closed with zero live leases, reads and
trace drops. These are timing checks for completed gestures. The
measured saving for the overlapping case is one avoided read.

In the separate two-camera pixel test, all six partial reconstructions
matched the corresponding full windows. The static Metal comparisons
and 40 edge checks passed. Use the [short region checks](../PERF_E2E.md#选择后立即放大)
for local iteration.

Rebuild the ordinary Release binary without quality probes. One
two-photo window returned in 33.31 and 33.32 ms. Both horizontal
offsets returned to zero, Fit released all tiles and rezoom took
49.96 and 33.32 ms. A separate ordinary `zoom` replay with Z50,
D850 and Z6 gave responses of 123.41, 16.65 and 16.64 ms. The first
photo had no base at input. The two TIFFs did, at input delays of
65.52 and 150.03 ms. Their viewport times were 1633.39 and 750.02 ms.
Full streaming occupied 1162.528 and 744.307 ms, including 39.123 and
18.641 ms in file writes. This stage includes mapped reads. Both
processes released every lease and read and dropped no trace events.

## Pairing saved window samples

Reuse the twelve TIFF tour reports above and the six GFX pan-step
reports. For each distinct manifest, pass `--compare` paired by build
and run in the [GPUI report](../PERF_E2E.md#选择后立即放大). The 18
reports contain 12 pairs of zoom inputs. Pairing and summarizing all
three sets took 8.15 ms on the first pass and 6.13–6.58 ms on seven
repeats, with the files already read. Ordinary reports matched the 18
previous JSON outputs and both ordinary Release outputs byte for byte.

The first GFX 100RF pair had a −102.03 ms viewport difference and a
+66.49 ms return difference. The two later returns changed by −0.07 ms
each. All pairs remain visible with their original sequence positions.
The reporter retains individual observations below 30 pairs of inputs
or three pairs of sessions in any given state. Larger groups include
the distribution of per-input differences and each arm's own timing
distribution. File order and input schedule are verified from the
saved reports. Host load, launch order, actual display settings and
external cache state still require a record from the original run.

## Reading the selected TIFF strip

The [PNG trace](#timing-the-tiff-upgrade) showed that the Full conversion
and its subsequent decode consumed most of the wait. On one D850 switch,
the ordinary Release build spent 1,162,528 µs streaming the strip into PNG,
including 39,123 µs of file writes. A later GPUI decode still had to produce
the original pixels. The Z6 spent 744,307 µs streaming, including 18,641 µs
of writes. A faster Preview alone did little for that wait.

Try a native Full session for local macOS GPUI selections whose verified
camera Preview identifies an upright D850 or Z6. Bind the Preview revision
before looking in the recent cache. At Full admission, check the actual file
revision under the same per-source gate as the ordinary consumer. Reuse a
live projected Full, or join its producer if it has subscribers. A cancelled
neighbor still leaving a worker slot cannot force a new PNG. For other
misses keep one of the existing Full workers, its cancellation token and
foreground guard through delivery. On an unsupported layout, resume the
original artifact request from the Loupe lane with the same revision,
epoch, generation and cancellation check.

Read the primary RGB strip only after confirming the layout again. Use the
selection's lazy file mapping. At each tile, reserve the mapping, 16 MiB
of workspace and at most 4 MiB of output under the existing conversion
limits. Recheck the source and release the permit before sending. The
D850 uses its original ICC profile and a worker-local RGBA transform.
Send each tile once, preserving the ordinary six-tile backpressure and
Full completion. The first version picks the order once, before delivery.
Only a known centered 100% view gives priority to the focus and viewport.
An undisturbed selection always reads all pixels. This saves encoding,
a second decode and temporary storage. It does not cache a Full projection
or PNG. A subsequent selection can read the strip again, including after
a recent Fit hit. Existing neighbor artifacts, other orientations, network
volumes, other hosts and WebView retain ordinary artifact delivery.

### Window pairs for the strip

Compare `66c1619b` (A) to the first strip version (B) with ordinary GPUI
Release windows on the same M1 Mac, 60 Hz, local APFS. Use fresh profiles
and the same viewport for each run. Leave OS caches uncontrolled. Record
`OXY_PREVIEW_TRACE=1 OXY_PREVIEW_LEASE_TRACE=1`. Run `gpui:perf zoom 1`
with the Z50 JPEG followed by three D850 / Z6 cycles. Order AB, BA, AB.
Use the paired report reader with each A before its corresponding B.
The first three inputs use distinct files. Later inputs revisit them in
that process. The last two rows use a separate `pan-step` AB pair.
Times in ms, A → B. Each list follows pair order. Input is relative to
selection, response and viewport relative to the actual input, and Full
merge relative to selection. Every focus observation matched its viewport
time at the recorded precision. These are application timing proxies.

| File | Requested | Actual input | Response | Focus and viewport | Full merge |
|---|---:|---|---|---|---|
| Z50 | 0 | 1 / 0.17 / 0.19 → 0.88 / 0.15 / 0.2 | 202.71 / 128.12 / 117.32 → 130.3 / 149.36 / 129.23 | 402.7 / 311.48 / 290.7 → 313.64 / 332.74 / 362.54 | 431.01 / 335.6 / 306.41 → 348.0 / 353.94 / 389.24 |
| D850 | 50 | 66.66 / 50.02 / 66.65 → 50.03 / 66.67 / 50 | 16.65 / 16.63 / 16.65 → 16.6 / 16.66 / 16.65 | 733.37 / 783.53 / 716.66 → 33.28 / 233.33 / 49.98 | 821.86 / 848.62 / 812.26 → 521.4 / 523.79 / 518.85 |
| Z6 | 150 | 150 / 166.54 / 150.04 → 150.02 / 166.65 / 150 | 16.64 / 16.67 / 16.64 → 16.65 / 16.67 / 16.64 | 149.98 / 133.33 / 166.65 → 16.65 / 16.67 / 16.64 | 306.49 / 313.38 / 320.76 → 66.16 / 49.77 / 49.02 |
| D850 | 500 | 500.03 / 516.78 / 516.65 → 500.01 / 516.65 / 516.66 | 16.65 / 16.65 / 16.66 → 16.62 / 16.66 / 16.65 | 133.33 / 116.56 / 166.68 → 16.62 / 16.66 / 16.65 | 632.45 / 639.83 / 680.99 → 480.2 / 507.09 / 480.04 |
| Z6 | 0 | 0.06 / 0.05 / 0.06 → 0.82 / 0.81 / 0.82 | 16.58 / 16.51 / 16.58 → 15.81 / 15.83 / 15.82 | 133.25 / 133.17 / 149.92 → 32.49 / 32.47 / 32.48 | 138.04 / 137.39 / 139.68 → 44.3 / 44.41 / 43.33 |
| D850 | 50 | 50 / 66.66 / 67 → 50.01 / 66.67 / 66.66 | 16.68 / 16.67 / 16.27 → 16.65 / 16.65 / 16.67 | 566.67 / 600.03 / 616.3 → 200 / 166.67 / 166.65 | 629.15 / 678.02 / 689.67 → 460.84 / 456.21 / 451.36 |
| Z6 | 150 | 150.01 / 166.67 / 166.65 → 166.65 / 166.64 / 166.65 | 16.63 / 33.3 / 16.66 → 16.66 / 16.66 / 16.67 | 16.63 / 33.3 / 16.66 → 16.66 / 16.66 / 16.67 | 147.3 / 153.81 / 147.83 → 49.63 / 57.96 / 49.72 |
| D850 pan | 0 | 0.16 → 0.14 | 122.17 → 132.17 | 855.42 → 165.5 | 885.7 → 626.73 |
| Z6 pan | 50 | 66.67 → 66.64 | 16.65 → 16.63 | 233.32 → 16.63 | 315.43 → 69.91 |

The six TIFF inputs per zoom run all had a base. The first Z50 and the
first D850 in the pan pair did not. At input, viewport and Full were both
ready on 3/18 TIFF visits in A and 9/18 in B. No predecoded hit was
reported. The D850 pan pair responded 10 ms later on B. Outward 1024 px
and return to zero took 16.64 / 16.66 → 16.71 / 16.65 ms on D850 and
16.66 / 16.64 → 16.66 / 16.64 ms on Z6. All eight runs finished with
zero open reads, UI leases or dropped trace rows. The slowest JPEG
viewport in A was 402.70 ms and in B 362.54 ms. Two of the three JPEG
pairs favored A. These short samples cannot establish a JPEG speedup
or a tail bound.

| Process measurement | A, in pair order | B, in pair order |
|---|---|---|
| Peak RSS, MiB | 1024 / 1018 / 1019 | 825 / 822 / 823 |
| Wall seconds | 4.78 / 3.52 / 3.45 | 3.47 / 2.65 / 2.64 |
| User seconds | 3.56 / 3.69 / 3.56 | 2.56 / 2.62 / 2.57 |
| Kernel seconds | 0.63 / 0.43 / 0.43 | 0.32 / 0.31 / 0.31 |

In the Release offscreen quality build, a four-input D850 / Z6 loop
used 663 → 336 MiB peak process footprint. The first pair of conversions
in A wrote 71,150,465 and 26,960,927 PNG bytes. The four selected strips
in B wrote none. This excludes speculative work on other selections and
measures logical writes, without inferring physical I/O. A separate
80 ms rapid Z50 / D850 / Z6 replay ended the cancelled D850 worker
510 µs after cancellation. The final Z6 viewport took 316.97 → 32.22 ms.
Both versions drained. The figures are single samples.

### Strip checks

* All 54 D850 and 24 Z6 BGRA tiles including partial edges matched an
  independent decode of the corresponding Full PNG. Each camera used one
  shared source open. The selected session still loaded every tile.
* Replacing the source, withdrawing the consumer with six slots occupied,
  cancelling a pending or active directory, and joining queued and active
  producers are covered separately. A recent Fit hit still pins the file.
* The two pinned camera checks passed including native detail and color.
  First / repeat preview maxima were 45.918 / 0.984 ms against 800 / 150 ms.
  Camera service Full took 457.033 / 58.629 ms for D850 / Z6. The existing
  Metal baseline, video probe and 40 tile checks passed. Windows, remote
  performance and physical display latency remain unmeasured.

## Zoom arriving between TIFF reads

With a recent Fit the native reader can send several tiles before the input.
On the sixth selection of the first strip experiment, it was still working
through the top rows while the exact center was known. Keep sending in row
order until the first confirmed centered 100% target. For independent strip
reads only, rank the remaining positions once and skip the already sent
row prefix. No allocation of another raster, restart, or reorder of issued
reads. Keep ordinary artifact delivery unchanged. Check all 55 + 25
possible prefix lengths for the two camera dimensions, including a complete
focus and the end of the stream.

Measure B (`c9e02884`) → C (one opportunity to prioritize the remaining
reads). Reuse the first B zoom session and B pan session, then run C,
B, C, C, B, and a C pan session. Same machine, profile isolation, inputs,
timing proxies and units as [the original pairs](#window-pairs-for-the-strip).
All focus times match viewport times except the third B Z50, whose focus
took 465.37 ms. No warm Full hits. Input-time viewport and Full readiness
were 9/18 → 8/18 on TIFF. The first C visit to Z6 missed. The first C
process took 4.81 s, compared with the other two at 2.55 s each.

| File | Requested | Actual input | Response | Viewport | Full merge |
|---|---:|---|---|---|---|
| Z50 | 0 | 0.88 / 1 / 0.16 → 0.72 / 0.15 / 0.15 | 130.3 / 128 / 132.03 → 137.47 / 138.58 / 132.87 | 313.64 / 311.32 / 482.03 → 348.82 / 321.95 / 299.55 | 348.0 / 353.41 / 527.39 → 383.1 / 337.49 / 323.6 |
| D850 | 50 | 50.03 / 50.01 / 66.68 → 50 / 50.02 / 50.02 | 16.6 / 16.65 / 16.64 → 16.65 / 16.63 / 16.64 | 33.28 / 33.32 / 33.31 → 183.32 / 33.32 / 33.31 | 521.4 / 523.71 / 542.44 → 1356.36 / 522.67 / 521.63 |
| Z6 | 150 | 150.02 / 150.01 / 150.03 → 150.02 / 150 / 166.66 | 16.65 / 16.66 / 16.65 → 16.64 / 16.66 / 16.64 | 16.65 / 16.66 / 16.65 → 349.97 / 16.66 / 16.64 | 66.16 / 76.08 / 75.18 → 636.75 / 75.65 / 75.19 |
| D850 | 500 | 500.01 / 500.01 / 516.64 → 500.02 / 516.66 / 500.01 | 16.62 / 16.65 / 16.66 → 16.64 / 16.65 / 16.66 | 16.62 / 16.65 / 16.66 → 16.64 / 16.65 / 16.66 | 480.2 / 481.43 / 497.99 → 472.82 / 477.14 / 480.12 |
| Z6 | 0 | 0.82 / 1.07 / 0.96 → 0.94 / 0.94 / 0.93 | 15.81 / 15.57 / 15.67 → 15.7 / 15.7 / 15.7 | 32.49 / 32.21 / 32.34 → 32.35 / 32.34 / 32.34 | 44.3 / 44.66 / 49.18 → 45.41 / 44.49 / 44.44 |
| D850 | 50 | 50.01 / 66.67 / 66.68 → 50.01 / 66.67 / 50 | 16.65 / 16.65 / 16.64 → 16.64 / 16.65 / 16.65 | 200 / 183.34 / 183.33 → 33.31 / 33.32 / 33.33 | 460.84 / 458.34 / 491.59 → 454.23 / 453.24 / 454.18 |
| Z6 | 150 | 166.65 / 166.65 / 150.02 → 166.67 / 166.65 / 166.65 | 16.66 / 16.64 / 16.64 → 16.63 / 16.66 / 16.66 | 16.66 / 16.64 / 16.64 → 16.63 / 16.66 / 16.66 | 49.63 / 49.63 / 59.02 → 49.54 / 49.62 / 49.51 |
| D850 pan | 0 | 0.14 → 0.17 | 132.17 → 128.69 | 165.5 → 162.03 | 626.73 → 651.03 |
| Z6 pan | 50 | 66.64 → 66.66 | 16.63 → 16.66 | 16.63 → 16.66 | 69.91 → 70.2 |

On visit six the first tile was already sent at 31.129 / 30.713 / 31.112 ms.
The remaining focus and viewport tiles were all sent within 23.548 /
25.409 / 23.747 ms of the zoom input. Outward and return pans in C took
16.67 / 16.64 ms on D850 and 16.65 / 16.65 ms on Z6. The three C zoom runs
peaked at 823 / 823 / 824 MiB RSS. The Z50 first response in C was slower
by 7.17 / 10.58 / 0.84 ms than the three B samples. The change runs only
on TIFF and the first JPEG precedes selection of either TIFF. Keep the
first-image variation visible.

### New file identities

In the first C run, the Z6 worker spent 131.1 ms before sending a tile.
The other two took about 2 ms. Repeat the Z50 → D850 → Z6 sequence
with a new APFS copy-on-write clone of each TIFF in a temporary directory
for every process. Use the same names and move each test directory aside
after exit. This changes file identities. It does not flush storage caches
or prove a physical disk read. A is the original PNG build, B the first
strip build and C the version that can prioritize unread tiles. Use
the same 50 / 150 ms target delays. Times below are in ms.

| Run | D850 response / focus / viewport | Z6 response / focus / viewport | D850 / Z6 Full merge | Peak RSS MiB |
|---|---|---|---|---:|
| A1 | 16.65 / 1483.39 / 1483.40 | 16.65 / 733.37 / 733.38 | 1555.30 / 888.40 | 1019 |
| C1 | 16.67 / 183.30 / 183.31 | 16.61 / 333.30 / 333.32 | 1390.71 / 608.52 | 647 |
| B1 | 16.66 / 683.37 / 683.38 | 16.65 / 350.01 / 350.02 | 1360.07 / 609.20 | 648 |
| C2 | 16.67 / 333.35 / 333.35 | 16.63 / missing / missing | unavailable | unavailable |
| C3 | 16.64 / 183.32 / 183.34 | 16.65 / 316.67 / 316.69 | 1476.21 / 591.74 | 649 |
| A2 | 16.63 / 1633.39 / 1633.41 | 16.62 / 766.67 / 766.69 | 1735.31 / 921.21 | 1021 |
| B2 | 16.65 / 183.37 / 183.38 | 16.64 / 333.36 / 333.38 | 1360.63 / 590.45 | 649 |

The four successful strip runs spent 131.85–145.95 ms from Z6 worker
start to first tile. This reproduces the slower first tile in both strip
builds. It does not isolate the cause of the earlier run. The C2 process
stopped reporting after responding to Z6. The display was unlocked.
A one-second process sample found the main thread waiting in AppKit
and the Full workers idle. The harness stopped it after 120 s. The failed
report contains the partial measurements and no shutdown trace. C3 used
another pair of clones and completed. Keep C2 as an unresolved failure.
All six complete runs ended with zero dropped events, leases and reads.

## Identifying a strip session

Use the ordinary or rapid zoom report on a saved trace. Match the single
`delivery=tiff_strip id=full-N` marker to the same selection's Full request,
session queue timestamp, worker start and end. HEIF also uses the session
queue. The file extension alone cannot identify which producer ran.
Read `timeline[].tiffStrip` for this path. It has no PNG input or whole
decoded frame. Worker time includes waits for tile delivery.

Reprocessing 14 complete strip reports found all 60 sessions. Six earlier
reports produced identical summaries. In one rapid offscreen cancellation
the worker sampled a 510 µs tail just before logging its end. The interval
between the two trace timestamps was 0.511 ms. Pending work that never
started has no worker interval.

## When display callbacks stop

A missing next-frame callback prevents the in-frame deadline check from
running. Start one independent timer per real zoom replay. After ten
seconds without a callback, stop if the window is invisible or ordinary
Full delivery has finished. Give a visible unfinished source or paged
image the original timeout. The timer never requests a redraw.

The first attempt to hide a child window did not establish that it was
hidden. The four inputs completed. Running the test launcher with an
AppKit run loop confirmed its own child was hidden on the D850 selection.
At 10,000 ms without a callback, all 54 tiles had arrived and all three
proxy times were present. The viewer cancelled and shut down normally.
The harness rejected the run and saved 150 trace lines including
`dropped=0` in the failure report. No later input was counted.
This demonstrates one failure mode. The earlier C2 cause remains unknown.

A separate visible Release run with fresh file identities completed
in 2.64 s. D850 and Z6 viewport proxies were 183.31 and 366.69 ms,
with peak RSS of 647 MiB, no dropped events, active reads or leases.
Keep this diagnostic check separate from the A/B/C comparisons.

## Centering a Z6 strip band

In the visible check above, the first tile waited 162.78 / 140.80 ms
after worker start on D850 / Z6. Queue time was 16 / 29 µs and the
handoff took 44 / 11 µs. Reproduce just the strided read from a new
APFS clone. Copy 3,072 bytes from the start of each of 1,024 RGB rows
in a read-only mapping. On this 16 KiB page host that spans 1,212 / 1,134
pages for 3 MiB of pixels. On Z6 a first pass took 128–140 ms, against
0.44–0.46 ms one tile to its right. The observed page-fault counters
do not measure physical storage traffic. A 64 to 256 row `MADV_WILLNEED`
hint still took 129–132 ms on Z6. Leave file handling unchanged.

At 100% the Z6 center lies 36 pixels above a tile boundary. Keep the
middle half tile together by shifting the vertical grid for direct reads
only. Clip both edges and translate the target before ranking the unread
rectangles. The five bands on Z6 are 476, 1024, 1024, 1024 and 476 rows.
D850 already covers that middle region. Retain its six bands.
There are now 30 Z6 tiles instead of 24, with the same number of pixels
and at most six pending tiles. The two delivery orders match on all 84
tiles across the two photos. The deterministic order check covers every
possible prefix, including the last tile.

Compare ordinary Release at `d1302d59` (A) against the shifted grid (B)
on the same Mac and window. Use new TIFF file identities as above.
The first six rows select Z50, D850 and Z6 with a 150 ms target for Z6.
The last two omit D850 and target 50 ms. Each row shows the Z6 selection.
Use the window's proxy clocks in ms. Worker start to first tile and
selection to Full merge use the trace. Wall seconds include the process
outside the trace. The proxy clocks are rounded independently.

| Run | Input | Response | Focus and viewport | First tile | Full merge | Peak RSS MiB | Wall s |
|---|---:|---:|---:|---:|---:|---:|---:|
| B1 | 150.02 | 16.63 | 249.98 | 49.62 | 604.61 | 649 | 3.67 |
| A1 | 150.01 | 16.66 | 350.02 | 140.94 | 615.06 | 647 | 3.60 |
| A2 | 150.00 | 16.65 | 350.00 | 149.24 | 636.61 | 647 | 2.68 |
| B2 | 166.68 | 16.63 | 266.64 | 63.97 | 648.76 | 648 | 8.20 |
| A3 | 150.01 | 16.62 | 333.33 | 143.41 | 610.90 | 648 | 2.59 |
| B3 | 150.01 | 16.64 | 283.34 | 48.27 | 642.84 | 649 | 2.70 |
| B4 | 66.63 | 16.65 | 216.68 | 59.34 | 612.00 | 505 | 1.20 |
| A4 | 50.00 | 16.65 | 450.00 | 136.56 | 632.26 | 518 | 1.31 |

The median target wait fell from 350.00 to 266.64 ms for the three
150 ms pairs. Median Full merge rose from 615.06 to 642.84 ms. B2's
last timed event was at 2.57 s. Its longer wall time is unexplained.
The single 50 ms pair also had a one-frame difference at input.

Repeat the existing seven-input sequence with the original files, in
order A, B, B, A. First Z6 viewport waits were 383.34, 16.66, 16.64
and 16.66 ms. The first A read took 147.75 ms to send a tile. All other
first reads took under 3 ms. Revisit waits for the two Z6 steps were
32.31–32.34 ms and 16.64–16.66 ms. RSS peaks were 824, 826, 832 and
823 MiB. D850 kept its original layout with a 3,340 ms Full merge
outlier on the first A run. All twelve windows drained leases and reads
and reported no trace loss. Keep the change for earlier centered detail
on this path. These samples cannot establish a P95 or a win on total
work, large viewports or other storage.

The two-camera quality run reported 54 and 30 tiles. It passed the
native detail and color checks. First and repeat preview times were
at most 46.219 and 0.946 ms. The separate Metal suite reported zero
mismatches in all 40 edge checks.

## Conversion space while publishing a thumbnail

Large TIFF thumbnails reserve the source plus the larger of the resize
and encoding workspaces. Once the PNG enters its final allocation, the
RGB intermediate, RGBA input and encoder have gone away. Publication
can still wait on source verification and the resource registry. Protect
the mapping retained by the read scope and the encoded PNG during that
wait. Keep the slot. Only a smaller byte reservation wakes waiters.

The D850 thumbnail initially reserves 184,788,480 bytes. One foreground
Z6 strip tile needs 95,237,376 bytes. Together they exceed the 256 MiB
gate by 11,590,400 bytes even with a second free slot. At publication,
the D850 reservation now covers 142,059,008 source bytes plus the exact
PNG length. With a single slot occupied, the next Z6 tile fits.

The isolated test observes actual retained bytes and slots in the
registry's publication callback and checks the Z6 reader's requirement.
A separate gate test admits foreground work against the returned bytes,
rejects increases and verifies the final counters after both permits
drop. The two tests took 0.16 s after compilation. This establishes
capacity in this overlap. It does not measure a user-visible delay or
guarantee isolation while the thumbnail is still encoding, with two
slots in use, or for other decoders.
The combined ordinary Release passed the separate 1024-pixel pan and
return replay. The four coverage callbacks took 16.71, 16.65, 16.64
and 16.65 ms. The initial D850 response was 212 ms before a base was
available. The run finished with zero dropped events, leases and reads.
This non-paged replay does not include Fit and rezoom.

## One hundred rapid selections

Compare the ordinary Release before direct strips (`66c1619b`) with
`4b17f91b` on the same 60 Hz Mac. Run the older version first. Use a
fresh temporary profile per window and alternate the two original
local TIFFs D850 → Z6 fifty times. Request the next file after 80 ms
until the last Z6, then request 100% immediately. Keep the same OS
cache. This tests repeated selection and cancellation with two real
files. It cannot represent a folder of 100 different photos.

| Window measurement | PNG | Direct strips |
|---|---:|---:|
| Dwell median / slowest (ms) | 83.34 / 110.48 | 83.34 / 123.17 |
| Full merged out of 100 | 1 | 50 |
| Selected worker cancellations | 98 | 49 |
| Cancellation tail median / maximum (µs) | 2,173 / 14,563 | 1,933 / 5,281 |
| Final response / focus / viewport (ms) | 16.58 / 283.26 / 283.26 | 16.58 / 33.26 / 33.26 |
| Peak RSS (MiB) | 427 | 418 |
| Wall / user / kernel (s) | 8.96 / 6.66 / 1.47 | 8.66 / 6.45 / 1.47 |

Run `gpui-zoom-report.mjs --compare --rapid` and `preview-work.mjs`
on the same two JSON files. Both windows issued 99 Full requests.
No wait coincided with both Full slots being occupied. In the older
window, 98 distinct cancelled jobs wrote 1,259,259,851 logical bytes
to temporary PNGs and spent 534,403 µs in those writes. The successful
final PNG separately accounted for 26,960,927 bytes. In the new window
all 99 requests used direct strips. None produced a Full PNG.
The first selection in each window ended before a Full request started.
All 50 Z6 selections in the new window merged their Full pixels.

The cancellation populations changed. The selected tail P95 was
2,743 → 2,912 µs, despite the shorter maximum. Do not infer a general
improvement in cancellation latency. Both traces ended with zero lost
events, reads and leases. This is one pair, with one final zoom each.
There is no measurement here of physical writes or display presentation.

## Returning a cancelled read pin

A neighbor can finish producing the Full resource before its caller
abandons the file copy. In a mixed offscreen replay, job 47 produced
serial 8. The first reader stopped after copying 2,097,152 of 9,142,272
bytes. Its pin ended 79 µs after selection exit and 9 µs after the copy
reported cancellation. Subsequent reads of serial 8 moved the last
observed unpin to 72,627 µs after exit.

The [report](../PERF_E2E.md#选择后立即放大) keeps both endpoints.
For the first read it requires a successful, single-consumer producer,
the same serial and a unique file operation on the same read pin.
An intervening hit, join, renewal or second read prevents assignment.
The parser keeps 64-bit IDs as strings and omits pin tokens from output.
No new probes run in the viewer.

Of 54 cancelled file operations in 51 archived GPUI logs, 46 could be
assigned. The eight ambiguous operations stay unattributed. The original
timeline fields matched on all 51 logs. These are probe observations
from different scenarios, unsuitable for pooling as a release sample.

| Evidence | Assigned | Observed cancellation to unpin | Selection exit to unpin |
|---|---:|---:|---|
| Older window logs | 13 | 1–25 µs | Exit marker absent |
| Offscreen, including injected pressure | 33 | 2–48 µs | 14–156 µs in 29 cases, no intervening exit for 4 |

Only ten assigned copies had a recorded byte count for the partial copy.
An unpin says nothing about the completion of a GPU command or the last
owner of decoded pixels.

## Repeated zooms on one JPEG build

Use one GPUI Release executable (queued replies discarded on exit,
before taking a selected thumbnail during grid draw). On a local macOS
SSD, start a fresh process and profile for each of eight windows. Request
1200 × 720 at 60 Hz. The observed preview scale was 1. Run `zoom 1`
with the same 48 different JPEGs in the order below, sharpening off and
preview, lease and atlas traces on. No mixed workload was requested.
OS cache was uncontrolled. One-minute load at the boundaries ranged
from 2.67 to 3.83. Swap in use stayed at 2777.50 MiB. The pressure trace
recorded subscription only.

Pair adjacent windows in capture order using the
[window report](../PERF_E2E.md#选择后立即放大). Three pairs reached
30 matched operations at 0, 50 and 150 ms but only 27 at 500 ms. Add one
pair with the entire manifest. All 384 inputs reached the layer and
callback checks. No failures, dropped events, timeouts, outstanding
leases or reads. Peak RSS ranged from 1285.55 to 1325.78 MiB.

Each main group had a thumbnail first, a base at input, a new loupe
request, a Core Full hit and no reused Fit. There was no confirmed
predecode status. The 500 ms group had Full, focus and viewport ready
for every input. The other three had none ready. Focus and viewport
callback times were equal for every operation. Times are ms.
A is the first window of each pair and B the second, with identical
executable and settings. Absolute differences are taken **per pair**
before computing nearest-rank percentiles.

| Delay | Pairs | Response P50 / P95 A → B | Focus and viewport P50 / P95 A → B | P95 absolute response difference | P95 absolute viewport difference | Largest viewport difference |
|---:|---:|---|---|---:|---:|---:|
| 0 | 40 | 16.37 / 16.50 → 16.36 / 16.48 | 299.81 / 549.76 → 316.29 / 582.94 | 0.19 | 33.29 | 166.79 |
| 50 | 40 | 16.65 / 16.66 → 16.65 / 16.66 | 216.67 / 249.99 → 216.66 / 249.98 | 0.03 | 16.72 | 33.30 |
| 150 | 40 | 16.65 / 16.67 → 16.65 / 16.67 | 116.67 / 283.31 → 116.65 / 266.64 | 0.07 | 33.32 | 33.36 |
| 500 | 36 | 16.64 / 16.66 → 16.64 / 16.67 | 16.64 / 16.66 → 16.64 / 16.67 | 0.05 | 0.05 | 0.05 |

| Delay | First position | First response / viewport A → B | Slowest response A → B | Slowest viewport A → B |
|---:|---:|---|---|---|
| 0 | 9 | 16.06 / 182.73 → 16.14 / 182.82 | 16.59 → 16.49 | 566.35 → 733.12 |
| 50 | 10 | 16.65 / 166.66 → 16.64 / 166.67 | 16.68 → 16.66 | 266.64 → 250.03 |
| 150 | 11 | 16.66 / 99.98 → 16.67 / 99.99 | 16.67 → 16.67 | 283.31 → 283.31 |
| 500 | 12 | 16.60 / 16.60 → 16.64 / 16.64 | 16.66 → 16.67 | 16.66 → 16.67 |

For future matched comparisons, separate readiness before checking
latencies. Investigate a change outside this observed range and replay
the slow photos in both orders. Stop on a reproducible regression even
inside the observed range. Do not apply these observations to cold
startup, another display or a different format. The largest difference
at zero delay involved [the RX0 II preview](2026-12-30-gpui-focus.md#timing-a-fitted-jpeg-before-ui-delivery).
The separate first-photo group includes a 350.05 ms viewport. In that
window the selected thumbnail took 227.41 ms and the base interval took
312.86 ms. They overlapped, so their times cannot be added.

<details>
<summary>Short groups and complete input order</summary>

Each cell shows response / viewport for A → B, in ms. Keep positions
3 and 7 together. Other rows have distinct delay or delivery states.
Only position 1 lacked a base at input. Positions 4, 6 and 8 had Full,
focus and viewport ready. Position 36 was still waiting at 500 ms.

| Position | Pair 1 | Pair 2 | Pair 3 | Pair 4 |
|---:|---|---|---|---|
| 1 | 157.54/174.27 → 124.68/134.05 | 160.91/177.54 → 133.00/149.66 | 132.19/140.62 → 266.73/350.05 | 154.53/171.20 → 126.62/135.66 |
| 2 | 8.13/124.63 → 9.56/42.95 | 10.03/70.75 → 9.35/59.35 | 9.98/43.31 → 16.66/83.32 | 9.46/70.96 → 8.86/42.26 |
| 3 | 16.64/116.64 → 16.65/116.68 | 16.98/99.68 → 16.66/116.68 | 16.35/115.59 → 16.66/66.66 | 16.68/99.25 → 15.95/114.91 |
| 4 | 16.64/16.64 → 16.66/16.66 | 16.68/16.68 → 16.65/16.65 | 16.64/16.64 → 16.66/16.66 | 16.66/16.66 → 16.65/16.65 |
| 5 | 16.59/99.92 → 16.57/83.25 | 16.58/99.91 → 16.55/83.22 | 16.56/83.24 → 16.59/83.26 | 16.58/99.92 → 16.59/83.26 |
| 6 | 16.65/16.65 → 16.65/16.65 | 16.65/16.65 → 16.64/16.64 | 16.66/16.66 → 16.65/16.65 | 16.66/16.66 → 16.63/16.63 |
| 7 | 16.71/166.66 → 16.63/166.63 | 16.66/149.99 → 16.64/166.65 | 16.63/166.65 → 16.65/150.00 | 16.62/166.63 → 16.65/150.00 |
| 8 | 16.67/16.67 → 16.63/16.63 | 16.64/16.64 → 16.62/16.62 | 16.64/16.64 → 16.69/16.69 | 16.64/16.64 → 16.63/16.63 |
| 36 | 16.67/83.31 → 16.65/49.97 | 16.65/49.97 → 16.64/49.96 | 16.65/49.97 → 16.65/49.97 | 16.66/49.98 → 16.65/33.34 |

Replay inputs under `tests/fixtures/cameras/`, in order

```text
panasonic_dc_gf10.JPG panasonic_lumix_gh5s.JPG wiki114054473.JPG
canon_powershot_zoom.JPG powershot_pick.JPG sony_fx3.JPG
sony_ilce_7sm3.JPG sony_zv_e1.JPG panasonic_dc_gh7.JPG
canon_rec.JPG nikon_coolpix_w150.JPG panasonic_fz80d.JPG
wiki81652598.JPG panasonic_dc_gf90.JPG panasonic_lumix_dc_gx800.JPG
sony_rx0.JPG sony_rx0_ii.JPG panasonic_gf9.JPG
panasonic_lumix_gx880.JPG DSCF1025.JPG fujifilm_finepix_xp120.JPG
fujifilm_finepix_xp130.JPG fujifilm_finepix_xp140.JPG nikon_coolpix_a1000.JPG
nikon_coolpix_b600.JPG nikon_coolpix_p1100.JPG nikon_coolpix_p950.JPG
nikon_coolpix_w300.JPG nikon_p1000.JPG ricoh_wg_50.JPG
ricoh_wg_80.JPG fujifilm_x_a20.JPG panasonic_lumix_lx100_ii.JPG
lumix_tz300.JPG canon_eos_3000d.JPG canon_eos_4000d_native.JPG
canon_rebel_t100.JPG panasonic_dc_g95.JPG panasonic_g100d.JPG
panasonic_lumix_dc_tz90.JPG wiki194807752.JPG panasonic_fz82d.JPG
panasonic_fz83.JPG sony_cyber_shot_hx99.JPG wiki106352086.JPG
canon_ixus_185.JPG canon_ixus_190.JPG canon_powershot_sx430_is.JPG
```

</details>
