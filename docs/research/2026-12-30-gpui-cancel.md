# GPUI switching away from a photo

Measured on an M1 Mac on 2026-12-30, starting from `c8a8b25a`. Each
regression below uses isolated state. The lock tests hold a particular
operation open to check ownership. Their synchronization deadlines are
independent of the release replay timings.

## Staging a large TIFF

A D850 TIFF Full needs 158,836,224 bytes for the mapping and streaming
PNG encoder. A Z6 TIFF preview can request 178,542,512 bytes. Together
they exceed the existing 256 MiB conversion budget even with a free slot.

The test `blocked_neighbor_staging_leaves_the_tiff_preview_budget_free`
holds the disk cache lock until the background D850 output file exists.
It cancels that request while the staging lease is still blocked and
permits exactly one foreground admission attempt for the Z6. On the
baseline this attempt failed. It succeeded after moving lease acquisition
ahead of conversion admission. The matching RAW sensor test passed on
both builds. The worker exited without decoding and left no staging file
or lease after unlock.

Retain the change. Reject cancellation and excessive reservations before
staging. Hold the original priority and byte charge from opening the
revision through the last compressed row. Release the mapping and permit
before publishing the staged artifact. Source validation, staging leases,
cache generations, EXIF orientation and embedded color still apply.
This removes contention during cache work. A running conversion still
occupies capacity until it returns.

## Leaving a queued HIF thumbnail

The Sony embedded-thumbnail path serializes readers of the same file.
A second disk lookup runs inside the source lock. Holding the cache lock
through cancellation exposed a wasted inspection on both an empty HIF
and a copy of the Sony DSC00449.HIF. The source timer started even after
the request lost its last consumer.

Check the token after a second miss and again when inspection returns,
including its error path. Both tests now leave the timer unset, the lock
available and the cache empty. A new request for the real file decoded
the thumbnail and the next hit reused it without another inspection.
The 160 px thumbnail and preview still share their artifact. An inspection
already in progress remains synchronous.

## Unread HEIF tiles

The GPUI consumer takes each tile once. Record the access mode on the
current session before the first backend attempt. On cancellation of a
matching single-reader session, move the tile map out of the lock and
drop unread JPEG, RGBA and shared-frame entries. Preserve a tile already
taken by the consumer. A shared protocol session still permits repeat
reads. A stale cancellation cannot retire a newer session.

With Sony DSC00449.HIF, sharpening off, the test took one tile and
cancelled from the completion callback. The service still held
129,916,928 bytes of unread tile payloads after cancellation on the
baseline. With the fix it went from 129,916,928 bytes to zero. These
counts exclude in-flight copies, the decoder cache and GPU allocations.
The weak-reference test covers both access modes, cancellation before
completion and an attempted late publication.

## Cancelling a delayed HEIF write

After all tiles are published, an uninterrupted selection may still
produce a reusable full-size artifact. Previously Core asked for another
display projection after every successful tile stream, even if the user
had already left during the one-second dwell. That lookup could revisit
a network source and block a Full worker on the cache lock.

Hold the cache lock after Complete on a fresh Sony HIF, cancel and
observe the Full job in the queue. The old worker was still active at
1,001.4 ms. Returning the optional path from the persistence step let it
leave within 1.57 ms while the lock remained held. A busy queue snapshot
does not count as an exit. Only a successful cache operation supplies a
path to pruning. The next independent display request still checks the
source revision and obtains a lease. Both a sharpened Metal display hit
and the shared-reader reuse test passed.

### Storage replay

Use a fresh profile for every Release `--perf-rapid --offscreen` run
with `OXY_GPUI_SLOW_TOUR=1`, the atlas on, sharpening off, preview
and lease tracing on. Visit three HIF files at 500 ms each, then zoom
the same local Z50 JPEG immediately. Use either the SMB originals or
byte-verified APFS copies (37,937,152 bytes in total). The copy warmed
the source. OS and server caches remained uncontrolled. Compare the
same build changes through tile reclamation and video redraw suppression
(B) with the additional cache-path return (C). Pair orders on SSD were
BC, CB, BC and on SMB were CB, BC, CB.

