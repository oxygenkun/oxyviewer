# Returning to a RAW during development in GPUI

M1 Mac mini, 16 GiB, local APFS, 60 Hz display. Use a new application
profile for every Release window with preview and lease tracing. The OS
cache was uncontrolled. Times use GPUI callbacks. The starting point was
`b244ff77`, binary SHA-256 prefix `7e4751dcdcf71df1` (A). The combined
build `eae2f2e698a841cb` (C) includes the RAW change, direct TIFF packing
and fewer duplicate metadata notifications. There is no TIFF in the RAW
sequence.

## A foreground request returning to the same RAW

The first selection of Sony 2043.ARW displays the 1616 × 1080 camera JPEG
while Apple Core Image develops the 7952 × 5304 Full. After switching to
a JPEG and back, an earlier foreground call could still be running when
a new foreground request registered for the exact same work. The old
selection correctly returned cancellation but discarded its private JPEG.
In the first run the two sensor entries were 307.306 and 1641.089 ms on
the process clock. The first worker ended at 1640.083 ms.

Target one native development on that overlap. Keep the foreground
request's own source validation, publication and lease, plus the
[existing handoff from a neighbor](2026-12-29-native-browse.md#selecting-a-raw-during-development).
Allow a foreground producer only for terminal native detail from
the RAW sensor. The live receiver must match the entire request, root
and generation. A late return after the output has been dropped can
still need a new development. No new retention or queue delay.

Before the change the new isolated handoff and the real-camera check
both missed job 19. After it the selected token recorded that job with
no sensor entry of its own. The test requires the earlier request to
return cancellation, validates the new lease, waits for persistence and
checks the original file revision. Five release tests including ordinary
neighbor transfer, rejected waiters and HSP took 3.45 s after compilation.

## Three pairs at 100 percent

Run `gpui-perf.mjs rapid 1` with 2043.ARW three times, nikon_z50.JPG,
then 2043.ARW. The first two repeats click the current selection again,
giving the first development time to start. The final return requests
100% immediately. The first repeat took 111.8–213.2 ms. The other three
intervals took 83.0–92.9 ms. Every final input had a base and lacked
Full, focus and viewport detail. Every run had a thumbnail as its first
layer. The returning preview callback took 49.98–50.01 ms, within the
[150 ms warm budget](../PERFORMANCE.md). First visits in these runs
took 141.14–334.80 ms.

Keep the first two repeats of A separate. Both reused the fitted preview.
Run the comparisons in A/C, C/A, A/C order. All latency columns are ms
from the final zoom input, except the old worker tail which starts at
cancellation. CPU is user plus kernel seconds. RSS is peak MiB.

| Run | Fit hit | Sensor calls | Tail | Response | Focus | Viewport | CPU | Wall s | RSS |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| First A | Yes | 2 | 1158.81 | 16.54 | 2320.16 | 2320.17 | 2.24 | 3.05 | 727 |
| Repeat A | Yes | 2 | 1257.93 | 16.54 | 2433.31 | 2433.32 | 2.55 | 3.66 | 769 |
| A2 | No | 2 | 891.17 | 16.54 | 1916.61 | 1916.63 | 2.01 | 2.71 | 782 |
| C2 | No | 1 | 895.98 | 16.54 | 1133.23 | 1133.25 | 1.48 | 2.73 | 842 |
| C3 | No | 1 | 789.71 | 16.53 | 1016.56 | 1016.58 | 1.38 | 1.74 | 814 |
| A3 | No | 2 | 768.89 | 16.54 | 1683.28 | 1683.30 | 1.84 | 2.40 | 814 |
| A4 | No | 2 | 782.48 | 16.52 | 1699.93 | 1699.94 | 1.87 | 2.42 | 814 |
| C4 | Yes | 1 | 772.20 | 16.50 | 983.22 | 983.24 | 1.38 | 1.68 | 817 |

All C returns linked the second Full to the first selection's job 22
and went through one native development. The first two pairs saved
783.38 and 666.72 ms to viewport at matching Fit states. Keep the last
pair separate because only C reused Fit. C2 had higher RSS and slightly
longer process time. The earlier call continued to hold its permit
until return. This change avoids repeating that work and does not
accelerate the initial sensor decode.

All eight exit traces had zero drops, reads, leases and active conversion
reservations. Keep the handoff for the reproduced duplicate work.
One camera, two same-state pairs and one mixed-state pair are insufficient
to qualify the broader zoom latency distribution.

## Camera guard

The Metal quality run passed on build `a8aaaa1bf3a47062` with the
quality feature enabled. The three pinned Full checks covered D850,
Z6 and 2043.ARW. The RAW still failed the independent color threshold.
Its channel errors 3.06/3.11/4.95 reproduce the
[earlier result](2026-12-29-gpui-handoff.md#leases-during-a-raw-upgrade)
against a 3/255 limit. This separate fresh-profile run checks the
ordinary 48-tile sensor delivery. The timing probes do not measure
camera color.

## Packing a Nikon strip during its first pass

Compare A and `a35a37886914759c` (B, TIFF change alone). Each input row
is packed directly into the final BGRA tile. For the D850, Little CMS
transforms BGRA in place with the same profile and chunk size. For the
Z6 there is no profile. Both paths avoid swapping channels across every
tile after conversion. Keep the same source checks, cancellation points,
conversion permits, temporary capacity and delivery order.

The release test compared all 69,778,176 pixels with the PNG path, using
54 and 24 rectangular tiles. Both images matched exactly. In the quality
build GPUI uses 54 and 30 tiles with the [centered Z6 rows](2026-12-30-gpui-neighbors.md#centering-a-z6-strip-band).
The two Full checks passed. Metal and CPU agreed in the 512 × 384 sample
of each photo. Highest Full channel errors against the camera suite
were 0.022 and 0.062.

Run `gpui-perf.mjs zoom 1` on nikon_z50.JPG followed by three pairs
of nikon_d850.tif and nikon_z_6.tif. Consecutive visits to each TIFF
use different input delays. Target a shorter strip worker lifetime.
Check visible response, viewport and Full readiness independently.
Worker times include any waits for a consumer. Visit times are ms,
process times are seconds. Report two repeats of A first.

| Run | D850 workers | Z6 workers | TIFF Full ready on input | CPU | Wall | Peak RSS MiB |
| --- | --- | --- | ---: | ---: | ---: | ---: |
| First A | 1368 / 449 / 437 | 559 / 25 / 25 | 2/6 | 2.79 | 4.92 | 823 |
| Repeat A | 464 / 459 / 456 | 34 / 27 / 34 | 3/6 | 2.90 | 2.60 | 838 |
| A1 | 477 / 532 / 494 | 30 / 29 / 32 | 2/6 | 2.94 | 2.64 | 785 |
| B1 | 378 / 378 / 387 | 31 / 15 / 31 | 3/6 | 2.59 | 3.42 | 834 |
| B2 | 405 / 365 / 352 | 18 / 20 / 17 | 3/6 | 2.52 | 2.38 | 859 |
| A2 | 469 / 518 / 457 | 35 / 27 / 28 | 2/6 | 2.83 | 2.63 | 811 |

D850 worker time fell on all six paired visits. Z6 had one slower
visit. Both B processes had higher peak RSS. B1 took longer overall.
Do not infer total memory savings. The slowest first worker on A
took 163 ms to send its first D850 tile. This is consistent with high
first-access variation in the [previous mixed sequence](2026-12-30-gpui-admission.md#normal-operation-in-a-60-hz-window).
The old D850 outlier there waited 0.021 ms in the queue, spent
178.73 ms to first send and another 179.50 ms to the focus send.
The Sony RAW in the same sequence spent 1468 ms in the Core worker
against 906–1149 ms in the other seven. Reading the developed JPEG
took 3.80 ms and decoding it took 314.50 ms. The cause of the first
access delays remains unknown.

TIFF viewport times in selection order were 50/15/17/28/45/17 ms
for A1 and 33/17/17/32/33/17 for B1. For B2 then A2 they were
28/17/17/32/33/17 and 33/17/33/66/33/33. Keep the packing change for
the verified pass reduction. There are too few visits for release
percentiles. In a separate D850 and Z6 `pan-step` pair, all eight pan
and return callbacks took 16.62–16.71 ms. B already had the Z6 viewport
ready on zoom input. A did not.

## A selected photo receiving the same metadata twice

The worker puts a Ready projection in the batch inbox and can also
send it directly to the selected photo. The existing grid test drains
the inbox first. In a zoomed loupe, deliver the selected callback
first, then process the batch in a separate GPUI update. Target one
observer notification for a new rating of five.

The selected callback changes the rating and still wakes the view
immediately. An identical batch now leaves the observer count at four
after the fourth wake. A failure and recovery each wake once. An older
failure does nothing. A configuration change or visible scan progress
merged with an identical projection still wakes the view. If both paths
have new visible information, each can still notify. A scan counter
is read on draw when its panel is open, so that case conservatively
keeps its wake.

The four [focused checks](../PERF_E2E.md#网格与胶片栏快速检查)
with the quality feature took 0.14 s after compilation. They cover
grid delivery, the selected callback, visible scan controls and
standalone playback. This counts requests to redraw. The render
thread can coalesce them further.

## Joining a developed JPEG on the way back

A different overlap occurs after the sensor work has finished. The
neighbor worker can already be decoding the cached 19,898,689-byte
JPEG when the same RAW is selected again. The earlier in-flight
handoff required a [matching JPEG projection](2026-12-29-grid-work.md#selecting-a-jpeg-during-neighbor-decode).
It rejected a developed RAW Full even when both readers validated
the same input.

Accept a satisfied, native-detail sensor development for this handoff.
Keep the Fit identity unchanged. The reader checks the projection,
revision, validity, processing, framing and entire byte sequence outside
the cache lock. A failed or finished producer falls back to the
selected worker. Selection changes still withdraw its claim. No extra
worker or memory allowance. The regression covers camera preview,
Interim, changed validity, changed bytes, a single-use transfer and
incomplete detail.

Use C as the control and D (`0661746aa08036ef`) as candidate. In C,
2043.ARW → nikon_z50.JPG → 2043.ARW did not initiate a reverse prefetch
before the return. Inserting DSCF1025.JPG before and after the Z50
gave a completed neighbor hit, with a viewport wait of 66.5 ms. To
catch the decode in flight use 2043.ARW, nikon_d850.tif, nikon_z50.JPG,
nikon_d850.tif, 2043.ARW with `gpui-perf.mjs zoom 1` and default
0/50/150/500/0 ms delays. Target one decode of the final JPEG where
the work overlaps. First and last viewport columns report ms from
their own zoom inputs. Time available runs from the preceding D850
Full merge until leaving that selection. Neighbor and selected columns
show separate JPEG decode durations in ms.

| Run | First viewport | Time available | Neighbor | Selected | Fit hit | Response | Focus | Last viewport | CPU s | Wall s | RSS MiB |
| --- | ---: | ---: | ---: | ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| C1 | 1497 | 127.4 | 269.8 | 248.3 | No | 15.56 | 315.59 | 315.61 | 3.37 | 4.44 | 1410 |
| D1 | 1705 | 137.6 | 275.2 | Joined | No | 15.53 | 165.56 | 165.58 | 3.26 | 4.98 | 1250 |
| C2 | 1673 | 152.9 | 320.6 | 259.7 | Yes | 15.23 | 315.25 | 315.27 | 3.42 | 3.86 | 1448 |
| D2 | 1346 | 133.9 | 285.9 | Joined | Yes | 14.68 | 181.38 | 181.40 | 3.08 | 3.28 | 1374 |
| D3 | 1384 | 5.4 | None | 260.7 | No | 15.73 | 299.10 | 299.12 | 3.09 | 3.43 | 1265 |
| C3 | 1363 | 136.7 | 276.0 | 267.8 | No | 15.73 | 315.75 | 315.77 | 3.34 | 3.48 | 1551 |

All six returned with a base and Full still pending. Both successful
joins were confirmed by the producer handing pixels to selection 5,
the matching consumer and absence of a second decoder entry. In D3
the D850 was still processing at zoom input. No predecode overlapped,
so retain it as an ordinary read. First visits varied by hundreds of
ms and D1 took longer overall. These short samples only support saving
the duplicate when eligible. Across the 24 ordinary windows in this
record, all traces closed without drops, outstanding registry reads
or leases, or active conversion reservations.

## Focus on a cached sensor result

Cached RAW previously sent the top left first even if the current view
had already requested centered 100%. Build E (`94acb7cfb43ce916`)
consults the last confirmed target once before delivery for a verified
sensor Full with random-access pixels. Keep the [existing partition](2026-12-29-gpui-fit-input.md#centered-detail-during-a-raw-upgrade),
the six large tile limit and the ordering of started streams. An
embedded camera JPEG keeps its existing route.

In the isolated 2043.ARW test compare the initial sensor upgrade, an
ordinary cached delivery and a centered cached delivery. The two
centered passes start at the focus. The ordinary pass starts at the
top left. Each has all 48 tiles exactly once with identical bytes.
The five checks including TIFF, the queue limit and disconnect passed
in 7.27 s with the workspace test profile.

Compare D/E then E/D with the preceding five-photo sequence. Repeat
with DSCF1025.JPG in place of both D850 visits for a completed prefetch.
The last RAW had a base and needed Full in every run. Times are ms on
the last selection. The last two columns start at first tile merge.
The preceding columns start at zoom input.

| Previous photo | Build | Fit hit | Response | Focus | Viewport | Full | First to focus | First to Full |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| D850 | D4 | Yes | 15.33 | 165.36 | 165.38 | 168.53 | 20.14 | 23.31 |
| D850 | E4 | No | 15.46 | 165.48 | 165.49 | 176.89 | 10.17 | 21.58 |
| D850 | E5 | Yes | 15.55 | 165.53 | 165.55 | 193.77 | 6.56 | 34.80 |
| D850 | D5 | Yes | 15.40 | 165.43 | 165.45 | 170.24 | 18.04 | 22.85 |
| Fujifilm | D1 | No | 16.49 | 66.50 | 66.52 | 72.20 | 25.68 | 31.38 |
| Fujifilm | E1 | Yes | 16.54 | 116.56 | 116.57 | 134.75 | 14.09 | 32.28 |
| Fujifilm | E2 | No | 16.56 | 49.89 | 49.91 | 63.90 | 12.77 | 26.78 |
| Fujifilm | D2 | No | 16.50 | 66.52 | 66.53 | 77.07 | 28.36 | 38.92 |

Keep focus priority for the verified first tile and shorter time from
first tile to focus in all four comparisons. From zoom input E5 took
23.53 ms longer to merge Full. E1 took 50.05 ms longer to reach the
viewport. It already spent 99.81 ms from selection to pixels, compared
with D1's 40.37 ms, before the changed ordering. E1 and D1 had different
Fit states. The two E hits with a completed prefetch also had higher
peak RSS, 1494 and 1378 MiB against 1148 and 1330. No general latency
or memory improvement established.

All eight completed windows had zero outstanding reads, leases, active
conversion reservations and trace drops. An additional E run stopped
on the first selection with zoom factor 1.616 instead of 1 and a
nonzero offset. The trace ended before any Full request. The cause of
the changed view is unknown. Keep this failure outside the completed
pairs. The program stopped Core and exited. No counterpart was run.

## Opening a RAW before taking the sensor permit

Block the shared input mapping after the dimensions probe. Start a
neighbor development and wait until it reaches this mapping. Try the
only RAW Full permit once for a different foreground file, then cancel
the neighbor and let the mapping return. The original order denied
the foreground and recorded decode start for the blocked neighbor.
With the revision check first, the foreground succeeded and the
neighbor never entered decode. The scope opened the content once
and left no artifacts. Replacing the file before mapping returned
`StaleSourceRevision` without entering the developer.

Core Image and ImageIO now borrow the checked input. Check
cancellation after mapping and after admission. This protects
the preparation interval only. A synchronous native call already
in progress still owns the permit through encoding. Publication
still requires its own source check. Seven serial Release checks
including real Sony handoffs and Canon HDR ran in 3.33 s after build.

## A backlog of marks and tags

On an isolated GPUI test application, queue a four-star mark and
a tag change for each of 4,096 paths. Filter for at least three
stars and select the last path in sort order. A single wake used
to merge all 4,096 paths in one turn (8,956 µs). The first turn
now applied 256 of each including the selection (613 µs). These
are single debug callback measurements, without a display.

Change the selection before the second turn. Send a newer one-star
mark and then an older five-star mark for that selection. Its newer
revision won in the second batch. The production receiver drained
the rest, leaving 4,095 visible paths and all 4,096 tag changes
accounted for. The receiver yields when another wake is ready.
The per-turn cap bounds UI work on these changes. Distinct paths
can still accumulate across turns. Making the shared event thread
wait here would also stall native HEIF delivery.

### Pausing idle summary reads during a burst

A cached metadata request can publish another projection before returning
the same marks to GPUI. Test `background_summaries_wait_for_duplicate_marks_and_resume_once`
queues unchanged marks for 513 distinct photos in an isolated application.
Before the change the first draw advanced the background cursor by 32.
Afterwards it advanced by zero at both 513 and 257 outstanding marks.
The last 256-path batch boundary triggered one redraw even though none of
the marks changed on screen. All 513 revisions advanced and the next
draw admitted 32 rows. The delay is measured in receiver turns, not frames.

The bound uses the larger count of unique mark and tag paths when GPUI
first yields. Adding 256 tag edits before each of three turns with 257
pending paths still allowed an admission after each turn. The UI skips
this check on lock contention. A selected photo due in the idle batch,
newly visible cells, filters, retries and committed tag reconciliation
retain their existing paths. This limits new speculative reads. It does
not cap distinct changes from user writes already in progress.

| Release order | Foreground ms | Tags ms | Embedded paths at exit | Drain ms | Last RAW response / viewport ms | Decoded hit | Intervals >50 ms |
|---|---:|---:|---:|---:|---:|---|---:|
| A | 2817 | 3013 | 844 | 195 | 28.93 / 44.23 | yes | 0 |
| B | 2755 | 2500 | 1100 | 0 | 28.66 / 62.79 | yes | 0 |
| B | 2714 | 2467 | 1100 | 0 | 29.32 / 62.44 | yes | 1 |
| A | 2952 | 2991 | 883 | 39 | 35.89 / 303.51 | no recorded hit | 2 |

Repeat the five-position offscreen scan below with 1,100 paths using
`949f28a7215047b0` (A) and `f311fb939dbca0e1` (B). All four runs finished
with zero leases, reads and dropped trace entries. The first pair took
18.56 ms longer to reach viewport detail. The reverse pair differed in
decoded reuse. A background scan of a separate directory does not
establish a backlog of 513 marks in the foreground. These are smoke
checks only. Neither the shorter scan nor a zoom speedup can be
attributed to the admission change.

## Zoom with indexing and a tag scan

Use [the offscreen scan check](../PERF_E2E.md#放大时并行索引和标签扫描)
with the same Release quality build. Select 2043.ARW, DSCF1025.JPG,
nikon_z50.JPG, DSCF1025.JPG and 2043.ARW with zoom delays of 0, 50,
150, 500 and 0 ms, respectively. Each position
has a private copy for the background workload. Extra paths are hard
links to those copies. No control of the OS file cache. Run one new
temporary profile per row in the order below. The last RAW always
hit decoded pixels. Only the first row reused its Fit preview.

| Paths | Load | Sequence ms | Last response / focus / viewport ms | Intervals >50 ms | Max interval ms | Index / tags ms | Embedded progress at exit | Extra wait ms |
|---:|---|---:|---|---:|---:|---|---|---:|
| 400 | Control | 3049 | 30.00 / 60.52 / 60.52 | 1 | 80.43 | – | – | – |
| 400 | Scan | 2678 | 27.89 / 59.69 / 59.70 | 2 | 65.35 | 1306 / 1775 | 400 | 0 |
| 1100 | Scan | 2755 | 28.50 / 43.27 / 43.28 | 0 | 42.92 | 1297 / 2895 | 1030 | 139 |
| 1100 | Control | 2777 | 21.85 / 76.23 / 76.23 | 0 | 44.68 | – | – | – |

| Paths | Load | CPU s | Peak RSS MiB | Peak footprint MiB | Mapped bytes | Stream bytes |
|---:|---|---:|---:|---:|---:|---:|
| 400 | Control | 3.34 | 1183.0 | 2609.7 | 24746754 | 72069444 |
| 400 | Scan | 3.61 | 1298.8 | 2634.3 | 28144320 | 72376448 |
| 1100 | Scan | 4.70 | 1178.4 | 2704.8 | 15770943 | 72376448 |
| 1100 | Control | 3.41 | 1258.4 | 2682.1 | 24746754 | 72376448 |

The 400-path scan ended before the last zoom. At 220 paths per
position, scanning was still progressing at foreground exit. In
that pair the last response took 6.65 ms longer under load while
viewport detail arrived 32.95 ms earlier. All runs peaked at four
traced workers and ended without outstanding reads, leases or trace
drops. The byte columns cover traced inputs only. No estimate of
physical I/O, display frame loss or a repeatable latency difference.
These runs did not include video playback or person analysis.

## Advancing toward the same RAW

A single RAW can be the second neighbor, the nearest neighbor, then the
selection. The earlier job can be inside a synchronous Core Image call
when its selection ends. Another neighbor of the new selection can be
waiting for the exact same development. Only a foreground waiter could
take the private JPEG. If that second job started a new decode after
the first producer failed, the final selection could even start a third.

Use the Release quality build with `--perf-rapid --offscreen`, preview
and lease traces, atlas sampling and sharpening off. In the camera folder,
pass DSCF0075.JPG, fujifilm_instax_mini_evo.JPG,
fujifilm_instax_mini_liplay_plus.JPG, 2043.ARW and optionally 2044.ARW.
Use `OXY_GPUI_SLOW_TOUR=1` for 500 ms and leave it unset for 80 ms.
Use `--tour` and `--rapid` respectively for the offline report.
Each run had a new profile and an uncontrolled OS cache. The figures
below use application events in an offscreen replay. No screen timing.

### Rejecting a limit on distant RAW files

The starting binary was `91700e662bdadfab`. In three 80 ms five-image
runs, the second neighbor of selection two started developing 2043.ARW.
After cancellation it ran for 1182, 937 and 844 ms. From the Full request
for 2044.ARW to the first native decode, 975, 727 and 640 ms elapsed.
This interval includes preparation. A temporary build
`0972ababcdaa2815` restricted RAW beyond the nearest position to cache
hits. In both runs the nearest slot of selection three then started the
same file. The last request still took 1037 and 915 ms to enter decode.

| Sequence | Current response / viewport ms | Restricted response / viewport ms |
|---|---|---|
| Five, 80 ms | 28.21 / 2060.50, 28.95 / 1651.03, 27.34 / 1525.23 | 28.43 / 2137.92, 27.73 / 1835.54 |
| Four, 80 ms | 29.16 / 1278.42 | 29.82 / 1178.37 |
| Five, 500 ms | 28.54 / 995.86 | 26.13 / 1051.65 |

Withdraw that restriction. It shifted the start to the next position.
The 500 ms control exposed two successive native starts for **2043.ARW**.
Target that repeated work while keeping the nearest prefetch intact.

### One development for two consecutive neighbors

In `1657450c12c7494e` the running record has a second weak reference
for the latest matching background RAW waiter. A live foreground waiter
gets first choice. Only a cancelled background development can supply
another neighbor, only for an exact terminal sensor request. The receiver
rechecks generation, source, detail and cancellation under its own
publication rules. A dropped receiver releases its temporary file.
There is no new wait, worker, extra decode permit or persistent slot for
the JPEG. The HSP producer still checks only the foreground recipient.

Compare 500 ms runs in the order shown. Time from the final zoom input
in ms. The count covers **2043.ARW** only. Worker time sums concurrent
preview workers through drain and can exceed elapsed time.

| Last file | Build | Starts | Response | Focus | Viewport | Worker ms | CPU s | RSS / footprint MiB |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| 2044 | New 1 | 1 | 27.64 | 900.51 | 900.51 | 2732 | 2.52 | 1321 / 2859 |
| 2044 | Old 1 | 2 | 32.76 | 870.57 | 870.58 | 3121 | 2.52 | 1069 / 2661 |
| 2044 | Old 2 | 2 | 30.05 | 925.30 | 925.31 | 3263 | 2.60 | 1069 / 2662 |
| 2044 | New 2 | 1 | 26.32 | 711.65 | 711.66 | 2438 | 2.41 | 1321 / 2858 |
| 2044 | New 3 | 1 | 28.53 | 649.62 | 649.63 | 2362 | 2.34 | 1321 / 2836 |
| 2044 | Old 3 | 2 | 27.67 | 848.09 | 848.10 | 3117 | 2.48 | 1069 / 2664 |
| 2043 | Old 1 | 3 | 29.04 | 1444.27 | 1444.28 | 3172 | 2.57 | 1091 / 2683 |
| 2043 | New 1 | 1 | 31.28 | 262.77 | 262.77 | 1427 | 1.61 | 1071 / 2585 |
| 2043 | New 2 | 1 | 31.18 | 261.24 | 261.25 | 1359 | 1.58 | 1072 / 2585 |
| 2043 | Old 2 | 3 | 29.08 | 1517.49 | 1517.50 | 3270 | 2.64 | 1092 / 2684 |

All five new sequences show the second neighbor's worker supplying the
nearest one. Check `neighborProducers[].reusedRawJob` against the original
job and the subsequent `full` hit. In the five-image sequences the fourth
selection now completed and could prefetch 2044.ARW as well. Its final
selection reused that producer in all three runs. In pair one the last
viewport took 29.93 ms longer. In the shorter sequences the first response
took about 2 ms longer in both comparisons. Keep these observations with
the reduction in native starts. The 80 ms checks on the new build had
no neighbor-to-neighbor transfer. Four images took 28.96 / 999.88 ms
for response / viewport, five took 27.57 / 1466.68 ms. The latter still
spent 616 ms from Full request to native entry.

### Memory and writes after completing the fourth photo

With five inputs at 500 ms, all three updated runs held 160.9 MiB of
tiles at the fourth selection. Its measured atlas grew from 15.1 to
178.6 MiB. Previously this selection had no merged tiles before leaving.
Peak RSS grew by 252 MiB and the footprint grew by 172–198 MiB. There
is no attribution of the entire difference. The atlas and process
figures can overlap. Traced cache writes rose from 20,244,215 to
40,142,904 bytes as both developments were published. With four inputs
both wrote 20,486,406 bytes. In runs lasting three seconds or longer
the measured workers were already drained by then. For shorter runs
only their actual duration was used.

All 21 runs in this comparison, including the rejected policy, finished
with no outstanding reads, pins or trace drops. Recomputing the reports
added the five confirmed transfers and preserved every other field.
The old isolated Sony check failed for two neighbors while foreground
handoff passed. Eight serial Release checks with Core Image available
passed in 3.50 s. In the sandbox the three RAW handoff checks had
failed together. Keep the optimization for the duplicate developments.
Mixed-format windows, memory under pressure and Windows remain open.

## Measuring pending Full tiles

In the three new five-image tours above, inspect the last fourth-photo
frame and the first fifth-photo frame. Across the 26.38–28.60 ms between
samples, logical tiles fell from 160.9 MiB to zero and the atlas reachable
from held images fell from 178.6 to 15.1 MiB. The corresponding Metal
device counters changed by −163.5, +23.9 and −122.9 MiB. Clearing the
old UI references does not prove that an allocation returned to the OS.

Measure the FIFO separately. A single sender samples depth immediately
after a successful tile send. No later message can enter until this sender
resumes. Keep the last observed tile sizes still in the FIFO, trimming from
the front as depth falls. Count a leading Begin as zero bytes. Keep one
summary per delivery, including partial deliveries on cancellation.
A receiver that ran before the sample can lower the observed maximum.
Exclude any tile already received but awaiting UI processing, the blocked
next send and the native tile store. A queue sample is part of the whole
set of copied tiles in the [last-send measurement](2026-12-29-gpui-fit-input.md#pixels-held-at-the-last-tile-send).

Release quality build `949f28a7215047b0`, same machine and flags. Use
the five-image 500 ms tour above, then a separate `--perf-zoom --offscreen`
replay in the order of the last four rows. Each had a fresh profile.
Both finished with zero outstanding jobs, pins, reads and trace drops.

| File | Slots | Sent | Tiles at observed byte peak | Peak bytes | Tiles at last send | Pending bytes at last send |
|---|---:|---:|---:|---:|---:|---:|
| 2043.ARW, tour | 6 | 48 | 6 | 25165824 | 4 | 2838016 |
| 2044.ARW, tour | 6 | 48 | 6 | 25165824 | 4 | 2838016 |
| DSCF1025.JPG | 6 | 20 | 5 | 18874368 | 3 | 3932160 |
| nikon_d850.tif | 6 | 54 | 4 | 12845056 | 4 | 4816896 |
| DSC00449.HIF | 24 | 140 | 24 | 25165824 | 18 | 13197312 |
| 2043.ARW | 6 | 48 | 6 | 25165824 | 5 | 3591680 |

In this tour the fourth selection took the original producer's JPEG
directly. Its Full merged at 527.31 ms, shortly before leaving at
537.07 ms. The fifth photo started its own decode and reached the
viewport at 1070.41 ms. No second neighbor transfer in that run.
The table confirms that both sizes can reach the existing 24 MiB limit.
The JPEG and TIFF samples were lower. Keep the existing capacity.
There is no measurement of savings from this instrumentation.

### Before sending a tile

Release quality build `cd8ccf340f63a9c3`, one isolated run of the same
four-file zoom check. The worker observes the FIFO depth after preparing
the next frame, before attempting to send it. Keep the capacity of that
frame and the capacities of the tiles still queued **at the same time**.
A cancelled send can leave a worker sample even if no tile was sent.
Only the sizes are retained. The older post-send payload measurement
still uses actual widths and heights.

| File | Post-send peak MiB | Queued tiles before send | Queued MiB | Worker MiB | Together MiB |
|---|---:|---:|---:|---:|---:|
| DSCF1025.JPG | 20 | 5 | 20 | 4 | 24 |
| nikon_d850.tif | 8.25 | 2 | 8 | 0.25 | 8.25 |
| DSC00449.HIF | 24 | 24 | 24 | 1 | 25 |
| 2043.ARW | 24 | 6 | 24 | 4 | 28 |

The 24 MiB limit applies to queued image payload. Decoded frames on the
sender can account for one more tile without increasing that limit.
A transfer from prepared tiles or the HEIF store changes ownership.
It does not imply a fresh allocation. Exclude images already received
but awaiting merge and any remaining native HEIF store. Do not add this
sample to a full delivery or to a process measurement.

### Buffers during neighbor preparation

In a separate 500 ms tour, pass DSCF0075.JPG, DSCF1025.JPG,
nikon_z50.JPG and sony_a7c_r.JPG. The first selection prepared the
next two. Both were consumed as `Tiles`. Report the largest simultaneous
capacities of the compressed input, RGB source and completed BGRA
frames for each conversion. Capture the last successful tile even
on cancellation. A direct handoff or an RGBA source has no such
conversion. There is no sample before the first completed tile.

| Position | Encoded bytes | RGB bytes | BGRA bytes | Together bytes |
|---|---:|---:|---:|---:|
| DSCF1025.JPG, nearest | 3397566 | 47775744 | 63700992 | 114874302 |
| nikon_z50.JPG, second | 8975811 | 62005248 | 82673664 | 153654723 |

These observations were at different times. The cache retains only
the BGRA component. Preparing the Z50 required 67.7 MiB more than
that component alone. Its 146.5 MiB total exceeds half of the shared
256 MiB budget. This was a normal-pressure second neighbor. Critical
pressure would already have stopped that rank. It takes a separate
check of the nearest candidate to assess critical pressure.

Both runs finished with zero outstanding leases and reads and no trace
drops. Another build was running on the host, so use the buffer counts
only. Six saved reports using the previous queue format reproduced
without changes. The measurements exclude temporary buffers private to
the decoder, allocator overhead and physical residency.

### Releasing the nearest JPEG input before conversion

For a nearest JPEG already registered for conversion, finish the existing
input digest before building BGRA frames. This is after native decode and
after closing the handoff to a waiting Full. Release only a uniquely held
input. A reader comparing the original bytes can keep them, in which case
publication still verifies the digest after conversion. Recheck every MiB
and publish under the original generation, budget and geometry rules.
The selected Full still checks the original contents and never waits for
tile conversion.

Replay DSCF0075.JPG then nikon_z50.JPG at 500 ms using the same offscreen
flags. A is `cd8ccf340f63a9c3` and B is `74966d917274dfaf`. Run A once
before five alternating pairs. These are callback intervals in ms for
the second photo. Focus and viewport arrived together each time.

| Order | A response | B response | A viewport | B viewport |
|---|---:|---:|---:|---:|
| A repeat | 24.97 | | 61.39 | |
| AB | 28.70 | 26.02 | 54.09 | 61.51 |
| BA | 28.07 | 26.11 | 63.61 | 61.33 |
| AB | 26.69 | 25.69 | 64.88 | 75.38 |
| BA | 26.51 | 27.38 | 58.60 | 62.71 |
| AB | 26.82 | 23.00 | 62.80 | 59.24 |

All eleven accepted the prepared tiles, read the same 8,975,811 encoded
bytes and finished without leases, reads or trace drops. Conversion
capacity fell from 153,654,723 to 144,678,912 bytes in every pair.
The digest still overlaps the RGB source, before the final frames exist.
The traced decode interval now includes this earlier verification.
Do not compare that field as isolated decoder time. Both builds reached
350–351 MiB peak RSS. Viewport medians were 62.80 and 61.51 ms. The slowest
B took 10.50 ms longer than its A. No consistent zoom or process-memory
improvement was established.

In a separate service check, inject Critical after both neighbors finish.
The retained 130,704,384 bytes fell to 82,673,664. Z50 still supplied
the selected Full. The conversion total of 138.0 MiB is still greater
than the 128 MiB retained-pixel ceiling under Critical. The test did
not induce system pressure or turn that ceiling into a temporary-memory
budget. Unit checks cover loss of admission, shutdown and a Full consuming
the same path during the digest, plus a second reference to the input.

## Admission after the current Full

The [GPUI caller](../../apps/desktop-gpui/src/loupe.rs) checks a successful
completed Full before dispatching neighbors. A grid or player can postpone
the batch until return. JPEG, PNG and WebP with a longest side below 4096
can use the decoded original directly. Mark that decision as
`OriginalAsFull` instead of inventing a tile merge. A preview alone
cannot establish readiness.

Use 158 distinct prior logs containing a first decode time and a single
zero-drop footer. This archive comprised 143 offscreen and 15 window
captures with completion and returned leases. Remove exact copies before
counting. Of these, 155 contained neighbor requests from 551 selections.
All 551 requests followed `FullMerged` on the **same selection** by 25 to
7,822 µs. Only 514 had a matching worker start, all after the merge.
Another 22 had an enqueue without a start, five hit cache and ten had
no later admission. These counts do not establish 551 native decodes.

A later set of 28 captures included 22 requests with a recorded merge
and 84 requests from 62 selections without a Full readiness marker.
Those early small-original captures remain unclassified. In Release
`52b146e2e972c163`, replay DSCF0075.JPG, nikon_z50.JPG and DSCF1025.JPG
with a 500 ms dwell. The first selection used the small-original path
at 148,063 µs. It requested neighbors at 148,301 and 425,945 µs. Both
subsequent selections hit prepared pixels. No reads, leases or dropped
trace entries remained.

This check says nothing about the time a running neighbor holds a
permit after a later selection. In one 80 ms run, the previous job
ended at 1,461,780 µs, **after** the next native decode began at
1,460,735 µs. Using worker exit as permit release would overstate the
overlap. Measure acquisition separately.

## Waiting for the RAW sensor permit across selections

Time the first Full backend that obtains the sole sensor permit and
returns from its render. Capture the start of acquisition, the grant
and the observation immediately after release. A reused result did
not acquire the producer's permit again. Missing markers cannot be
interpreted as a zero wait. A cancelled producer can still report a
complete interval. Staging, input validation, later backend attempts
and publication are outside this first interval.

Run the [same three small JPEGs and two Sony RAWs](#advancing-toward-the-same-raw)
with `17e73025d7e45ab3` (A). In a temporary build `24b271cb3941a11b` (B)
keep the prefetch count and selected behavior, but allow **only cached**
RAW neighbors, including the nearest. The four-photo version ends at
2043.ARW. Each input list used a new temporary profile. Order was A
five fast, A five slow, B five fast, B five slow, B four fast and A four fast. Times in ms
are offscreen observations. Focus and viewport coincided.

| List, interval | A response / viewport | B response / viewport | A last permit wait | B last permit wait |
|---|---:|---:|---:|---:|
| Five, 80 ms | 27.05 / 1927.26 | 27.03 / 2138.88 | 836.878 | 1035.676 |
| Five, 500 ms | 25.53 / 747.48 | 32.50 / 1276.12 | Reused | 369.394 |
| Four, 80 ms | 29.31 / 1166.13 | 29.60 / 1173.99 | Reused | 0.003 |

In A five fast, the old 2043.ARW neighbor obtained the permit at
266,857 µs. Cancellation came at 287,217 µs. The 2044.ARW foreground
worker ran for 4,299 µs before requesting this permit at 501,472 µs.
The old backend returned the permit by 1,338,342 µs. The new grant was
at 1,338,350 µs. The cancelled worker exited a further 1,747 µs later.
In B the fourth **selection** still started 2043.ARW and held the same
permit through the fifth selection. Both builds developed two files
in each five-photo tour and one file in each four-photo tour.

Withdraw the cache-only trial. It moves the synchronous call to the
selected path and loses useful handoffs. All six runs completed with
zero leases, reads and trace drops. This identifies the cause of the
wait, without establishing a latency distribution. Keep the existing
single permit, same-selection order and immediate selected Full. Revisit
this case if native work can release resources earlier or be interrupted
safely. Do not shorten the queue or add a second permit based on these
observations.
