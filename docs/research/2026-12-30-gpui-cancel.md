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