Every cancellation followed HEIF Complete. The three values per row
measure cancellation to removal of the corresponding Full job in µs.
The final JPEG was predecoded on all 12 runs. Its focus and viewport
proxies coincided. Neither was ready at input. Times are offscreen
proxies in ms. Peak footprint is for the entire process.

| Source | Run | HIF tails, µs | JPEG response | JPEG focus and viewport | Peak MiB |
|---|---|---|---:|---:|---:|
| SSD | B1 | 642, 644, 1194 | 27.93 | 89.09 | 1241 |
| SSD | C1 | 22, 28, 40 | 26.86 | 77.66 | 1240 |
| SSD | C2 | 22, 26, 38 | 29.20 | 69.56 | 1226 |
| SSD | B2 | 579, 754, 545 | 24.00 | 49.38 | 1229 |
| SSD | B3 | 645, 746, 1182 | 27.32 | 88.89 | 1229 |
| SSD | C3 | 22, 26, 40 | 29.41 | 80.12 | 1229 |
| SMB | C1 | 13, 37, 31 | 24.76 | 46.03 | 1222 |
| SMB | B1 | 3374, 2649, 1382 | 24.53 | 66.56 | 1151 |
| SMB | B2 | 461, 2594, 1451 | 20.79 | 62.40 | 1206 |
| SMB | C2 | 33, 49, 35 | 23.96 | 43.80 | 1185 |
| SMB | C3 | 15, 38, 21 | 22.51 | 59.31 | 1141 |
| SMB | B3 | 551, 1288, 1209 | 24.93 | 48.28 | 1152 |

For nine cancellations per version per volume, median exit time fell
from 645 to 26 µs on SSD and from 1,382 to 33 µs on SMB. All 12 runs
closed with zero UI and read leases, dropped events or open jobs.
Keep the change for worker availability. The JPEG response increased
in two of three pairs on each volume and viewport order reversed in
one pair on each volume. Three zooms per group cannot establish a
latency or memory improvement. The Mac was locked. No external physical
drive was attached.

## Thumbnails behind a standalone player

The GPUI test `standalone_video_retains_thumbnails_without_redrawing_the_hidden_grid`
delivers four asynchronous replies on separate frames. The first two
belong to the selection outside the saved range and an item inside it.
They caused two extra viewer notifications under standalone playback.
With the visibility check both replies still release their slots and
retain the photos, with zero extra redraw requests. Escape refreshes
once with the saved base. The next visible reply and the gallery
filmstrip reply each refresh once. Continue pumping work and handling
summaries on the existing paths.

The Metal quality run included the playback fixture, the native loupe
and all 40 edge comparisons. The frame comparisons reported no mismatched
pixels. The first invocation stopped before rendering because the
snapshot output directory did not exist. Creating the empty output
directory allowed the same check to finish in 9.75 s.

## Packing the Z6 Full

Six alternating pairs of local GPUI zooms showed a slower Z6 viewport
in the first candidate (C). The median rose from 190.60 to 211.08 ms.
The input arrived earlier on some runs and the display pipeline still
expanded all 24,337,152 samples into RGBA before sending any tile.
The Z6 artifact has no ICC profile. GPUI can expand RGB to opaque BGRA
directly during tile creation using the existing native tile operation.

For the candidate with this additional change (D), the Z6 decoder held
73,011,456 bytes instead of 97,348,608. The same 26,960,927 input bytes
and the original admission limits still apply. The tagged D850 retained
181,764,096 RGBA bytes. Every Z6 tile, including the edges, matched the
whole-image reference byte for byte. The Sigma JPEG control also matched.
Small frames, fit, crops, alpha, ICC and orientation stay on their previous
paths.

Over four complete pairs the Z6 decode median fell from 101.54 to
97.03 ms and the viewport median from 209.05 to 197.77 ms. Whole-process
peak medians were 1,415.5 and 1,414 MiB. D850 focus was slower in three
of the four pairs. A fifth D run failed the lease check on exit. Stop
the replay there and keep its timings separate until the cancellation
path is fixed.

## Rejecting the D850 interim

