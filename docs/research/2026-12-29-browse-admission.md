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
