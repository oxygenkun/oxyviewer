# GPUI Full delivery and summary reads

## Timing the selected Full

Based on `2d3f31a9` with extra bounded events in the existing preview
trace. Run GPUI Release with `quality-check` on Apple silicon using a new
isolated profile per process, local files and warm OS caches. Use
`OXY_PREVIEW_TRACE=1 OXY_PREVIEW_LEASE_TRACE=1 OXY_GPUI_ATLAS=1`.
The screen was locked. All four runs below used the offscreen probe.
All times are in ms, buffer capacities in MiB. These individual observations
locate work and cannot establish display latency.

For `--perf-zoom --offscreen`, the table gives the file order under
`tests/fixtures/cameras`. Cycle Actual after 0, 50, 150 and 500 ms.
Use `node tests/perf/gpui-zoom-report.mjs` on the combined output and trace.

| File | Input | Input time | Host decode | Bytes to pixels | Pixel storage | Input / pixels | Tile delivery | Last send to Full merge |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| canon_eos_800d.JPG | Shared | 0.02 | 299.54 | 299.59 | RGB | 9.00 / 68.66 | 47.89 | 9.36 |
| sony_a7r_iiia.JPG | Shared | 0.02 | — | 352.17 | RGB | 8.72 / 120.67 | 148.45 | 20.49 |
| nikon_z50.JPG | Read | 0.36 | 122.03 | 122.06 | Transposed RGB | 8.56 / 59.13 | 40.67 | 6.48 |
| canon_eos_r6.JPG | Read | 0.25 | 95.70 | 95.72 | RGB | 5.18 / 57.11 | 32.07 | 2.38 |
| 2043.ARW | Read | 5.16 | 238.58 | 238.62 | RGBA | 18.98 / 160.89 | 116.02 | 20.96 |
| DSC01419.HIF | Native tiles | — | — | — | — | — | — | — |

The second selection joined the first selection's neighbor worker.
It waited for the existing decode. The RAW row times decoding the
developed JPEG in GPUI, after the separate sensor job. For HIF the
native session delivered tiles directly. Tile delivery includes
conversion and backpressure on the worker. The first send to merge
intervals for the five files were 14.21, 16.48, 4.33, 12.13 and 2.63.
Those intervals overlap tile delivery. Input capacity and pixel
capacity coexist at the end of decode. Neither value accounts for a
codec's internal working buffers. Do not add shared input or moved
tiles to other owners' memory totals.

Use `--perf-rapid --offscreen` and `--rapid` on Nikon Z50, Canon R6,
Canon 800D, Sony FX3 JPEGs and 2043.ARW. The first four selections
ended after 93.28, 83.13, 85.28 and 88.35. They had no Full worker
return event. The last image had 226.74 of JPEG decode and 140.09 of
tile delivery. In separate 500 ms tours, FX3 to R6 consumed prepared
tiles (76.15 MiB) after 4.42 from bytes ready. Z50 to 2043.ARW linked
the original sensor job 19 and measured 226.11 of host JPEG decode.
All 15 selections had end markers. All 11 observed Full workers ended
before selection retirement. No events were dropped and each process
reported zero leases and reads. The six older 30-photo window reports
were byte-identical after reprocessing.

## Repeated input counts

Repeat the FX3 JPEG before selecting `DSC_0293.JPG` on a 500 ms tour.
The offscreen footer counted three input paths, including the repeat.
The final selection was number two. The window footer counts selections.
The old parser rejected this offscreen log. After adjusting only the
offscreen count, the replay retained two timer intervals and one zoom.
The separate GFX 50S II and X100VI repeats also consumed prepared tiles.

## Overlapping summary requests

After a bulk edit of rows 0 through 63, start the sequential cursor at 32
and request the last 32 visible rows. Adding the first 32 dirty rows filled
the 64-row batch. The remaining dirty indices were already covered, but
triggered another tag read and another scan of global usage. Claiming the
overlap before dispatch removes that read. New edits, overflow and stale
results can still schedule work. The two `tag_batch_` tests exercise the
queue separately from the following query measurements.

Replay Release `Tags::summaries` on the first 64 distinct sorted camera
`.JPG` paths in a temporary local WAL database. Compare a 64-row call
followed by the last 32 against the 64-row call alone. Run ten iterations
per arm in each of three warm pairs (AB, BA, AB) in one process. Exclude
setup, result checking and destruction. Check the vocabulary, ordered
assignments and embedded versions, including 32 nonempty versions in
the populated case. No mirror writes or fixture changes were made.

| Database | Two calls P50 / P95 | One call P50 / P95 |
| --- | --- | --- |
| Empty | 144 / 164 µs | 86 / 89 µs |
| 2,000 labels, 100,000 synthetic assignments | 45.73 / 46.39 ms | 22.89 / 23.09 ms |

Populated pair means were 45.73, 45.79, 45.74 ms and 22.98, 22.97,
22.85 ms. The saving applies to this overlapping worker workload. It
does not measure the time from an edit to a displayed frame.

## Rejected early JPEG fingerprint