D5 completed all four zooms but closed with one UI lease and zero read
leases. The first neighbor job was cancelled at 309,052 µs. At 309,236 µs
it registered a new descriptor, returned at 309,361 µs and was rejected
at 309,366 µs with zero subscribers. The trace had no release for this
serial. The failure preceded selection of the Z6.

Seed only the D850 thumbnail in an empty cache. Two Full requests each
receive a persisted embedded interim with a separate resource ID.
Cancel before accepting one of them. The regression
`cancelled_tiff_full_releases_only_the_unpublished_interim` reproduced
the retained lease. The new guard handles embedded TIFF and RAW results
in the same way. A losing projection ends only its own initial grace.
The second ID survives. Separate tests cover renewed and shared IDs,
active reads, the winning projection, pending writes, and direct handoff
when persistence was skipped.

### Release decisions

With the lease fix (E), all six new sessions and their six paired controls
exited with zero UI and read leases and no lost events. The Nikon Z6
decode median was 102.13 ms on the paired baseline and 97.14 ms on E.
The viewport medians were 201.86 and 189.48 ms. The D850 median fell
from 990.86 to 984.84 ms, but the first E run took 1,754.00 ms. Its
interim return to Full read took 1,007.63 ms, compared with 267.67 ms
on E2. The extra wait occurred before the GPUI PNG decode. It did not
repeat in the five subsequent sessions, including the reverse order.
The trace cannot attribute that interval to a particular I/O operation.

JPEG response improved on five pairs. JPEG viewport time increased in
four of six pairs, with medians of 196.88 and 204.23 ms. The preceding
four pairs on D split evenly. The HIF viewport median fell from 326.34
to 321.14 ms. Process peak medians were 1,414 and 1,411 MiB. Retain
the smaller pixel buffer, admission and cancellation changes. The
small groups, differing actual input times and D850 outlier leave the
window and tail-latency checks open.

### Mixed camera samples

Use Release `--perf-zoom --offscreen` with a fresh profile each time,
atlas and lease tracing enabled, HIF sharpening off and local camera
fixtures on warm APFS. A is `c8a8b25a`. C adds the TIFF staging and
HIF work described above plus standalone video notification suppression.
D adds packed PNG tiles. E adds the TIFF lease fix. Pair orders were
AC, CA, AC, CA, AC, CA, then DA, AD, DA, AD and the incomplete D5,
then EA, AE, EA, AE, EA, AE.

Each cell reports response, focus and viewport in ms from the zoom
input for Z50 JPEG, D850 TIFF, Z6 TIFF and DSC_0090.HIF in that order.
The column suffix is the requested delay in ms. Z6 decode is measured
from FullDecodeStarted to FullPixelsReady in ms. Peak is process
footprint in MiB. The failed exit is listed and excluded from the
paired summaries.

#### Comparison with C

| Run | JPEG 0 | D850 50 | Z6 150 | HIF 500 | Z6 decode | Peak |
|---|---|---|---|---|---:|---:|
| A1 | 30.26/196.12/196.12 | 26.87/977.18/998.45 | 23.12/189.28/189.28 | 20.13/310.36/310.36 | 100.34 | 1412 |
| A2 | 33.46/216.14/216.14 | 14.89/936.78/958.43 | 22.83/196.56/196.56 | 19.35/315.90/315.90 | 104.34 | 1412 |
| A3 | 39.25/193.17/193.17 | 21.36/973.00/991.19 | 23.17/194.71/194.71 | 20.94/349.24/349.24 | 100.74 | 1413 |
| A4 | 29.17/193.29/193.29 | 17.89/966.52/985.45 | 23.12/186.51/186.51 | 17.94/337.73/337.73 | 100.42 | 1414 |
| A5 | 33.21/199.90/199.90 | 17.92/938.23/963.25 | 23.28/191.92/191.92 | 20.66/303.09/303.09 | 102.72 | 1408 |
| A6 | 39.42/193.23/193.23 | 27.24/962.33/983.90 | 23.22/188.42/188.42 | 19.52/325.10/325.10 | 101.54 | 1413 |
| C1 | 38.34/191.90/191.90 | 26.93/963.27/963.27 | 23.39/212.57/212.57 | 24.76/314.47/314.47 | 102.51 | 1418 |
| C2 | 38.42/218.29/218.29 | 21.63/993.16/1014.21 | 23.24/192.78/192.78 | 19.19/314.58/314.58 | 110.67 | 1413 |
| C3 | 36.97/200.86/200.86 | 26.18/955.23/955.23 | 22.86/231.09/231.09 | 20.55/313.58/313.58 | 104.19 | 1411 |
| C4 | 31.35/197.01/197.01 | 18.11/925.95/925.95 | 23.60/221.86/221.86 | 20.46/318.04/318.04 | 101.56 | 1414 |
| C5 | 37.49/200.91/200.91 | 18.03/962.96/962.96 | 18.14/186.47/186.47 | 19.70/330.07/330.07 | 101.48 | 1420 |
| C6 | 40.67/236.90/236.90 | 17.55/953.17/974.32 | 22.76/209.59/209.59 | 21.76/304.04/304.04 | 107.18 | 1415 |

