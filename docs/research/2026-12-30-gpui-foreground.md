# GPUI browsing with background work in progress

## Reading summaries during a tag scan

The [first cache](2026-12-30-gpui-delivery.md#reusing-a-vocabulary-between-batches)
recounted every assignment after any database commit. The new regression
`summary_vocabulary_survives_scans_but_observations_stay_fresh` reproduced
this with just one embedded observation from another connection.

The [tag schema](../../crates/oxy-core/src/tags/schema.rs) now records
a single revision for the two tables read by `list_tags`. All inserts,
updates and deletes advance it in the same transaction, including those
from a second connection. Rolling back also rolls back the revision.
The browse tree has a different dependency set. A change to assignment
time or sibling order must reach the picker even when the tree stays put.
The [reader](../../crates/oxy-core/src/tags.rs) checks that revision in
the same snapshot as the assignments and embedded versions for this page.
Only the ordered vocabulary and its lookup index are shared. The last
consumer still controls their lifetime.

Run `summary_vocabulary_cost` through the [short checks](../PERF_E2E.md#网格与胶片栏快速检查).
Each run used a new temporary file on the same M1 Mac, with 1,000 tags
and 100,000 synthetic assignments. After the first batch and 32 warm
batches, commit one new nonempty observation before each of 32 more
batches. Each batch reads 32 distinct photos. Finally update assignment
times for one tag and verify the changed last use. The table shows ms
from two ordinary Cargo test binaries in execution order. The scan
columns time the reads only. Setup includes the bulk insert and commit.

| Revision checked | Setup | First | Stable median | Scan median | Scan P95 | Slowest scan read | Sum of 32 scan reads | After assignment edit |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Whole database | 542.88 | 62.47 | 0.168 | 60.382 | 60.939 | 61.937 | 1934.30 | 60.23 |
| Picker inputs | 583.64 | 62.05 | 0.171 | 0.178 | 0.238 | 0.285 | 6.00 | 60.84 |
| Whole database | 606.54 | 62.30 | 0.172 | 60.599 | 64.792 | 66.414 | 1953.66 | 60.44 |
| Picker inputs | 551.45 | 61.09 | 0.176 | 0.174 | 0.193 | 0.275 | 5.74 | 60.82 |

This removes repeated aggregation during unrelated writes. The extra
trigger runs once per changed picker row. Setup was slower in the first
pair and faster in the second, so its cost is unresolved. A cold read or
a change to effective assignments still needs a full aggregation. These
measurements describe worker latency. They do not qualify window timing.

The populated schema-2 fixture reopens twice and checks that the existing
assignment, root, picker count and pending mirror survive initialization
and cache clearing. A pinned WAL reader retains its prior vocabulary
through a concurrent edit. After the snapshot closes it sees the updated
usage time, order and count. The in-memory store uses the same rule.

In Release the new reader took 28.02 ms for the first batch, 0.066 ms
and 0.075 ms at the median on stable and interleaved batches and 25.21 ms
after the assignment edit. The earlier table uses a different build.

### Scanning 200 real JPEG paths

On APFS, stage two directories of 100 different camera JPEGs with the
same photos repeated in the child directory. Each path has an adjacent
XMP with the same hierarchical tag. Use independent copies and a new
profile per run. The ordinary test binaries both timed out at the
8 s deadline on the first scan, including a repeat. Preserve those
failures. Run `tag_scan_real_fixture` in Release for the full fixture.

| Release run | Sidecars (ms) | Total first scan (ms) | Rescan (ms) | Tagged | Failed |
| --- | ---: | ---: | ---: | ---: | ---: |
| First | 207.42 | 6964.96 | 19.01 | 200 | 0 |
| Same files | 127.23 | 6241.38 | 32.76 | 200 | 0 |
| Same files, system counters enabled | 107.79 | 2587.91 | 15.17 | 200 | 0 |

All rows use the new revision. OS file caching varied, so they cannot
establish a change in scan time. The middle run completed the checks but
the timing wrapper could not read system counters. The final run used
the native environment and recorded 62,805 page faults. Each rescan
used its own first scan's committed observations.

A separate Release parser probe read the top-level 100 files (1,195 MiB)
and produced 18,890 tags. The first pass took 2882 ms including 2824 ms
locating segments and parsing the documents, with 19 ms extracting tags.
The same mapping strategy took 317 ms after two further passes. A fresh
APFS copy per mode gave 2560 ms with a sequential access hint, 2681 ms
without a hint, 2788 ms requesting the first MiB and 2342 ms combining
the hints. One pass each is inconclusive. No hint was enabled. Stopping
at the first scan would miss [metadata between JPEG scans](../../crates/oxy-metadata-parser/src/jpeg.rs).

## Before the first eviction

[Maintenance](../../crates/oxy-core/src/resources/cache.rs) checks the
foreground before opening the cache. Enumeration and sorting happen
between that check and the first exclusive deletion lock. A foreground
read that started in the meantime could previously contend with up to
32 candidates. If the gate was idle at open and busy at the first
candidate, wait for at most one quiet period (300 ms). When already
busy at open, keep the first batch admitted. Subsequent checks remain
32 candidates apart. No lock is held during the wait. Explicit settings
changes and manual clearing keep their prior behavior.

`background_prune_rechecks_new_foreground_reads_before_first_deletion`
puts one real staging file over a private test limit. It starts a
foreground read in the admission callback before the first exclusive
lock and stops only the gate. The gate cancels the pass with the
file intact while the runtime is still live. The continuous reader
case completes all 33 candidates. The [media tests](../../crates/oxy-media/src/cache/store.rs)
also cover a second cache instance taking a lease, a changed generation and
manifest repair after cancellation. This verifies a place to yield.
The remaining effect on real mixed-workload zoom latency is unmeasured.

## Sharing compressed bytes while waiting

GPUI's [selected Full worker](../../apps/desktop-gpui/src/loupe/full.rs)
and its [neighbor](../../apps/desktop-gpui/src/loupe/warm/decoding.rs)
used to retain both copies of the compressed JPEG until decode completed.
After validating the identity, comparing all bytes, confirming the
selection generation and obtaining the only claim, Full replaces its
input with a reference to the neighbor's bytes. This happens outside
the locks, before releasing the producer object and waiting for pixels.
A disconnected producer leaves a complete, validated fallback. A live
Fit reader keeps its original allocation until its own work completes.

The [handoff tests](../../apps/desktop-gpui/src/loupe/warm/recent.rs)
check the old input's weak reference while the selected worker waits.
An exclusive copy is gone at that point. In the shared case Fit can
still read its original bytes. Dropping Fit then releases that copy,
and disconnecting the producer leaves the replacement readable. A
rejected second claimant keeps its own input. Cancellation and changes
to the source and selection still reject stale pixels.

Two pairs of Release GPUI windows on the M1 used the [five selections](2026-12-30-gpui-return.md#joining-a-developed-jpeg-on-the-way-back)
2043.ARW, D850 TIFF, Z50 JPEG, D850 TIFF and 2043.ARW. Run
`gpui-perf.mjs zoom 1` with preview and lease traces, followed by
`scroll 1` on 100 different local JPEGs. Each invocation uses a fresh
profile. The builds also include other changes to browsing and caching.
Times below are ms. The input interval spans FullBytesReady to
FullPixelsReady on the last photo, including the comparison. The
actual sharing interval is shorter.

| Build | Viewport per selection | Last response | Input interval | Zoom RSS MiB | Grid first | Grid warm | Warm P95 / max |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Previous A | 1672 / 233 / 183 / 17 / 149 | 15.60 | 89.95 | 1469.9 | 138.34 | 5141 | 33.36 / 45.55 |
| Shared B | 1660 / 367 / 167 / 17 / 166 | 15.56 | 118.79 | 1190.7 | 138.91 | 5272 | 16.68 / 16.70 |
| Shared C | 1715 / 50 / 183 / 17 / 166 | 15.60 | 105.25 | 1163.9 | 139.26 | 4356 | 16.68 / 16.69 |
| Previous D | 1515 / 50 / 167 / 17 / 166 | 15.62 | 107.39 | 1191.4 | 147.00 | 4614 | 16.68 / 16.70 |

Every last photo had both `handed_to=5` and `predecoded=joined`. Each
compressed input held 19,898,689 bytes. Both copies are still needed
during the comparison, so the worker lifetime change does not establish
a lower process peak. All zoom traces reported zero dropped events.
Every grid kept all 100 images with no repeat requests or errors. Every
run released its UI leases and reads. A's slow scroll and B's second
viewport did not repeat in the reversed pair. The groups are too small
to qualify zoom timing or a frame rate gain.

## XMP buffers in the reader queue

The [previous path count](2026-12-30-gpui-delivery.md#summary-reads-awaiting-a-worker)
admitted another 32 photos while a single large XMP packet waited for
the ordinary reader. [Core](../../crates/oxy-core/src/resources/metadata.rs)
now counts the allocated capacity of each pending sidecar or embedded
packet. Priority changes and new waiters on the same request add no
bytes. Dequeue, cancellation by scope and shutdown remove the charge.
The queue lock covers integer accounting. Discarded requests and wake
callbacks are released outside it.

The [GPUI worker](../../apps/desktop-gpui/src/inspector/management.rs)
checks for more than 256 KiB before each ordinary warm path. It reads
tags for the submitted prefix only. On delivery the cursor moves back
to the first deferred photo, preserving previously visited gaps and any
new scan reset. Batches containing selected, visible, filter, retry or
committed edit work keep their prior admission. A batch can still leave
more than 32 paths queued. Wake when both thresholds are satisfied, or
on shutdown. One oversized packet may enter an empty queue. Active
reads, other sources and the current submission can exceed this budget.

The [short tests](../PERF_E2E.md#网格与胶片栏快速检查) hold one background
reader and queue a single 262,145-byte sidecar. The next warm request
yields. A visible join keeps the same charge. Selection still completes,
scope change and dequeue both wake the current view, and the final
projection has rating 4. Separate tests cover a large backing buffer
with a short payload, 64 positions with gaps, a new visible item during
the wait, a scan restart and an edit arriving after dispatch.

One Release window per build ran `gpui-perf.mjs scroll 1` with preview
and lease tracing on 100 different local camera JPEGs. Each photo had
a 262,145-byte XMP with a rating of 4 and trailing whitespace. Use a
new temporary profile per run. Both windows reported inactive and
nominal thermal state. Times below are ms.

| Check | First grid callback pair | Summaries near 3 s | Warm | Warm scroll P95 / max |
| --- | ---: | ---: | ---: | ---: |
| After the batch | 222.11 | 48 | 5505.65 | 33.36 / 33.37 |
| Before the next ordinary path | 138.93 | 71 | 5039.05 | 33.35 / 33.38 |

Both finished the warm pass and retained 100 thumbnails without a
repeat request, error or remaining UI or read lease. The second build
also reported additional page and frame timestamps. This pair checks
completion. It does not measure queue peaks or qualify active 60 Hz
or 120 Hz scrolling.

## Placing the scan on another volume

Using a different system temporary directory also relocates the
database and cache. The [offscreen replay](../PERF_E2E.md#放大时并行索引和标签扫描)
can now place only the scan copies under a chosen parent. Before timing,
it compares the first staged file with a probe in the profile data
directory and each foreground file in selection order. Only the
relationships enter the report. The scan root lives through Core
shutdown. The completion footer requires successful cleanup.

One macOS Release run per row used the two camera JPEGs from the
procedure, without hard links. The second volume was an APFS image
on the same local SSD. In the last row only the second foreground
file was also on that image. All times are ms. The last two columns
measure the viewport layer callbacks after inputs scheduled at 0 and
50 ms.

| Scan parent and mode | Profile | Photos | Index | Tags | Canon | Sony |
| --- | --- | --- | ---: | ---: | ---: | ---: |
| Default scan | Shared | ss | 497.31 | 510.02 | 419.61 | 277.31 |
| Custom control | Shared | ss | — | — | 418.74 | 278.80 |
| Image control | Separate | dd | — | — | 415.60 | 280.06 |
| Image index | Separate | dd | 497.50 | — | 436.44 | 278.83 |
| Image scan | Separate | dd | 490.74 | 332.54 | 424.84 | 278.14 |
| Image scan, mixed inputs | Separate | ds | 495.00 | 496.77 | 421.25 | 279.08 |

Each `s` means shared with the scan, `d` separate and `u` unknown.
All 12 selections completed. The first layer on the initial photo took
92.84–98.46 ms. The longest simulated frame interval was 43.23 ms.
The three tag scans each reported both files by zoom exit. All six
processes finished without UI or read leases. The sibling file survived
and the temporary image was unmounted. These checks establish placement
and cleanup only. Separate physical devices, removable media, SMB scan
writes and display latency remain unmeasured.

## Releasing the HIF frame after encoding

The [cache writer](../../crates/oxy-media/src/pipeline/heif/artifact.rs)
now takes the [session's](../../crates/oxy-media/src/heif_service.rs)
reference to the original or shared display frame. It releases that
reference as soon as JPEG encoding ends. The writer needs only the
staged JPEG during validation and publication. Unread display regions
keep their own references. The one-second dwell, write permit, source
check and cache generation fence are unchanged.

The [short checks](../PERF_E2E.md#网格与胶片栏快速检查) observe the first
cancellation check with a nonempty staged JPEG. An exclusive frame
has no owner left. A shared frame has just its simulated reader.
Validation failure and cancellation both discard the staged file.
The eight focused checks also include a Metal display session and a
source replacement during the dwell.

One GPUI Release `--quality` process per version used the same M1 Mac
and `DSC00449.HIF` with sharpening disabled. The 4672 × 7008 RGBA
frame occupies 130,965,504 bytes. The previous writer kept it through
commit. The new one no longer does. Encoder timing includes release
of the writer's reference. The separate commit timer excludes earlier
validation.

| Writer | Encode (ms) | Commit (ms) | Process peak footprint (bytes) |
| --- | ---: | ---: | ---: |
| Borrow frame | 229.29 | 25.28 | 1,675,724,984 |
| Release after encoding | 225.23 | 31.41 | 1,521,764,464 |

Both runs delivered 140 native tiles and 35 on cache revisit.
The native versus cached mean absolute RGB errors were identical
at 0.896, 0.768 and 0.992 on the 0–255 scale. All 40 coverage and
readback checks per run reported zero mismatches. The process includes
other workspace scenes. This pair establishes pixel equivalence and a
shorter lifetime for the writer, with insufficient samples for a peak
memory or latency claim. Windows needs its own measurement. Tile
assembly and compressed tile stitching use a separate path.

## Metal buffers for HIF sharpening

The [macOS shader](../../crates/oxy-media/src/backends/apple_image_io/sharpen.metal)
now saves the original weighted luma of each pixel before updating
its own copy of RGBA in place. The two [ordered passes](../../crates/oxy-media/src/backends/apple_image_io/sharpen.m)
need five temporary bytes per pixel, down from eight. For Sony 449
that is 163,706,880 bytes instead of 261,931,008. If either pass fails,
the original is untouched and the existing CPU path still works.

On an M1 Mac the bytes matched the CPU result for 1 × 1, 1 × 31,
31 × 1 and two concurrent images of 517 × 523 and 523 × 517 pixels.
The tests cover transparent white, opaque black and boundaries at
16 and 512. The native 449 test also checked frame sharing and
cache identity.

Use fresh profiles with the Release GPUI atlas, preview and lease
traces, ImageIO and sharpening on. Compare the original shader (A)
and the luma buffer (B) before the zoom delivery change. Replay
`DSC00449.HIF`, `DSC00511.HIF` and `DSC00526.HIF` at 0, 50 and 150 ms.
In the [window replay](../PERF_E2E.md#选择后立即放大) on a 60 Hz
screen, reverse the files on even pairs. Program order was AB, BA,
BA, AB, AB, BA. Each row shows A → B for process peak RSS and the
first photo. Start measures selection to the first native attempt.
The [decode timer](../../crates/oxy-media/src/heif_service.rs) ends
before sharpening. Publication includes sharpening. Response and
viewport start at the zoom input.

| Pair | First | Peak RSS (MiB) | Start (ms) | Decode (ms) | Publish (ms) | Response (ms) | Viewport (ms) |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 449 | 1406.22 → 1314.39 | 21.68 → 99.02 | 552 → 651 | 74 → 41 | 127.79 → 259.54 | 677.80 → 818.22 |
| 2 | 526 | 1381.70 → 1248.83 | 11.12 → 8.80 | 306 → 517 | 46 → 50 | 114.73 → 128.63 | 398.07 → 595.30 |
| 3 | 449 | 1378.81 → 1250.81 | 16.09 → 301.00 | 298 → 343 | 40 → 40 | 157.30 → 314.89 | 373.50 → 714.87 |
| 4 | 526 | 1387.27 → 1258.52 | 16.14 → 14.95 | 302 → 302 | 44 → 46 | 114.87 → 113.95 | 381.55 → 397.29 |
| 5 | 449 | 1374.92 → 1251.64 | 13.66 → 14.90 | 564 → 303 | 42 → 43 | 115.72 → 115.36 | 649.06 → 382.04 |
| 6 | 526 | 1378.98 → 1254.06 | 18.89 → 11.93 | 301 → 301 | 51 → 42 | 116.92 → 129.84 | 399.74 → 379.83 |

All 36 deliveries shared 130,965,504 bytes each. No trace entries
were dropped and no leases remained. Peak RSS fell in all six pairs.
The first four viewports took longer. The three largest increases
coincide with extra time before the shader, and pairs 5 and 6 went
the other way. Keep the memory reduction. Repeat first-photo timing
with matched startup conditions at the release gate. Reconsider the
change if a slowdown persists.

In a separate offscreen run, alternate AB and BA six times and
reverse the files only in pairs 5 and 6. The sampled Metal device
peak fell from 529.72 to 436.05 MiB in every pair. Median peak RSS
fell from 1458.18 to 1222.28 MiB. These readings can overlap. First
viewport times in ms were 315.69 → 336.85, 311.77 → 435.21,
302.81 → 286.70, 290.82 → 284.20, 305.15 → 297.56 and
291.51 → 285.29. In pair 2 the callback followed a complete layer
by 131.30 ms. The wait did not recur in the next four pairs.
Neither experiment establishes a latency improvement. Windows
requires a separate [backend check](2026-12-30-browse-platforms.md).

For each of those 36 offscreen selections, compare the first sample
at the largest `metal_bytes` with `FirstTileMerged` on the trace clock.
Every sampled peak came 14.489–43.551 ms before that merge, with zero
tile bytes, 11,599,872 atlas bytes and 7,186,560 logical image bytes.
A reached 555,450,368 bytes on 18 selections. B reached 457,228,288
on 17 and 424,476,672 on the second photo in pair 3. All 36 last
samples followed `FullMerged` and held 130,965,504 tile bytes,
15,826,944 atlas bytes and 297,730,048 Metal bytes. The first sample
after each of the 24 switches had zero tile bytes and 19.06–62.03 MiB
of Metal allocation. The measured difference is concentrated before
tile delivery. Sampling can miss a short peak. Device allocations
cannot establish physical residency or process RSS.

## One tag edited between grid batches

The GPUI grid keeps a vocabulary while the user adds or removes one
tag on one or more photos. Each effective assignment changes the picker
revision. Previously the next batch recomputed statistics for every tag.

The [tag service](../../crates/oxy-core/src/tags.rs) checks both ends
of that transaction when a reader still holds the vocabulary. Only
a successful commit can associate the changed tag with the previous
revision. Only a matching read snapshot may refresh that one tag. Read
its count and most recent use from the effective assignments, preserving
independent sources and the old reader's view. A tree edit, an intervening
assignment transaction, a missing reader or an unrelated revision falls
back to the original aggregate. No change to the schema or mirror queue.

An alternative was to force a table scan for all statistics. A separate
SQLite 3.55.0 experiment used two connections in WAL mode, 100,000 rows
and 1,000 tags. Change the timestamp for one tag before each pair.
Alternate the query order in ABBA order for 12 pairs in each layout.
The median fell from 28.764 to 23.328 ms for interleaved assignments.
It rose from 10.803 to 19.997 ms for contiguous assignments and from
15.273 to 21.260 ms with 90% concentrated on one tag. The forced scan
lost all 12 comparisons in each of the latter layouts. Keep the index
and let SQLite choose the plan.

The [Release check](../PERF_E2E.md#网格与胶片栏快速检查) reused the interleaved
fixture on local APFS. Alternate adding and removing tag 1 on a photo
already carrying tag 2. For each of 12 edits, read 32 summaries with
the live vocabulary first. Then clear only the weak cache in the test
and repeat the same read. The table includes the Rust work to construct
and return the summaries. It excludes writes, assertions and UI work.

| Read after the edit | First (ms) | Median (ms) | Slowest (ms) | Total (ms) |
| --- | ---: | ---: | ---: | ---: |
| One tag | 0.441 | 0.403 | 0.487 | 4.928 |
| Full aggregate | 27.683 | 27.339 | 31.808 | 333.195 |

All tag definitions, order, counts, timestamps, per-photo IDs and
embedded versions matched. The first cold batch took 27.771 ms. A
direct database edit outside the tracked operation still required
28.815 ms. The benchmark ran during another build and used a fixed
order. It establishes a reduction in reader work for a single verified
edit. Other checks covered a pinned WAL reader, edits by a second
connection on both sides of a write, duplicate assignments, a missing
tag and multiple edits before the next batch.

A second invocation of the same Release test binary took 1.21 s.
System load was higher, with a one-minute load average of 18.19 just
after the run. Keep it separate. All 12 pairs still matched. The first
read, median and maximum in ms were 0.538, 0.451 and 1.131 for a
single tag and 149.368, 35.595 and 149.368 for a full aggregate.

## Core admission in matched window samples

The [paired report](../PERF_E2E.md#网格与胶片栏快速检查) previously allowed
two different Core outcomes into one timing distribution even with
identical first layers and decoded preview reuse. Keep the outcome
for each side of each pair, for both the base request and the selected
Full. A hit refers to a current Core projection. A new producer can
still find an artifact on disk. Direct TIFF and HEIF sessions use
their validated timelines. Untracked or ambiguous outcomes stay
unknown.

Check the saved windows with an explicit zoom scenario and a complete
trace. There were 1,219 inputs across 247 sessions. To locate mixed
groups, hold the file list, input position and delay, base, Full,
first layer, preview reuse and predecode state fixed. Of 130 such
groups, 18 contained multiple admission outcomes.

| Format | Mixed groups | Inputs | Observed admission |
| --- | ---: | ---: | --- |
| JPEG | 9 | 60 | Full hit in all 60. The base hit in 49 and was enqueued in 11. |
| TIFF | 9 | 124 | 103 direct strip sessions, 12 Full enqueues and 9 Full hits. |

Recompute three pairs of saved 30-photo mixed windows. All 90 pairs
retained the same individual times and deltas. The 15 groups became
20. In particular, JPEG at 150 ms previously had one group of 18.
In three pairs both base requests hit. In 15 both were enqueued.
All 36 Full requests hit. Keep the two sets of raw samples separate.
The 30-operation and three-session thresholds apply after splitting.

Across 366 saved reports including older captures, all existing
single-report fields matched on 3,729 zoom inputs after excluding
the two added fields. One mock report with incomplete events still
failed. This is an archive compatibility check. The sample count
does not establish independent performance trials.

## XMP held by active readers

The [pending queue check](#xmp-buffers-in-the-reader-queue) had a gap
after a worker claimed a request. With a path gate held, an empty queue
and a 262,145-byte sidecar still held by the reader, the next ordinary
warm request was eligible. The new assertion failed on that path.

Keep each admitted packet charged through processing, including late
upgrades and the requeue of stale detail waiters. Drop the worker's
reference before returning the bytes. A request discarded before
claim still gives up its charge on removal. The count limit applies
only to pending paths. The byte limit includes both readers. A request
without a packet needs no extra lock on completion. The thresholds
apply to the next ordinary warm request. An individual packet, a read
under construction and priority requests can still exceed them.

With the same gate held, ordinary warming now waits. Completion wakes
the view after release. Shutdown wakes it even while the path is
blocked. After the worker exits the charge is zero. The [focused checks](../PERF_E2E.md#网格与胶片栏快速检查)
also cover selection with a busy reader, scope changes, promotion and
invalidation.

One Release `gpui-perf.mjs scroll 1` window per version used the same
100 camera JPEGs with distinct file sizes and a 262,145-byte rating-4
XMP beside each private copy. Use a fresh profile per window, preview
and lease tracing, a local SSD and the 60 Hz display. Both windows
were active with nominal thermal state.

| Charge until | First grid callbacks (ms) | Warm (ms) | Warm intervals | P95 / max (ms) | Peak RSS (bytes) |
| --- | ---: | ---: | ---: | ---: | ---: |
| Dequeue | 258.84 | 3158.92 | 13 | 16.68 / 16.69 | 463,536,128 |
| Reader release | 139.58 | 2456.22 | 48 | 16.68 / 16.69 | 463,978,496 |

At the progress check both windows reported 100 thumbnails, 100
summaries and no outstanding summary read. Neither had a repeat,
error, dropped trace entry, interval over 50 ms or remaining read or UI
lease. The first check overlapped compilation, with one-minute system
load averages of 8.67 and 3.93 at launch respectively. Keep this as
a completion check. Only the controlled test establishes the admission
change. It sets no bound on process memory.

## The current photo during metadata retries

The [first tag-only slot](2026-12-29-gpui-stages.md#rereading-tags-on-the-current-photo)
was still unavailable when explicit metadata retries filled the batch.
Reproduce with 4,096 synthetic paths after the initial pass. Select
the last photo in Loupe, outside the filmstrip viewport. It needs a tag
refresh. Queue retries for the first 4,095 photos, then repeat with all
4,096 in the retry set.

In both cases the selected photo moved from batch 64 to batch 1. Keep
the first 32 visible or sequential requests, if present, then admit the
current photo before filling the remaining places with retries. A retry
already includes the tag read. A tag-only change requires no new metadata
request. All paths were included once across 64 batches of 64 in each
case. The [GPUI test](../../apps/desktop-gpui/src/inspector/management/tests.rs)
also exercises 64 pending retries and a tag change on photo 96. In the
grid with the photo off screen, all retries stayed in the first batch.
In Loupe, only retry 64 waited for the next batch.

The [focused checks](../PERF_E2E.md#网格与胶片栏快速检查) included newly
visible rows, restarting a filtered pass, a second edit after dispatch,
scope changes and waking a paused reader. The 16 tests took 0.27 s
after compilation. The batch numbers measure admission order. They
exclude storage time and presentation.

As a separate check, run one active 60 Hz Release window on the same
100 distinct camera JPEGs per version, earlier version first. Use a
fresh profile and trace preview work and leases. Both retained 100
thumbnails. Warm scroll P95 was 16.68 ms in both windows, with maxima
of 16.69 and 16.70 ms. No repeat, error, interval over 50 ms or open
read or UI lease remained. First grid callbacks took 236.95 and
154.42 ms, warm-up 5,570.50 and 4,487.91 ms and peak RSS was
488,308,736 and 506,003,456 bytes. This ordinary browsing check
did not inject failures. One pair with uncontrolled file caches
cannot establish a change in speed or memory use.

## Repeated changes to the first paths

A [bounded GPUI inbox](../../apps/desktop-gpui/src/inspector/management.rs)
used to start at the first path in sort order on every turn. In the
[regression](../../apps/desktop-gpui/src/inspector/management/tests.rs),
queue 255 paths starting with z, one selected photo and 255 paths
starting with a. Provide both a mark and a tag change for each.
After every turn, update the selected photo and all 255 early paths
again. The old second turn delivered none of the 255 waiting paths.
The same pattern can repeat while updates continue.

Keep the unserved paths together across turns. Replace a pending
revision in its own group. Each turn admits the selection from either
group first. It uses any remaining room for waiting paths, then new
ones. Only the admitted prefixes need combining. Each channel still
uses one budget of 256 paths or 128 KiB. A single oversized item can
still occupy its turn. Ordinary work requires some remaining capacity.

All 255 waiting paths now arrive on turn two. A newer revision followed
by a stale one kept the newer mark. Turn three delivered the latest
early revisions. All four turns included the selected photo. A separate
test changed selection between the two groups with half-budget colors,
checking that both groups shared the byte limit. In the isolated
512-path edit window, 515 refreshes arrived in 1,103 ms and no worker
was left waiting for a receipt. These checks exercise order and
accounting, independent of display timing.

### What the two-photo scan exercised

In Release on the same M1, open the 800D and A7R IIIA JPEGs in that
order at 0 and 50 ms. Stage 256 links per input on the same volume
for indexing and tag reads. Run the old binary (A), then B with the
queue change, followed by B and A. Each process used its own profile.
No dropped trace entries or outstanding read or UI leases remained.

| Version | Directory event (ms) | First viewport (ms) | Second viewport (ms) | Foreground (ms) | Tags (ms) |
| --- | ---: | ---: | ---: | ---: | ---: |
| A | 3.36 | 544.79 | 422.76 | 1267.73 | 1881.47 |
| B | 338.11 | 804.60 | 726.47 | 1849.69 | 2437.75 |
| B | 318.37 | 1104.48 | 1677.19 | 3144.64 | 2710.19 |
| A | 4.26 | 951.97 | 1079.49 | 2352.90 | 2100.03 |

Both B runs were slower. Compilation overlapped the first A run and
system load was variable. More importantly, this version of the
[offscreen setup](../../apps/desktop-gpui/src/diagnostics/offscreen.rs)
observed the Core event stream without starting the UI tasks that
receive the selection and drain the inbox. The new scheduling order
in `Inbox::take` was never exercised. Keep these figures for the
scan investigation. They cannot compare delivery policies.

A separate B then A window check without the scan ran both receivers.
The first viewport took 720.92 and 805.35 ms, the second 533.32 and
433.32 ms respectively. This small input does not force a backlog.
Keep the change for progress in the controlled test. Concurrent
window latency remains unverified.

As system load fell, repeat the same old probes in BA, AB order.
The first viewport measured 503.61, 522.71, 432.92 and 430.49 ms,
with directory events at 4.62, 318.61, 306.06 and 328.17 ms.
The second viewport still took longer on B in both pairs
(451.05 vs 316.90 ms, 375.83 vs 301.15 ms). The first B run had
167 embedded reads reported at exit. The last had zero. The second
photo variation remains unresolved. All eight replays predate the
UI receiver change below.

## Counting UI delivery during a scan

The [offscreen replay](../../apps/desktop-gpui/src/diagnostics/offscreen.rs)
now starts both window receivers for control, index and scan. Capture
the counters once when the last foreground step finishes, before the
background drain. Count accepted selected projections separately from
inbox batches, marks and tag changes taken by the UI. An event may
reach both paths. A batch can include progress or a path outside the
current selection. These counts measure delivery, not pixel visibility.

Run each mode once with the same two local JPEGs, 256 paths per input,
fresh state, atlas, preview and lease tracing. The load had fallen by
this point. Keep the following runs separate from all earlier replays.

| Work | UI selected / batches / marks / tag changes | First viewport (ms) | Second viewport (ms) | Foreground (ms) | Index (ms) | Tags (ms) | Drain (ms) |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Control | 1 / 2 / 2 / 0 | 427.17 | 292.82 | 989.48 | — | — | — |
| Index | 1 / 4 / 3 / 0 | 434.76 | 279.06 | 988.35 | 510.75 | — | 0 |
| Index and tags | 1 / 4 / 3 / 0 | 426.78 | 310.36 | 1029.92 | 515.96 | 1679.20 | 649.28 |

At foreground exit, Core reported 175 embedded reads in the scan.
The UI had received no individual tag changes. The background root
contained staged copies. A scan of 512 paths does not force 512 UI
changes. All sessions ended with zero outstanding leases and no
dropped trace events. The [report](../PERF_E2E.md#放大时并行索引和标签扫描)
preserved all eight older results and rejected mixing old and new scans.

For a repeatable backlog, the isolated [GPUI window test](2026-12-30-gpui-focus.md#a-focus-tile-queued-before-layout)
queues 513 tag changes including the selected photo. The first batch
delivers 256, including that photo. With the other 257 still pending,
the draw already includes the center tile and four others. Add 255
more changes and let both tasks finish. The UI has taken all 768
updates and all seven tiles, with no wake left queued. This checks
delivery under overlap without making a display timing claim.

## Reading a selected file after a projection hit

The ordinary preview worker enters Core's foreground gate, then
leaves a 300 ms quiet period for nearby work. A projection hit can
skip the worker. The selected GPUI Fit or Full consumer can still
need a file read after that quiet period. This is a separate question
from whether the compressed input is still alive. Keep the existing
weak-reference and source-validation rules.

Recompute three previous 60 Hz Release windows from the
[eleven-photo sequence](2026-12-30-gpui-focus.md#waiting-zooms-in-the-eleven-photo-sequence).
For GFX 50S II at position 11, match the Full hit, read token, file
read, unpin and last preceding media job end. In the three windows
the Full reads began 389.411, 390.939 and 401.090 ms after that
job end. They copied 27,664,613 bytes in 0.986, 1.022 and 1.303 ms
respectively. In the last window job 143 ended at 3,756,578 µs.
The hit at 4,157,611 µs led to a new read of resource 26 with token
64, unpinned by 4,159,001 µs. A mapped read measures bytes copied.
Physical device traffic and other users of the gate remain unknown.

[Core](../../crates/oxy-core/src/resources/service/loupe.rs) now
uses the existing foreground gate during cancellable materialization of
a selected file. Guard acquisition and release do not hold the gate's
mutex across I/O. Leave the gate after the copy and source check, before
decoding. This continuation does not start another quiet period.
Encoded memory, overlap with an already shared input, thumbnails and
prefetch keep their earlier paths. Background batches already admitted
continue to completion.

The isolated cache test loads a real PNG, waits for the original quiet
period and confirms the second request has the same revision and
resource. Its copy callback sees a busy gate. Success, cancellation
and source replacement all leave the gate idle immediately. A second
test checks that copying encoded memory leaves the gate idle throughout.
Both completed in 0.40 s including the initial quiet period.

### Four photos with and without background work

Use Sony RX0, RX0 II, Canon 800D and GFX 50S II in this order, with
tracing and lease tracing on, sharpening off and a fresh profile
per run. For the [offscreen scan](../PERF_E2E.md#放大时并行索引和标签扫描)
set the repeat count to 200. Prepare 800 temporary paths on the same
SSD before each run. The last photo has a 500 ms nominal zoom delay.
In all three runs its Full hit again required a 27,664,613-byte file
read. All times below are ms.

| Background | Last job end to Full read | Full read | GFX response / viewport callback | Last selection ended | Index done | Tag scan done |
|---|---:|---:|---|---:|---:|---:|
| None | 424.013 | 2.961 | 19.89 / 465.99 | 2354.404 | — | — |
| Index | 480.901 | 2.593 | 20.21 / 498.46 | 2326.674 | 843.516 | — |
| Index and tags | 415.473 | 2.913 | 19.83 / 419.88 | 2186.264 | 851.899 | 4966.618 |

The latest progress event at the end of the foreground sequence
reported 149 paths in the embedded metadata phase. It finished after the foreground ended. The index had
already finished before the final read. All three runs drained UI and
read leases with no lost trace rows. These measurements check
continued progress. They cannot attribute a timing change to the
short guard or establish behavior on a removable disk or a share.

### Four-photo window comparison

Keep the same four foreground photos on a 60 Hz Mac without a manual
scan. A is the previous Release build and B includes the file guard
and the [grid change](2026-12-30-gpui-focus.md#scrolling-away-while-a-selected-reply-is-pending).
Run BA, AB and BA. Each cell shows the viewport callback A → B in
ms from zoom input. Focus and viewport callbacks coincided.

| Order | RX0 | RX0 II | 800D | GFX 50S II |
|---|---|---|---|---|
| BA | 375.67 → 394.72 | 249.98 → 283.33 | 350.02 → 333.34 | 349.99 → 366.67 |
| AB | 305.36 → 315.95 | 316.67 → 316.69 | 350.01 → 333.31 | 366.67 → 383.35 |
| BA | 407.17 → 289.36 | 316.65 → 249.99 | 366.67 → 333.32 | 366.67 → 383.35 |

The first photo had no base on input. Its responses were 159.00 →
178.29, 138.96 → 149.30 and 140.53 → 139.40 ms. The other nine
pairs had a base and responded in 16.63–16.68 ms. Only the first
RX0 II pair had confirmed neighbor joins in both arms. Do not pool
its latencies with the other two.

All GFX pairs lost one refresh. In the first the input was 516.687 →
500.015 ms after selection. Selection to viewport stayed at 866.692 →
866.701 ms. In the second, Full decode increased from 396.623 to
411.499 ms. In the third, Fit became ready at 390.817 → 400.180 ms
and the Full read started at 400.361 → 417.062 ms. This motivated a
check of the read guard alone in one executable.

### Switching only the read guard

Use a temporary copy of the GPUI application with the same dependency
versions. Choose once per process between the original cancellable
materialization and the new Core method at the two selected read
sites. Verify each choice in the saved sample. Both arms use the same
executable, grid and JPEG code. This switch is absent from the viewer.
Run BA, AB, BA, then AB, BA, AB. Preserve the first three pairs and
add the reverse ordering after the first three 800D viewports differed
by one refresh in the opposite direction from the two-build result.

| Order | RX0 first response | RX0 viewport | RX0 II viewport | 800D viewport | GFX viewport |
|---|---|---|---|---|---|
| BA | 360.49 → 200.01 | 560.49 → 395.96 | 216.66 → 316.44 | 333.30 → 350.00 | 399.97 → 366.64 |
| AB | 141.05 → 150.21 | 307.73 → 300.22 | 333.34 → 249.85 | 333.29 → 349.99 | 399.98 → 350.01 |
| BA | 131.42 → 129.63 | 294.05 → 292.31 | 300.01 → 233.34 | 333.30 → 349.99 | 366.67 → 349.99 |
| AB | 131.37 → 119.22 | 275.80 → 282.01 | 281.81 → 249.99 | 333.33 → 333.32 | 400.00 → 483.32 |
| BA | 138.89 → 127.43 | 288.78 → 306.44 | 316.65 → 299.96 | 333.30 → 400.01 | 383.33 → 366.65 |
| AB | 134.31 → 129.62 | 300.99 → 296.28 | 233.35 → 266.66 | 349.97 → 349.99 | 383.34 → 366.67 |

* The original three GFX slowdowns did not repeat. Five pairs gave
  earlier callbacks with the guard. In pair 4 the Fit JPEG decode
  increased from 334.263 to 449.693 ms. The guarded base copy took
  2.561 ms versus 2.934 ms. The Fit frame arrived after zoom input.
  Its Full read began just 0.229 ms after Fit, with the original
  selection still active.
* All 800D Full requests validated the shared input. There was no
  second file copy for the new guard to surround. In pair 5, B
  finished the base copy 1.580 ms after selection. Full decode began
  at 183.806 ms and took 353.254 ms versus 292.604 ms on A. In
  pairs 4 and 6 the viewports were within 0.02 ms of one another.
  Pair 3 had different Fit admission. Keep the other samples and
  the slow shared decode open for the next JPEG milestone.
* RX0 II had a confirmed neighbor join in both arms only in pairs
  3, 4 and 6. The first photo started without a base each time.
  Responses for the remaining photos ranged from 15.13 to 16.67 ms.
* All 18 regular and diagnostic windows completed 72 inputs, returned
  all UI and read leases and reported zero trace drops. Keep the
  foreground correction for the proven read interval. The traces
  do not establish a speedup, a release percentile, or an absence of
  regressions across formats. Revisit the two slow decodes in matched
  groups at the milestone.