After the nearest JPEG finishes decoding with no selected consumer,
try computing the existing fingerprint and dropping the worker's input
before tile conversion. The aim was to lower memory during conversion
by the 23.1–26.4 MiB of compressed data. Retain the existing claim
deadline, input validation and tile budget.

Use the repeated FX3 input above and each target separately. Alternate
the order of two Release pairs with `/usr/bin/time -l` and two more with
external `proc_pid_rusage` sampling roughly every 1–2 ms. For the latter,
restrict the conversion peak to the interval from the neighbor plan
through the last sample before its decode return line. This also includes
native decode. Rows give the two sampled peak physical footprints in MiB
and the two whole-process peaks from the separate timed pairs.

| Target JPEG | Neighbor original | Neighbor trial | Process original | Process trial |
| --- | --- | --- | --- | --- |
| DSC_0293 | 621.8, 624.2 | 622.7, 619.9 | 710.7, 711.0 | 710.8, 711.2 |
| GFX 50S II | 669.4, 669.5 | 669.3, 669.2 | 777.1, 777.3 | 777.2, 777.3 |
| X100VI | 587.6, 588.0 | 587.9, 586.6 | 649.4, 650.8 | 650.6, 650.4 |

All 24 runs consumed prepared tiles and ended with zero leases, reads
and dropped events. Offscreen response ranges were 25.49–28.00 ms
and 23.06–28.36 ms. Viewport ranges were 107.69–156.40 ms and
105.73–149.62 ms. The trial moved 11.04–12.75 ms of work ahead of
conversion, even for an input that might later be abandoned. Neither
peak fell consistently. Removed the trial.

## Counting compressed input before the read

Removed after extending the comparison to a longer first selection.

Use the same Release setup on local camera JPEGs with default neighbor
depth two. Run `--perf-rapid --offscreen` with `OXY_GPUI_SLOW_TOUR=1`,
`OXY_PREVIEW_TRACE=1` and `OXY_PREVIEW_LEASE_TRACE=1`. Start with
`sony_fx3.JPG`, then `canon_eos_r6.JPG`, then each target below, one
target per process. Compare the trace build at `cd275786` with the
lease-size check after `7decb5ac`. No tag edits in these runs.

The first preview and nearest Full leave 154,968,064 bytes. The ZV-1 II
fits at seven bytes per pixel, leaving 15,235,072 bytes for compressed
input. Its lease already reports 19,714,921 bytes. The Z50 II leaves
10,289,152 bytes for 13,305,658 bytes of input. Both formerly copied
the entire file and rejected it before decode. The Z50 fits with its
8,975,811 bytes. The read lease supplies the same observed length used
to reserve the copy, with no new file lookup. Recheck actual capacity
and the current balance after reading. Keep the nearest rule unchanged.

Four pairs per target, twice in each order. In every pair, completed
`file_read` bytes across the process and logical `CacheWritten` bytes
were identical within an arm. They include mapped copies and exclude
decoder-internal I/O. They cannot estimate physical disk traffic.

| Third file | Target copies before / after | Total copy bytes before / after | Cache bytes each |
| --- | --- | --- | --- |
| sony_zv_1_ii.JPG | 4 / 3 | 100,279,239 / 80,564,318 | 185,907 |
| nikon_z50_ii.JPG | 4 / 3 | 74,642,187 / 61,336,529 | 169,155 |
| nikon_z50.JPG | 3 / 3 | 48,346,988 / 48,346,988 | 131,062 |

Every process consumed prepared tiles on both later selections and
closed with no leases, reads or dropped events. Only the Z50 ran a
distant decode. The others decoded when nearest. The removed copy
took 3.28–3.40 ms for Sony and 1.55–1.79 ms for Nikon. The first two
preview proxies were below the 800 ms cold budget, at most 230.36 ms.

| Target | Response ms before / after | Focus and viewport ms before / after |
| --- | --- | --- |
| ZV-1 II | 25.05, 22.15, 25.05, 24.17 / 24.27, 25.27, 24.73, 24.61 | 82.38, 68.28, 67.91, 61.23 / 83.00, 80.73, 67.79, 63.39 |
| Z50 II | 24.56, 21.23, 26.86, 25.31 / 24.44, 24.90, 25.26, 24.92 | 84.39, 46.33, 87.13, 82.01 / 79.56, 74.98, 66.99, 85.01 |
| Z50 | 25.26, 24.31, 26.09, 24.80 / 25.74, 25.17, 24.98, 25.36 | 50.67, 65.41, 67.50, 78.21 / 72.08, 65.57, 66.08, 69.29 |

The second two pairs did not repeat the large viewport gaps in the
first two. The Sony viewport median still increased by 6.17 ms. The
short runs alone could not settle the zoom decision.

### Three seconds on the first photo

Pass the FX3 path six times in a row before R6 and the target. This
restarts the 500 ms timer without another media selection. In all 16
processes the second selection began 3.03–3.10 s after the first.
Within the first three seconds all six traced producers had returned.
The last producer, completed copy or cache write in this interval was
at most 361 ms from selection. No copy crossed the cutoff. No further
preview work was observed before selecting R6. This checks the traced
preview workload, with no concurrent indexing or analysis.