#### Comparison with D

| Run | JPEG 0 | D850 50 | Z6 150 | HIF 500 | Z6 decode | Peak |
|---|---|---|---|---|---:|---:|
| A7 | 29.18/194.01/194.01 | 18.11/949.18/985.29 | 26.65/209.87/209.87 | 17.32/324.45/324.45 | 101.59 | 1415 |
| A8 | 30.55/185.56/185.56 | 18.12/924.91/942.40 | 22.99/208.23/208.23 | 19.29/340.44/340.44 | 104.84 | 1409 |
| A9 | 29.00/189.19/189.19 | 26.92/952.32/972.90 | 23.10/191.76/191.76 | 19.48/330.02/330.02 | 100.93 | 1416 |
| A10 | 29.87/192.56/192.56 | 26.66/955.12/976.30 | 23.24/231.93/231.93 | 17.06/328.41/328.41 | 101.48 | 1419 |
| D1 | 32.07/192.84/192.84 | 27.59/964.09/981.12 | 23.20/187.97/187.97 | 20.12/299.66/299.66 | 97.89 | 1410 |
| D2 | 30.22/190.12/190.12 | 26.29/982.32/1003.56 | 23.15/213.26/213.26 | 19.92/338.45/338.45 | 97.22 | 1415 |
| D3 | 28.38/190.34/190.34 | 26.50/969.10/969.10 | 19.07/188.77/188.77 | 19.69/322.88/322.88 | 96.84 | 1424 |
| D4 | 29.50/188.51/188.51 | 17.97/938.16/959.57 | 23.26/206.77/206.77 | 24.95/323.59/323.59 | 95.58 | 1413 |
| D5 failed | 80.06/255.40/255.40 | 25.13/952.09/969.81 | 23.18/183.60/183.60 | 17.21/306.64/306.64 | 96.17 | 1412 |

#### Comparison with E

| Run | JPEG 0 | D850 50 | Z6 150 | HIF 500 | Z6 decode | Peak |
|---|---|---|---|---|---:|---:|
| A11 | 97.44/206.53/206.53 | 27.03/980.35/997.36 | 22.84/193.54/193.54 | 20.57/319.31/319.31 | 101.34 | 1416 |
| A12 | 40.44/197.46/197.46 | 27.12/1022.64/1043.70 | 23.39/169.82/169.82 | 19.28/332.00/332.00 | 104.48 | 1414 |
| A13 | 36.81/194.29/194.29 | 27.05/973.79/994.73 | 22.40/212.49/212.49 | 19.43/340.61/340.61 | 102.92 | 1414 |
| A14 | 31.84/209.98/209.98 | 26.89/965.37/986.99 | 16.80/185.86/185.86 | 20.76/326.67/326.67 | 100.86 | 1413 |
| A15 | 29.53/193.65/193.65 | 26.92/947.02/965.45 | 23.17/210.17/210.17 | 16.44/325.30/325.30 | 100.80 | 1416 |
| A16 | 37.18/196.29/196.29 | 27.08/962.26/962.26 | 20.92/217.72/217.72 | 20.71/326.00/326.00 | 129.87 | 1409 |
| E1 | 39.11/208.09/208.09 | 26.57/1732.84/1754.00 | 23.01/192.30/192.30 | 16.34/310.98/310.98 | 97.91 | 1410 |
| E2 | 30.42/200.67/200.67 | 26.75/989.90/1009.70 | 23.28/183.35/183.35 | 16.65/326.35/326.35 | 99.15 | 1414 |
| E3 | 30.08/195.78/195.78 | 26.88/948.75/970.31 | 19.70/182.67/182.67 | 18.64/323.86/323.86 | 96.94 | 1412 |
| E4 | 32.87/209.03/209.03 | 26.47/969.41/990.78 | 23.17/194.67/194.67 | 19.94/321.35/321.35 | 96.65 | 1415 |
| E5 | 29.08/207.79/207.79 | 14.54/938.51/938.51 | 23.35/225.25/225.25 | 19.81/311.15/311.15 | 96.65 | 1410 |
| E6 | 29.33/190.47/190.47 | 18.24/957.60/978.90 | 23.00/186.65/186.65 | 18.93/320.93/320.93 | 97.34 | 1409 |

