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
