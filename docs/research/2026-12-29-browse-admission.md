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