### Camera and UI checks

Run `tests/cameras/check.py --full --enforce-budgets` on the four
pinned fixtures with packed RGB enabled (D). Both TIFFs, the HIF and the
JPEG passed. Preview times stayed within 800 ms on first open and 150 ms
on repeat. The camera service timings below include its own processing
and validation. Full MAE is the largest channel error averaged over the
reference sample for that channel.

| Camera | First preview ms | Repeat preview ms | First Full ms | Full MAE | Metal MAE |
|---|---:|---:|---:|---:|---:|
| Nikon Z6 TIFF | 53.87 | 0.85 | 299.22 | 0.062 | 0 |
| Nikon D850 TIFF | 86.54 | 0.82 | 953.42 | 0.021 | 0 |
| DSC_0090.HIF | 394.63 | 4.73 | 925.81 | 0.272 | 0 |
| Nikon Z50 JPEG | 181.39 | 4.47 | 166.56 | 0.193 | 0.023 |

On E the final Metal run passed again with the video fixture and zero
mismatched pixels on all 40 edge comparisons. The checked native loupe
snapshot also matched the preceding one byte for byte. This test took
10.50 s. The WebView smoke run covered HEIF tiles, filmstrip preloading
and lease handling (45 checks across three files in 1.28 s). No timing
claim here extends to a physical display, a different volume class,
Windows or WebView.

## Centering a TIFF upgrade

Once the pixels were ready, the D850 still took around 100 ms to
show the center. GPUI already records the most recent unambiguous
centered 100% view for a RAW interim. Share that selection-scoped hint
with TIFF. Draws use a nonblocking lock. A return to fit or a pan
clears the target. A worker that upgraded an interim reads it once
before the first tile, after learning the actual upright dimensions.
Direct hits, ongoing streams and HEIF sessions retain their order. No
extra decode, queue slot or tile copy is needed. HSP uses the TIFF
asset kind but its exact Full request disallows an interim.

Repeat the local four-photo sequence above. E is the version through
`6ddf91c5` and F adds the GPUI hint. Use EF, FE, EF, FE, EF, FE.
The second three pairs reverse the first set because the last HIF
took longer in two early pairs. It was faster on F in each of the
three reversals. No Full was ready at input. Each TIFF in F sent the
focus group first. All 12 sessions closed without outstanding leases,
reads, jobs or dropped events.

| Median in ms | D850 E | D850 F | Z6 E | Z6 F |
|---|---:|---:|---:|---:|
| Input to response | 26.91 | 22.27 | 22.87 | 23.22 |
| Input to focus | 978.97 | 905.04 | 206.60 | 164.77 |
| Input to viewport | 992.91 | 905.04 | 206.61 | 164.78 |
| Pixels ready to focus | 92.32 | 17.88 | 60.41 | 16.14 |
| Pixels ready to viewport | 110.96 | 17.89 | 60.42 | 16.15 |
| Pixels ready to Full merge | 170.24 | 183.77 | 70.42 | 75.31 |
| Selection to Full merge | 1118.67 | 1124.58 | 385.10 | 392.55 |

