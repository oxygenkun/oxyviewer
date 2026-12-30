# Browsing during zoom and playback

## Replacing a WebView zoom hold

Use the sequential directory worker and fake timers in
[`BackgroundPreviewPreloader.test.tsx`](../../apps/desktop/src/components/loupe/BackgroundPreviewPreloader.test.tsx).
Hold dispatch for a zoom, let the first candidate reach dispatch, then
release and reacquire the hold in one layout. At `4b723d9f`, the worker
was still awaiting the old promise. It submitted the candidate before
the replacement released it. Replacing the folder then submitted both
the old and new candidates. All three regression cases failed.

Now hand ownership of the same promise to the new layout. Run cleanup
after the synchronous layout work and check the owner again. The first
candidate remained pending through 499 ms and ran once at 500 ms even
when ownership changed at 400 ms. Changing folders during the pause
sent only the new candidate. Existing thumbnail loads can finish.

The ten directory tests and five focused loupe checks passed. The
desktop type check, 884 frontend tests and production build passed.
This verifies dispatch with simulated timing. The earlier
[RAW window measurements](2026-12-29-grid-work.md#directory-warmup-during-webview-zoom)
did not exercise the synchronous handoff.

## Metadata behind a standalone player

Standalone playback returns from rendering before building the grid,
loupe or inspector. Deliver a rating update and a selected-photo
metadata projection on separate UI turns. The isolated GPUI test
observed two viewer notifications at `4b723d9f` while the player
covered the workspace. Suppress only the metadata redraw for this
state. The same test now observes zero notifications, the updated
rating and revision, and the dirty summary entry. Escape issues one
refresh. A gallery player still allows a metadata refresh.

Run the [six focused checks](../PERF_E2E.md#网格与胶片栏快速检查)
with `quality-check`. They passed in 0.62 s after compilation.
The separate Release Metal run passed 40 edge checks and received three
video frames. These tests measure notifications and check rendering.
They do not establish a frame-rate improvement.

## A detector claim after the last save

The workspace suite reported a generation conflict in the two-photo
preparation failure test. The original test passed in isolation. Force
the third detector claim to wait on the return of the second save.
At `4b723d9f` this deterministically raised the same conflict. Sealing an
empty run before the first detector claim reproduced it independently.

The producer can yield to foreground work as the saver finishes. Check
the current head and generation inside the claim transaction. A probe
for the next detector can return an empty result when enumeration has
closed and every task is accounted for in that same completed or failed
run. Remove the redundant preliminary read in the face worker.
The ledger still rejects a cancelled or superseded run, a public claim
on a closed run, and an encoder claim for a specific asset after closure.

Both forced interleavings passed. The two-asset case ended with two
completed stages and two failed stages, preserving the failure of one
photo and completion of the other. All 24 execution tests passed in
1.11 s using isolated state. These checks do not need a model or a GPU.
Windows DirectML throughput under browsing load remains unmeasured.

## Overlapping conversion reservations

Use the two byte-limited pools in the [preview pipeline](../architecture/03-preview-pipeline.md).
On successful admission count estimated bytes under the existing lock.
Record the permit count at the first byte maximum separately from
maximum concurrency. Shrinking or dropping a permit returns bytes.
Only runs with `OXY_PREVIEW_TRACE=1` track the peaks. At report time
a busy pool makes the whole snapshot unavailable. The two extra lines
are outside the event buffer. There is no sampling thread.

Compare ordinary GPUI Release A (`4b723d9f`) with B (including the
counters) on the same 60 Hz M1 Mac. Enable both preview and lease
traces. Use a fresh profile per window. In S, zoom the local Z50 JPEG,
D850 TIFF and Z6 TIFF after 0, 50 and 150 ms respectively. In U append
two more D850 and Z6 pairs with delays of 500, 0, 50 and 150 ms.
Read the window callbacks in file order.

| Run order | Input to viewport (ms) | Peak RSS (MiB) | Wall / user / kernel (s) |
|---|---|---:|---|
| SA1 | 392.57, 350.02, 233.35 | 649 | 3.94 / 1.25 / 0.50 |
| SB1 | 322.54, 33.31, 16.64 | 685 | 2.25 / 1.28 / 0.24 |
| SB2 | 636.39, 233.33, 299.99 | 646 | 3.91 / 1.70 / 0.54 |
| SA2 | 517.08, 83.28, 16.66 | 685 | 1.87 / 1.51 / 0.31 |
| UA1 | 369.64, 183.32, 249.97, 16.64, 32.44, 33.36, 16.66 | 824 | 9.43 / 2.60 / 0.46 |
| UB1 | 317.27, 49.99, 16.66, 16.65, 32.43, 33.31, 16.65 | 833 | 3.57 / 2.57 / 0.34 |

In each S pair the first window was slower, including the reversed
order. Time from worker start to first D850 tile was 178.74, 14.57,
205.82 and 15.97 ms. OS cache and background build activity were
uncontrolled. UA1 also took 9.43 s for the whole process despite a
last selection end 3.78 s into the trace. The remaining time is
unexplained. Each of the last four U viewport times differed by at
most 0.05 ms between builds. This is a diagnostic check only.

All three B windows peaked at 246,335,664 bytes with one conversion
permit. Analysis input stayed idle. Both pools ended empty. All six
windows reported zero remaining leases, reads and lost events.

A separate offscreen Release run with five real JPEGs (DSCF0075,
DSC_0293, nikon_z50, DSCF1025 and P1013828) reached **146,585,239
bytes with two simultaneous conversion permits**. Analysis input
remained idle. Compare the following independent measurements.

| Measurement | Bytes | Sample |
|---|---:|---|
| Recent and neighbor previews | 197,128,192 | 115,924,992 recent and 81,203,200 neighbor at selection 4 |
| Total logical pixels | 315,179,008 | Same previews, 4,018,176 grid, 50,331,648 photo, 63,700,992 tiles and zero interim at selection 4 |
| Simultaneous source and logical pixels | 405,078,016 | 136,323,072 source and 268,754,944 logical at selection 2 |
| Atlas | 122,732,544 | Selection 4 |
| Metal | 124,207,104 | Includes the atlas at this sample |
| Process peak RSS | 1,088,978,944 | Whole process |
| Peak footprint | 1,017,546,288 | Whole process |

Keep those peaks separate. Two permits may charge the same mapping.
The reservations describe admission estimates, and a process peak
has no selection identifier. No budget or slot limit changed.

## Work in the first three seconds

Reuse the two [100-selection window recordings](2026-12-30-gpui-neighbors.md#one-hundred-rapid-selections)
with [preview-work.mjs](../../tests/perf/preview-work.mjs). Start at
the first selection, clip each producer interval at three seconds,
then count again through the later of the final selection end and
the last producer return. Reject incomplete traces.

| Build and interval | Elapsed (µs) | Worker time (µs) | Of which eventually cancelled (µs) | Returned | Still running |
|---|---:|---:|---:|---:|---:|
| PNG first 3 s | 3,000,000 | 2,404,716 | 2,283,574 | 38 | 1 |
| Direct strips first 3 s | 3,000,000 | 1,815,558 | 1,130,304 | 39 | 1 |
| PNG through drain | 8,604,055 | 6,842,935 | 6,566,392 | 103 | 0 |
| Direct strips through drain | 8,340,075 | 5,078,305 | 3,313,403 | 104 | 0 |

In this one pair, cumulative preview worker time fell by 24.5% in
the first three seconds and 25.8% through drain. This includes waits,
overlapping workers and time before cancellation. Process user plus
kernel time was 8.13 and 7.92 s. Neither window closed at the
three-second boundary. A separate early-exit test is needed to
measure teardown at that point.

## Counting selected photos in a filtered grid

The status bar asks for the number of visible selections on every
render. The inspector and tag controls can read the same count.
With a filter, each call searched the visible index once for every
selected item, even when the inspector already held a complete
[selection summary](../../apps/desktop-gpui/src/browsing/selection.rs).

Use the same key and invalidation as the summary. A count-only read
can populate just the count. The first request for marks still
collects tags, colors, flags and ratings. Subsequent readers can
use its count. Single-photo and unfiltered reads keep their constant
time paths. When a caller holds the old summary during a filter
change, compute the new count without replacing that borrowed value.

Select 100,000 synthetic paths in display order and filter to 50,000
JPEG names. Compare the Release test at `d28b44b5` with the same test
after reuse. Count scans and time one lookup followed by 32 more
unchanged lookups. Use fresh processes in AB, BA, AB order.

| Pair | First A / B (ms) | Next 32 A (ms) | Next 32 B (ns) | Total scans A / B |
|---|---:|---:|---:|---:|
| 1 | 1.959 / 1.577 | 50.993 | 166 | 33 / 1 |
| 2 | 1.504 / 1.504 | 48.783 | 250 | 33 / 1 |
| 3 | 1.492 / 1.451 | 48.836 | 166 | 33 / 1 |

The repeated calls avoid 3.2 million index searches. The very short
cached timings are near clock resolution. Use the deterministic scan
count for regression checks. This measures lookup cost alone. The
test does not load images or measure frame rate. The small regression
originally observed nine scans where one sufficed. It now also checks
tag aggregation, changing filters, a rating update, an equal-size
selection replacement and returning from the loupe.

## Releasing JPEG decode space before publication

The primary JPEG thumbnail path held the entire conversion estimate
while publishing the finished JPEG. At that point normalization has
already returned its shared output, and the coefficient, resize and
encoder buffers are gone. Discard the header reader's buffer after
the embedded candidates, keep its read counters and release the
parsed header after computing presentation. Shrink the permit once.
Retain the whole mapped source, the encoded output, the existing
16 MiB allowance and the slot until publication returns. Leave MPF
candidates, fallback order and quality settings unchanged.

The two [single-threaded camera tests](../PERF_E2E.md#网格与胶片栏快速检查)
share a registry observer. In the new test measure the D850 strip
permit in the native tile read, then independently sample publication
of a 512 × 384 thumbnail from DSCF1025.JPG. That JPEG has no embedded
preview candidate. The old build held 117,293,802 bytes at publication.
The new build held **20,216,856 bytes** in the same one slot, including
a 3,397,566-byte source and 42,074-byte result.

| Concurrent demand | Before (bytes) | After (bytes) |
|---|---:|---:|
| Selected D850 1024 × 1024 strip | 163,030,528 | 163,030,528 |
| Strip plus JPEG publication | 280,324,330 | 183,247,384 |
| Remaining from 256 MiB | −11,888,874 | 85,188,072 |

Both camera tests passed along with the five other JPEG checks
including stale MPF recovery and progressive decoding. This removes
a byte-limit conflict during thumbnail publication only. Both slots
can still be busy during conversion. The calculation does not show
how often these operations overlap in the viewer or how long a user
waits for the next Full.

### Window and camera cross-check

Run GPUI Release with fresh local profiles, the preview trace and the
lease trace. Use the same 60 Hz M1 and the Z50 JPEG, D850 TIFF and Fuji
DSCF1025.JPG in that order. Request 100% after 0, 50 and 150 ms. A
retains the full estimate and B releases the unused portion. The first
JPEG had no base. The other two inputs had a base but no completed Full.
In each case focus and viewport were observed on the same callback.

| Run order | Response (ms) | Focus and viewport (ms) | Peak RSS (MiB) |
|---|---|---|---:|
| A1 | 131.36, 16.66, 16.69 | 314.70, 200.03, 100.01 | 657.4 |
| B1 | 130.82, 16.64, 16.66 | 314.19, 49.96, 66.65 | 657.1 |
| B2 | 120.93, 16.65, 16.66 | 304.26, 33.35, 66.66 | 657.4 |
| A2 | 131.09, 16.67, 16.65 | 314.41, 33.34, 66.63 | 654.5 |

The reverse pair nearly matched on both later images. There was no
overlap between conversion permits in any of these four windows.
OS cache was uncontrolled. No producer, lease or read was outstanding
at exit. Keep the measured admission benefit separate from zoom latency.

The sandboxed camera check could not access Metal. With device access,
all three passed thumbnail, preview and Full readback and the individual
800/150 ms preview budgets. The Fuji thumbnail took 37.12 ms and
1.12 ms on repeat, the Z50 15.08 and 1.15 ms. The D850 took 17.71
and 5.44 ms. Its repeat exceeds the [4 ms mixed-suite P95 reference](../PERFORMANCE.md#camera-service-budgets).
These three single-file checks cannot establish a suite percentile.
The grid and tags snapshots were identical to the earlier Release
baseline. Eight pixels in the filter screenshot differed at the
right edge scrollbar. All 40 tile and Metal edge checks passed.

## Closing a folder after three seconds

Use [grid-exit](../PERF_E2E.md#gpui-网格首屏与短暂停留) for an actual short
visit in an ordinary GPUI window. Arm a one-shot timer at folder
open, independently of the display callback. Keep the normal page
and thumbnail scheduling. At the deadline record the loaded prefix,
pending thumbnail reply channels, summary cursor and actual elapsed
time. Close through the ordinary window path with its three-second
worker timeout. Read the registry only after a successful join.
There is no extra wait for a publication grace period.

The driver requires a nonempty first grid callback, the close marker
after at least three seconds, a successful join and zero outstanding
leases and reads. The grid may still have pending replies at close.
With preview tracing enabled, missing, dropped or unpaired producer
events fail the check. A failed report goes to `.json.failed`.

Open the same 100 distinct local camera JPEGs, about 1,195 MiB,
in fresh profiles with preview and lease traces on the 60 Hz M1.
A and B differ in [JPEG publication accounting](#releasing-jpeg-decode-space-before-publication).
All windows loaded the 100-file prefix. Both builds had four pending
reply channels and four cancelled folder producers at close every time.
All joins succeeded with zero remaining leases, reads, open producers
or dropped events.

| Order | First grid (ms) | Close at (ms) | Thumbnails / requests | Join (ms) | Peak RSS (MiB) | Wall / user / kernel (s) |
|---|---:|---:|---|---:|---:|---|
| A1 | 233.46 | 3019.66 | 69 / 73 | 10.99 | 389.2 | 5.00 / 4.13 / 1.09 |
| B1 | 288.11 | 3138.73 | 72 / 76 | 0.88 | 469.6 | 4.90 / 5.26 / 1.15 |
| B2 | 163.38 | 3071.38 | 74 / 78 | 7.10 | 463.4 | 3.38 / 5.81 / 0.80 |
| A2 | 148.62 | 3074.47 | 75 / 79 | 0.78 | 465.5 | 3.39 / 6.17 / 0.69 |
| A3 | 150.31 | 3074.91 | 74 / 78 | 0.92 | 467.1 | 3.39 / 5.89 / 0.67 |
| B3 | 164.23 | 3081.05 | 75 / 79 | 4.50 | 464.6 | 3.40 / 6.17 / 0.70 |

The first pair had uncontrolled OS cache, and a build was active
during A1. Its 80.4 MiB RSS difference did not recur in the two
pairs without builds. B had a later first callback in all three
pairs. Check that separately with `grid` on the same files, closing
after the initial frames. In BA, AB, AB, BA order, A took 149.12,
148.18, 165.35 and 155.82 ms, B took 153.98, 164.69, 149.50 and
148.56 ms. Each build was slower twice. These eight checks took a
combined 3.37 s of process wall time.

For comparison run `scroll` once per build through the final thumbnail
and summary, then 100 warm frame intervals. A and B reached warm at
4,592.32 and 4,315.77 ms. Both kept all 100 thumbnails, reported
884,714,522 logical read bytes, issued zero repeat requests and
recorded zero intervals over two frames at 60 Hz. Warm P95 was
16.70 and 16.68 ms. Process peak RSS was 464.3 and 478.1 MiB,
wall time 6.58 and 6.33 s and user plus kernel time 10.31 and
10.16 s. These single runs check coverage only. Use the short visit
for close behavior and keep the full run for total cost and warm
scrolling.
