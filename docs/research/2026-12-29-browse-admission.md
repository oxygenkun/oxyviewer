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