Keep the change for earlier visible detail. Both TIFF viewports were
ready sooner in every pair. All-tile delivery took longer. The JPEG
response median rose from 30.78 to 36.43 ms, with a slow first F
response of 56.13 ms before either TIFF had been selected. The JPEG
viewport median went from 196.38 to 194.60 ms. The last HIF viewport
median went from 336.21 to 311.55 ms. Peak process footprint medians
were 1,413 and 1,414.5 MiB. These small samples leave the physical
window, first-response noise and tail latency open.

The first four timing columns below have the same order and units as
the preceding camera tables. The next two give focus, viewport and
Full merge from FullPixelsReady. Values use the individual trace
timestamps before rounding, so printed probe times can differ by
0.01 ms. Peak is in MiB.

| Run | JPEG 0 | D850 50 | Z6 150 | HIF 500 | D850 after decode | Z6 after decode | Peak |
|---|---|---|---|---|---|---|---:|
| E7 | 32.52/184.44/184.45 | 17.87/969.66/990.63 | 22.50/204.79/204.79 | 26.14/341.00/341.01 | 93.92/114.89/176.38 | 51.22/51.23/66.93 | 1410 |
| E8 | 28.44/207.15/207.16 | 27.06/983.08/1005.02 | 20.26/207.58/207.58 | 19.77/324.43/324.44 | 86.88/108.82/170.08 | 36.70/36.70/46.30 | 1416 |
| E9 | 37.43/196.16/196.16 | 27.07/987.59/1005.59 | 23.40/234.25/234.25 | 18.75/340.96/340.97 | 96.23/114.22/172.26 | 70.99/71.00/86.29 | 1410 |
| E10 | 28.36/199.69/199.71 | 15.69/957.30/979.62 | 23.10/198.08/198.09 | 23.48/331.44/331.45 | 90.78/113.10/170.39 | 58.25/58.25/73.90 | 1421 |
| E11 | 37.40/193.55/193.55 | 27.13/984.14/984.15 | 23.09/205.62/205.63 | 21.26/420.43/420.45 | 93.85/93.86/144.32 | 62.58/62.59/78.02 | 1415 |
| E12 | 29.05/196.58/196.60 | 26.76/974.87/995.19 | 22.64/209.40/209.41 | 20.89/306.98/306.99 | 85.40/105.72/167.94 | 69.10/69.11/64.92 | 1411 |
| F7 | 56.13/213.34/213.35 | 22.02/934.64/934.65 | 23.25/161.45/161.45 | 19.15/360.25/360.26 | 31.11/31.12/208.83 | 11.66/11.66/68.67 | 1413 |
| F8 | 28.09/192.64/192.65 | 17.99/880.40/880.41 | 23.41/167.12/167.13 | 16.61/363.20/363.21 | 13.47/13.48/178.96 | 29.13/29.14/89.68 | 1414 |
| F9 | 37.89/193.58/193.58 | 27.22/954.95/954.96 | 23.13/165.18/165.18 | 20.38/306.24/306.24 | 26.80/26.81/199.94 | 14.37/14.38/71.30 | 1420 |
| F10 | 30.43/198.82/198.86 | 14.09/869.55/869.56 | 23.35/164.37/164.37 | 17.45/315.15/315.16 | 12.52/12.53/187.74 | 17.91/17.92/79.31 | 1415 |
| F11 | 36.42/194.57/194.59 | 26.97/906.25/906.25 | 22.87/185.50/185.50 | 19.21/307.94/307.94 | 18.06/18.07/172.32 | 24.47/24.48/86.10 | 1415 |
| F12 | 36.44/194.62/194.62 | 22.53/903.83/903.83 | 23.19/162.13/162.14 | 19.07/304.02/304.03 | 17.70/17.71/179.80 | 13.82/13.83/68.35 | 1413 |

The real tile comparison checked every BGRA byte at its original
coordinates across the first upgrade and a cached open for both TIFFs
and 2043.ARW. LibRaw handled the RAW after both Apple backends failed.
All seven focused checks passed. Both Clippy configurations, formatting
and the 236 enabled GPUI binary tests passed. The 273-test daily run
took 2.10 s with a warm build. The final video and Metal pass took
10.16 s, with no mismatches in the 40 edge comparisons.

