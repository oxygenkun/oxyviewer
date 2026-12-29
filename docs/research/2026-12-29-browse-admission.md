# Background work during GPUI browsing

Based on `14b73871` on an Apple M1 Mac with local APFS storage.
Use isolated data, cache and settings for each run. Measurements below
distinguish Core scheduling from the GPUI frame and screen presentation.

## Cache writes after a selection change

A preview can leave the projection map between publication and the
asynchronous write callback. The write still consumes disk space.
Notify the existing capacity worker on receipt of a successful write,
before looking up the projection. Pass along the protected path and
keep the revision, address and timestamp checks for UI delivery.

In `stale_persistence_schedules_pruning_only_after_a_successful_write`,
send a failure and then a success for a missing projection. Observe the
maintenance runtime once each callback has disconnected its event sender.
The worker counts were 0 and 0 before the change, 0 and 1 after. Neither
callback published a projection. Shutdown interrupted the five-second
delay. This checks scheduling only. No physical deletion was attempted.

The check covers callbacks that reach Core. It does not count writes for
which no callback was registered. Keep the existing [coalescing, leases
and candidate checks](../PERFORMANCE_INVARIANTS.md#2-快路径中不得遍历整个缓存).

## Enrolling person analysis tasks

The operation already yielded before claiming a detector job. Earlier
work could still enumerate a folder, check each source and submit
successive batches while the foreground was busy. The folder worker now
uses its own process's existing foreground gate for enumeration and
source checks. Adjacent reads may share an 8 ms slice after a 300 ms
wait under continuous pressure. A prepared batch can commit. A full
batch resets admission before reading another file.

Run `enrollment_yields_between_commits_and_progresses_or_cancels_under_pressure`
with 44 temporary files, six stages per file and an isolated SQLite store.
Hold the foreground guard after committing task 256. Originally the next
eight tasks committed 502 µs later in a debug run. With admission they
committed after at least one quiet period, with the guard still held.
In a separate run, cancellation during the wait left exactly 256 tasks
and enumeration unsealed. Both branches passed. The five-second escape
in the progress case is a test timeout.

These are Core enrollment checks. They do not exercise model execution,
concurrent use of a GPUI analysis command or a Windows DirectML device.

## Matching neighbor work to the selection

Reprocess the four [earlier GPUI traces](2026-12-29-gpui-stages.md#timing-the-selected-full)
with `node tests/perf/gpui-zoom-report.mjs` using `--tour` for the two
500 ms pairs, `--rapid` for the 80 ms sequence and no flag for the mixed
zoom run. The original selection owned 1, 1, 0 and 3 started neighbor
jobs respectively. The following times are ms from selection 1.

| Tour | Job | Queued | Started | Left | Cancelled | Ended | Serial | Last release | Last unpin |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Z50 to RAW | 19 | 362.045 | 362.079 | 513.049 | 513.056 | 1233.200 | 5 | 363.870 | 363.870 |
| FX3 to R6 | 19 | 210.453 | 210.489 | 500.276 | — | 211.094 | 5 | 525.358 | 525.607 |

In the first trace the interim resource had already been returned when
the producer was cancelled. The producer continued for 720.144 ms and
supplied the later selected decode. A repeat on the current Release
build measured 819.813 ms with `reused_raw_job=19` on job 27. The second
trace shows a later selection acquiring the same resource. Last release
and last unpin belong to that serial across the process. Do not use
them as the hold time of the first selection.

Missing or duplicate admissions cannot establish ownership. A job with
no end event may still have an observed first resource. The report keeps
the missing endpoints empty. No additional events are needed for this
analysis.

## Waiting for a first page to finish

The first name page can answer quickly while full validation waits for
quiet. An index worker used to wait for that list inside the migration
gate. A later root could wait until browsing stopped even when it had
only one photo. The worker now keeps the scan reservation and directory
position, yields the gate and waits only when no other plan can run.
Weak references let it check readiness without blocking or retaining
snapshots. The normal read rechecks the current slot and freshness.

The isolated scheduler test is
`provisional_page_leaves_the_worker_and_migration_gate_available_to_another_root`.
With continuous foreground activity the original worker needed the
two-second test cancellation to leave its first turn. A first fix allowed
a new root through but still slept if two roots were waiting and a
foreground query completed the second one first. Checking other pending
listings at the existing cancellation checkpoints fixed that case too.
The test verifies that B can write before A and that a file arriving
after validation does not get into A through a redundant scan.

### Release comparison

Compare the Release Core libraries built for GPUI, using the same native
dependencies. The baseline precedes this series. Each process opened
root A with 4,096 hard links to a temporary copy of a real JPEG on APFS
and requested two names. Only directory scale uses repeated content.
After the page returned, issue 18 distinct local JPEG Full requests 80 ms
apart at Loupe priority. Resolve, release the UI lease and materialize
through the read lease each time. Just before request 8 register root B,
with one JPEG and one subdirectory. Observe `LibraryDirectoriesIndexed`
and `LibraryIndexed` from the Core event receiver. No UI rendering,
texture upload or zoom input is part of these timings.

Each arm used fresh application state and shared OS caches. Use F for
the final worker, B for baseline and S for the same reads in isolation
without either root. Order was F B B F F B, then S B F F B S B F S.
Times below are ms from the first request except the initial page and
the interval from B registration to its tree event.

| Arm | Page | A tree | B request | B tree | B wait | B complete | A complete |
| --- | --- | --- | --- | --- | --- | --- | --- |
| B1 | 7 | 327 | 560 | 1722 | 1162 | 1736 | 1888 |
| F1 | 5 | 328 | 570 | 893 | 323 | 1714 | 1885 |
| B2 | 4 | 328 | 570 | 1714 | 1144 | 1729 | 1887 |
| F2 | 4 | 324 | 569 | 883 | 314 | 1706 | 1879 |
| B3 | 5 | 326 | 570 | 1717 | 1147 | 1731 | 1892 |
| F3 | 4 | 325 | 568 | 896 | 328 | 1720 | 1904 |
| B4 | 4 | 327 | 568 | 1719 | 1151 | 1736 | 1893 |
| F4 | 4 | 327 | 570 | 877 | 307 | 1725 | 1907 |
| B5 | 5 | 324 | 561 | 1716 | 1155 | 1730 | 1876 |
| F5 | 4 | 320 | 564 | 885 | 321 | 1717 | 1883 |
| B6 | 4 | 323 | 562 | 1693 | 1131 | 1702 | 1842 |
| F6 | 4 | 325 | 570 | 887 | 317 | 1715 | 1881 |

Median time from registration to the second tree fell from 1,149 to
319 ms. All six trees arrived during browsing, compared with zero on
the baseline. The initial trial with only one pending listing also gave
1,144–1,152 vs 318–325 ms in three pairs. The final comparison above
includes the second-listing fix. Publication of the complete asset index
still waits for quiet. Both counts were correct in all runs. All 15
final processes ended with zero UI and read leases and completed shutdown.

| Full read arm | Reads | Median | P95 | Maximum | Median for reads 8–18 | P95 for reads 8–18 |
| --- | --- | --- | --- | --- | --- | --- |
| Isolated | 54 | 6.146 | 11.907 | 13.496 | 6.463 | 8.935 |
| Baseline | 108 | 6.256 | 10.462 | 12.809 | 6.364 | 8.708 |
| Final | 108 | 6.709 | 11.962 | 16.946 | 6.867 | 8.953 |

The slowest final read preceded B registration. After registration the
per-run maxima changed by +2.942, +0.057, −1.089, −0.432, −0.015 and
−0.098 ms. Retain the scheduling fix for earlier directory availability.
The larger aggregate read times warrant tracking. These samples cannot
establish an improvement in foreground latency or meet the separate
100,000-file first-paint and visible-zoom criteria.

## Matching a replay step to a page

Use the GPUI Release build with `quality-check` on top of `568a34be`.
Set `OXY_PREVIEW_TRACE=1 OXY_PREVIEW_LEASE_TRACE=1 OXY_GPUI_ATLAS=1`.
Run `--perf-zoom --offscreen` with a new profile for each sequence. Use
`OXY_GPUI_PAN=step` on the two 102 MP Fujifilm files and `OXY_GPUI_PAN=1`
on the four mixed files in the order below. Pass `--pan-step` or `--pan`
respectively to `node tests/perf/gpui-zoom-report.mjs`.

The probe emits input and coverage on the same clock. It identifies
the selection and step separately from the optional native page revision.
An in-flight, failed, reset or tile-only retarget cannot claim a finished
worker. Associate queue, decode, conversion and merge only for the
specified revision with a full ordered sequence. When the same page
survives an earlier action, retain its original request and merge times
without counting that work again.

| File | Actual | Pan out | Pan back | Fit with preview | Actual again |
| --- | --- | --- | --- | --- | --- |
| fujifilm_gfx_100rf.JPG | 218.720 | 51.013 | 41.281 | 307.355 | 53.773 |
| fujifilm_gfx_100_ii.JPG | 51.887 | 42.051 | 21.521 | 216.302 | 61.730 |
| sony_fx3.JPG | 122.433 | 6.611 | 23.466 | — | — |
| DSC01419.HIF | 403.516 | 14.906 | 22.454 | — | — |
| 2043.ARW | 580.957 | 13.029 | 22.104 | — | — |
| nikon_z50.JPG | 21.259 | 21.243 | 21.286 | — | — |

Times are input to the corresponding application coverage callback in
ms. The screen was locked. The 22 steps had both endpoints and both
processes ended with zero dropped events, UI leases and read leases.
Both large JPEGs moved 1,024 pixels and returned to zero. Their steps
linked revisions 1, 2, 3, none and 5. Fit withdrew the native tiles in
10.93 and 18.09 ms before the preview upgrade. The mixed replay had no
paged revisions. The first large JPEG started without a base and took
138.71 ms to respond. Single offscreen samples cannot establish physical
presentation or a zoom speedup.

Reprocessing six earlier 30-photo window runs preserved every previous
field. They contained 27 attributable neighbor producers and no explicit
view markers. The report leaves the new view list absent on old logs.

## Grouping existing person features

Grouping persisted features can bypass model preparation entirely.
The application service now uses the foreground gate for eligible
reference observations, non-recursive discovery and initial asset
observations. While idle it rechecks at every read checkpoint. During
continuous browsing it shares an 8 ms slice after at most one 300 ms
wait. Cancellation is checked again before reading. Final revision
checks and database publication remain outside the wait.

In `cached_feature_grouping_yields_then_finishes_during_continuous_browsing`,
an isolated application opens a temporary folder with three placeholder
files and synthetic face features. A foreground guard stays active from
before the grouping request through completion. Previously the entire
debug test finished in 0.07 s and failed the minimum wait assertion.
The new worker yielded for at least one quiet period and published the
expected single unknown group before the guard was released. The ten
second bound in the test only detects a stuck worker.

Cancellation at the first discovery checkpoint left no group snapshot.
Replacing an accepted cross-folder reference during discovery failed
final validation and preserved the previous workspace revision. These
tests cover the actual grouping service and SQLite on macOS. They do not
measure Windows DirectML inference or combined load during a GPUI tour.

### Before the initial feature query

The operation could still resolve a session directory, query cached
features and take the first catalog snapshot before reaching the first
reference. Share the same bounded admission slice from session resolution
through grouping. Recheck before resolving the folder and reading the
catalog after optional analysis. A cancelled worker can exit before
waiting for the connection. The final checks and transaction remain
uninterrupted.

Hold the in-memory library's reader and a foreground guard, launch
grouping without a feature refresh, then cancel. With `46207d27` the
operation was still in Clustering after one second. The updated worker
reported Cancelled with both guards still held. This checks admission
before the read. It cannot interrupt a query already in progress.
The continuous browsing, reference replacement and cancelled discovery
tests also passed.

## Background eviction without a second inventory

After a write, Core used to discard the usage report returned by
eviction. Producing it required another shared file lock and a complete
walk whenever the first walk found stale staging or a size overrun.
Background maintenance now stops after the final cancellation check.
Queries that return usage still refresh it after possible changes.
All paths use the same candidate selection, admission, generation,
lease and manifest checks.

On the M1 SSD, create 2,048 empty source directories under 256 valid
prefixes in an isolated cache. Recreate one six-byte staging file
before each run and set the budget to zero. In one Release process
alternate the previous reporting call and the background call in
AB, BA, AB order. Split at the first deletion admission. Count calls to
the cancellation check independently from the wall clock.

| Stage | With usage report | Background only |
| --- | --- | --- |
| Initial checks per run | 2313 | 2313 |
| Initial walk, ms | 50.492, 44.849, 44.537 | 44.994, 45.877, 44.382 |
| Checks after admission | 2311 | 2 |
| Deletion through return, ms | 45.869, 44.600, 44.706 | 0.133, 0.147, 0.136 |

All six evicted only the staging file. With 16 extra empty directories
in one prefix the old background tail grew from 7 checks to 24. The
regression now requires an unchanged tail and observes cancellation
after deletion. The maintenance and store checks cover active leases,
concurrent clear, manifest repair, follow-up requests and progress.
This experiment measures one avoided inventory on a warm filesystem.
It does not measure physical reads or end-to-end zoom speed.

## Zoom with an index and a tag scan

Use the [30-photo order](2026-12-29-native-browse.md#mixed-window-milestone)
on a warm local SSD. Run the [offscreen scan replay](../PERF_E2E.md#放大时并行索引和标签扫描)
in Release on the M1 with atlas, preview and lease traces enabled, HIF
sharpening off and `/usr/bin/time -l`. Run BA, AB, BA. Both arms stage the
same numbered copies before the replay. Only B registers that temporary
directory and starts a manual tag scan at the first selection. The original
four-file pilot failed because the temporary path had an alias. Reusing
Core's registered root fixed it. Neither pilot is in the table.

| Per 90 zooms, ms, P50 / P95 / max | A · Control | B · Scan |
| --- | --- | --- |
| Response with a base, 87 | 22.59 / 27.36 / 37.17 | 22.54 / 26.76 / 36.87 |
| Focus and viewport | 340.83 / 765.86 / 1044.19 | 343.65 / 779.33 / 1147.56 |
| Immediate, 24 | 332.70 / 659.36 / 669.17 | 331.59 / 669.39 / 674.45 |
| 50 ms, 24 | 423.06 / 765.86 / 783.83 | 447.74 / 779.33 / 780.17 |
| 150 ms, 21 | 431.00 / 1029.70 / 1044.19 | 428.63 / 1060.13 / 1147.56 |
| 500 ms, 21 | 21.33 / 191.80 / 217.98 | 21.78 / 212.05 / 220.93 |
| Already ready | 13 | 12 |

| In session order | A | B |
| --- | --- | --- |
| First response, ms | 104.22, 106.13, 108.51 | 104.71, 106.13, 104.25 |
| First viewport, ms | 434.86, 428.97, 428.77 | 431.59, 438.20, 425.16 |
| Simulated intervals over 50 ms | 2, 3, 2 | 2, 3, 2 |
| Peak RSS, MiB | 3224, 3223, 3228 | 2789, 3227, 3249 |
| Peak footprint, MiB | 3885, 3888, 3914 | 3850, 3884, 3915 |
| Process CPU, s | 24.15, 24.07, 23.99 | 24.51, 24.27, 24.34 |
| Completed registry reads, MB | 569.89, 560.74, 560.74 | 569.89, 569.89, 569.89 |
| P95 registry read, ms | 3.70, 3.79, 3.59 | 4.24, 4.18, 3.55 |

B observed the directory tree after 311, 312 and 328 ms. All 30 files
were indexed by 673, 669 and 689 ms. Embedded tag reads started at 318,
647 and 643 ms and all 30 finished by 1161, 1132 and 1170 ms. These are
event receipt times. No extra drain was needed after 18.10–18.63 s of
zoom. No traces were dropped and UI and reader lease counts ended at zero.

Only the start of the run overlaps the jobs. The longest simulated
interval in the first three seconds was 37.43 ms in A and 39.24 ms in B.
All intervals over 50 ms came later. The slowest viewport in each session
was photo 27, `2043.ARW`. For photo 2, the Sony A7R IIIA, A joined the
neighbor once (423.06 ms) and decoded afresh twice (377.59, 377.31 ms).
B joined three times (433.40, 445.47, 447.74 ms). That difference warrants
checking the selected JPEG handoff before changing background admission.

Process totals include staging and teardown. A3 also copied 2,097,152
bytes on a cancelled registry read. Registry counts exclude direct decoder
and scan reads and do not estimate physical I/O. These intervals are
simulated. Sustained background work and window timing remain unverified.

## Between two commits for the same parent

During discovery a single parent can have more children than one
transaction can insert. After a partial commit, release the writer and
report the prefix before checking foreground pressure. Only background
discovery uses this checkpoint. It reuses the existing 300 ms admission
budget and 8 ms slice. The migration gate still spans discovery, so
several waits can accumulate. An empty or complete list adds no wait.

The regression starts foreground work when the first batch commits and
requests cancellation on the next check. Previously the writer had
already been reacquired. Now cancellation is observed with the writer
free. Searching this scan returns the committed prefix and the parent
is never exposed as a finished listing.

A temporary debug probe used 257 empty directories on APFS and a fresh
in-memory library per run. It started foreground work only after entry
256 and kept it active until entry 257. The control used the synchronous
discovery path with no checkpoint between these commits. The rest of
the tree was cancelled after the second callback.

| Foreground | Control gap | Background scan gap |
| --- | --- | --- |
| Idle | 25, 22 µs | 22, 19 µs |
| Active | 21, 21 µs | 315.82, 304.20 ms |

The deadline bounds the intended wait. The observed gap also includes
scheduler wakeup and the next transaction. Both busy runs committed the
last child before foreground work ended. This isolates writer admission
and says nothing about frame latency or total index time.

## TIFF and HSP conversion priority

On the M1 at `83b881dc`, a GPUI neighbor arriving as Preload acquired
a Foreground conversion permit. Both a generated 16 × 8 TIFF and
`_PAN0301.HSP` failed a check at the shared gate. Preserve the incoming
priority through the system decoder and the macOS HSP Full writer.
The TIFF checks observe Background for Preload and Nearby, Visible for
a visible thumbnail and Foreground for the selected Full. Repeat hits
take no new permit. The HSP check also requests the embedded SDR preview
after producing Full. The gate's existing priority, cancellation and
capacity checks passed. This fixes queue order when a slot opens.
An executing native call still occupies its reservation until it returns.

HEIF and HSP transcodes on macOS still serialize with JPEG writes.
While waiting, reuse the cancellable file lock helper with 25 ms waits.
Cancel between the first check and handoff and the output stays empty.
A separate test checks cancellation while a lock is held. A valid
orientation-sensitive HEIF still yields applied pixels.

On December 30 the Release camera check used `--full --enforce-budgets`
and `--pinned nikon_z_6.tif nikon_d850.tif _PAN0301.HSP DSC_0090.HIF`.
These four local files had first preview times up to 415.38 ms and repeat
times up to 4.56 ms, inside the command's 800 / 150 ms guard.
First / repeat maxima were 1.803 / 0.260 ms for metadata and
147.383 / 5.421 ms for thumbnails. The slowest repeat exceeds the
[fixed-mix P95 target](../PERFORMANCE.md#camera-service-budgets) of
4 ms. This four-file sample cannot evaluate that percentile.
Both TIFFs and the HIF passed the camera command.
The HSP failed the RGB error gate of 3 at the same 4.36 native and 5.07
Full as the [earlier check](2026-12-28-browse-zoom.md). No change to
transfer functions, the oracle or the gate. Four files cannot certify a
camera population or concurrent neighbor latency.

## Scanning through the last zoom

On December 30 use the [same 30 photos](#zoom-with-an-index-and-a-tag-scan),
M1, local SSD, warm OS cache, Release quality build and BA, AB, BA order.
The console was locked. Use the [isolated scan replay](../PERF_E2E.md#放大时并行索引和标签扫描)
with `OXY_GPUI_ZOOM_SCAN_REPEATS=256`. In both arms copy the 30 originals
once, then create 255 extra hard links per private copy before opening
the viewer. A leaves them unregistered. B starts indexing and manual tag
scanning at the first selection. This increases work per path without
emulating 7,680 different camera files. The JPEG source check and RAW
pressure changes were present in both arms. This run preceded the change
to prepared tile order.

| Across 90 zooms per arm, ms, P50 / P95 / max | A · No scan | B · Scan |
| --- | --- | --- |
| Response with a base, 87 | 22.65 / 27.60 / 35.68 | 22.37 / 26.02 / 39.84 |
| Focus and viewport | 329.71 / 771.10 / 1000.15 | 346.32 / 774.52 / 1006.28 |
| Immediate, 24 | 310.55 / 657.38 / 666.75 | 318.37 / 654.14 / 682.67 |
| 50 ms, 24 | 427.33 / 771.10 / 772.75 | 413.64 / 774.52 / 775.00 |
| 150 ms, 21 | 411.05 / 996.95 / 1000.15 | 422.12 / 989.90 / 1006.28 |
| 500 ms, 21 | 21.87 / 182.31 / 211.31 | 22.18 / 195.64 / 213.36 |
| Full ready at input | 13 | 15 |

| Session order | A | B |
| --- | --- | --- |
| First response, ms | 104.30, 106.91, 103.65 | 106.18, 104.21, 104.99 |
| First viewport, ms | 425.17, 426.03, 433.64 | 436.86, 432.50, 425.52 |
| Foreground duration, ms | 18132, 17895, 18041 | 18070, 18274, 18182 |
| Simulated intervals above 50 ms | 3, 3, 2 | 4, 3, 3 |
| Peak RSS, MiB | 3202, 3212, 3164 | 3110, 3064, 3047 |
| Peak footprint, MiB | 3835, 3857, 3867 | 3895, 3916, 3888 |
| User and system CPU, s | 26.79, 26.72, 26.62 | 46.53, 45.60, 45.63 |
| Completed registry reads, MB | 560.36, 569.89, 560.36 | 560.72, 560.76, 551.48 |
| P95 registry read, ms | 3.848, 2.254, 4.502 | 3.997, 2.048, 3.401 |

All three scans indexed every path by 1548, 1483 and 1514 ms. Embedded
tag reads started at 3560, 3140 and 3185 ms. The last progress events
observed before draining reported 2780, 2939 and 2900 embedded reads.
All 7,680 completed at 28.56, 28.10 and 28.04 s. The remaining drain was
10.49, 9.83 and 9.85 s. The counters include only published progress.
The registry excludes direct decoder and scan I/O. Process totals include
staging, drain and teardown. Selection 27, `2043.ARW`, was slowest in
all six sessions. The extra 3.42 ms at viewport P95 and the slower
500 ms group do not justify raising background concurrency.

The combined output streams placed five complete frame records and
one response inside other diagnostic lines. The strict reader rejected
B3. Preserve the captures and separate those six intact records at
their original field names in copies. B3 selection 3 reported 23.57 ms,
with independent input and response trace times 1,218,863 and 1,242,432 µs.
All 540 observed response, focus and viewport times matched the stage
trace within 0.037 ms. The report reader was not relaxed. Capture streams
separately on subsequent runs. All sessions ended with zero UI and read
leases and zero trace drops. These offscreen results leave window timing,
sustained indexing, model inference and other media open.

## Between missing tag branches

On December 30 a manual scan checked foreground work before reading
the list of missing branches. A single parent could then require many
path checks and separate commits. Check again before each unprotected
candidate, using the scan's existing 8 ms slice. Resume with a fresh
cancellation and filesystem check. A registered root inside the branch
continues to protect it. Keep the root revision check in the transaction.

The isolated regression `tag_scan_yields_before_rechecking_each_missing_branch`
seeds two missing directories. Both checkpoints can acquire the writer,
slot table and both persistence fences. At the second checkpoint one
commit is visible. Recreate the other directory before resuming. Only
that directory retains its snapshot. The continuous browsing, pause,
shutdown and retry controls passed. This checks where the scan can
yield. It does not establish an improvement in frame timing.