First-three-second copy totals fell from 30,261,702 to 10,546,781
bytes for Sony and from 23,852,439 to 10,546,781 for Nikon. The whole
process totals matched the short runs above, including the cache writes.
All later selections still hit. Each tour ended with no open producers
or pins, no unmatched ends, no missing trace events and zero leases.

| Target | Response ms before / after | Focus and viewport ms before / after |
| --- | --- | --- |
| ZV-1 II | 24.54, 24.36 / 24.27, 24.38 | 67.04, 70.77 / 84.22, 66.96 |
| Z50 II | 23.93, 25.40, 24.68, 24.95, 24.49, 24.75 / 25.05, 25.49, 23.42, 24.61, 24.96, 25.20 | 66.80, 74.97, 65.71, 65.20, 62.00, 77.35 / 81.41, 82.16, 63.57, 79.93, 47.72, 85.01 |

On the Z50 II the offscreen viewport median rose from 66.26 to 80.67 ms,
slower in four of six pairs. In the first pair the difference from
input to prepared pixels was 1.4 ms. From first tile merge to viewport
it was 12.4 versus 32.0 ms. The offscreen loop advances at 60 Hz.
This does not establish causation or on-screen behavior. With the
zoom guard unresolved, restore the capacity check after the copy.

### Waking the tile producer

Test a separate change on top of the compressed size experiment with
the video guard included on both sides. After each burst of at most
six updates, notify a blocked producer through a one-slot signal.
Keep both tile limits and the 2 ms cancellation check. Use two pairs
per short target, then two more on Z50 II with the six FX3 inputs.
The eight pairs all had two hits and a clean shutdown.

| Interval in ms | Original median | With wake median |
| --- | --- | --- |
| Full pixels ready to last tile sent | 30.28 | 26.31 |
| Input to response | 24.81 | 25.89 |
| Input to covered viewport | 66.42 | 67.41 |
| Input to Full merge | 73.27 | 73.32 |

On the long Z50 II runs the original viewport times were 65.64 and
84.01 ms, versus 67.23 and 66.36 ms with the wake. The earlier last
send did not consistently improve presentation. Removed the new
channel and kept the existing retry and shutdown behavior.

## Covering a thumbnail before the next frame

An independent player can open after the current thumbnail is drawn
and before its next-frame callback runs. The selection and zoom survive,
so their checks alone allowed a hidden Full to start. In the
`video_between_thumbnail_and_full` regression the old build failed the
no-start assertion. The callback now returns the one-shot prefetch hint
for the same selection when covered by the player or grid. On Escape
the zoom survives, the next photo draw submits once and another draw
keeps the original start time. An already running Full may still finish.

The separate Release quality run used a local Y4M video with an
in-flight HIF. It checked completed tiles, details and deferred work on
return. The missing-file message after the guide is expected. That case
selects a synthetic chart, waits for preview and details errors and
checks that zoom is disabled before returning to the real RAW.

With all three trials removed, the video-enabled quality run finished
in 15.26 s during a parallel build. All 40 coverage and scale checks
reported zero mismatches. The HIF reference per-channel mean absolute
errors were 0.90, 0.77 and 0.99. The display remained locked. The
separate window latency and camera RAW reference gates remain open.

## Rereading tags on the current photo

After the metadata pass, a GPUI edit can leave a tag-only backlog. With
4,096 dirty entries and the last one selected, the read for the current
photo arrived in batch 64 at `83b881dc`. Give that entry the first
available tag-only slot. In the grid it must be on screen. In Loupe it
can remain visible even with its filmstrip cell outside the viewport.
Skip retired entries, videos and a photo obscured by a player.

The deterministic test now finds the selection in batch 1. The same
64 batches of 64 cover the complete set once. Existing summary and
retry requests retain their places. A full retry batch defers the tag
work, including the selected row. A new edit during the read still
queues another check. This measures scheduling order on synthetic
indices, without timing storage or a visible frame.

## Unchanged marks in newer summaries

A ready reply can advance a row's revision while leaving its rating,
pick and color identical to the folder snapshot. Record the newer
revision to reject earlier replies. Keep the cached selection counts
until one of the displayed values changes. Tags still update independently.

A temporary probe selected 4,096 JPEG names under a filename filter,
then read the grid summary between 128 batches of 32 unchanged replies
at revision 1. The summary key changed 128 times at `9523288b` and
zero times after this change. A five-star reply at the same revision
for row 4,000 still produced mixed ratings. The permanent regression
also checks that an older reply cannot change filtered membership.

Three paired Release scrolls over 100 real JPEGs retained every thumbnail
with zero repeat requests, errors or hot intervals above 50 ms. Warm-up
times in ms were 4235 / 4946, 4909 / 4167 and 4187 / 4273.
Hot P95 intervals were 23.08 / 23.54, 23.67 / 23.38 and 23.93 / 24.03.
These offscreen runs check behavior. The measured saving is the avoided
recomputation under multi-selection.