## Waiting to write a sharpened frame

Starting at `fec295d6`, cancel after assembling a 32 × 16 display
image but before taking the shared ImageIO writer. Inspect staging
on the next cancellation check. Both runs discarded the final artifact.
The old writer had already encoded 777 bytes. The cancellable writer
left zero bytes and an empty staging directory. The native handoff test
also cancels between checking the flag and receiving a free writer.

The shared Metal frame and the fallback assembled from tiles both pass
the existing cancellation condition. Waiting uses the shared lock's
25 ms cancellation check. An RGB conversion checks again before
encoding. An ImageIO call that has already started still holds the
writer until it returns. Unsharpened cache work keeps its previous
reuse policy.

The sandbox run missed the Metal-only display path. All 12 media
checks and the HSP join regression passed on the same Mac with Metal.
Three real HIF files delivered sharpening-enabled detail through the
GPUI Release replay. The synthetic cancellation check isolates the
handoff, which the camera run cannot force.

## Hidden manual scan progress

The ordinary photo viewer used to refresh input settings and request
another draw on every manual tag scan progress message. Core already
owns those counters. Keep a single pending wake and read current
status when settings or the tag catalog is open. A scan-only wake
leaves the existing batch untouched. Input settings changes set a
pending batch even when no values travel in that event.

With isolated Core events and the GPUI observer on a single photo,
one progress update generated one notification at `fec295d6` and
zero after this change. Opening settings or the catalog still produced
one each. A scan mixed with a changed directory marked the photo
dirty and notified once. A configuration change alone and one mixed
with progress each notified once. This measures redraw requests.
Physical frame rate was unavailable on the locked console.

## When the tile store is empty

Request withdrawal, producer cancellation and the last tile leaving
the native store use separate events in the same Core clock. The
withdrawal result reflects the queue update after unlocking. A false
result may still retain an early cancellation. A true result may
remove just one subscriber of a continuing job.

Tracing binds a generated session number and generation to the Core
request. With single-reader access the store reports once after both
publication completion and final removal, or after discarding unread
entries on cancellation. If cancellation happens from a publication
callback, defer the report until that callback releases its lock.
Shared access keeps entries after cancellation. Replacement and
service destruction release them. A snapshot can precede destruction
and must then leave the endpoint unknown. The consumer, cache writer
and GPU may hold their own references.

Replay DSC01419.HIF, DSC_0090.HIF, 7M405992.HIF and nikon_z50.JPG with
sharpening, atlas, preview and lease traces enabled. Run Release GPUI
offscreen once in rapid mode and once zooming every image. Both fresh
processes drained with zero leases, reads, open jobs and dropped rows.
All six HEIF sessions matched once. Times below are milliseconds from
the native request except the last column, measured from cancellation.
All six withdrawal operations changed the queue state. All reported
zero unread entries discarded.

| Mode | Photo | Store outcome | Store release | Token cancelled | Withdrawal processed | Remaining worker time |
| --- | --- | --- | ---: | ---: | ---: | ---: |
| Rapid | Sony 7CR | cancelled | 85.990 | 85.958 | 85.972 | 123.093 |
| Rapid | Nikon Z8 | cancelled | 87.290 | 87.257 | 87.261 | 115.813 |
| Rapid | 7M405992 | cancelled | 89.529 | 89.491 | 89.495 | 52.085 |
| Zoom | Sony 7CR | taken | 590.202 | 614.337 | 614.346 | 0.024 |
| Zoom | Nikon Z8 | taken | 965.750 | 990.275 | 990.286 | 0.032 |
| Zoom | 7M405992 | taken | 320.476 | 347.356 | 347.366 | 0.029 |

The WebView smoke check ran 45 tests and reprocessed 40 archived visits.
In the five-photo zoom replay the last HEIF producer was cancelled
469.906 ms from request and returned 8.178 ms later. Older logs have
no store events. They cannot establish a release. All 114 report tests
passed, including negative cases for duplicated identifiers, missing
stages and conflicting generations. No new WebView window was timed.
