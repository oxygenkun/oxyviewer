# GPUI focus coverage during zoom

## From merged pixels to a layer

The [existing viewport trace](2026-12-30-gpui-delivery.md#a-draw-for-each-zoom-input)
observed the first visible tile and the first layer covering the entire
target. The middle of the viewport can be complete before the rest.
One saved Z50 JPEG even had its focus callback 242 µs before construction
of the complete viewport layer. In four saved D850 revisits at 500 ms
the pixels were already present. Input to viewport construction took
0.233–0.380 ms, followed by 16.281–16.435 ms until the focus callback.

The [replay](../../apps/desktop-gpui/src/loupe/probe.rs) now observes
the first layer covering the center of each Actual, Pan, PanBack or
Rezoom target. For Actual, also mark the arrival of the last required
Full tile when it arrives after the input. The merge uses the same
centered, pixel-snapped rectangle as the input check. Only a new tile
overlapping the center triggers the coverage check. A mismatched crop
can still hide those pixels. Page jobs keep their own revisions.

On an M1 Mac with a 60 Hz display, use a fresh profile, local camera
files and a Release window with preview and lease traces. Run D850
TIFF, Sony 449 HIF with sharpening off, Z50 JPEG and Z6 TIFF in that
order. Set input delays to 0, 50, 150 and 500 ms respectively. Retain
the first two runs of the probe with the old delivery path. Both missed
the D850 merge because the viewport was empty when the first input
arrived. Capture the scale at input and resolve the viewport at tile
arrival. Never substitute a send time for a missing merge.

| Run | Camera | Focus merge to layer (ms) | Focus layer to callback (ms) |
| --- | --- | ---: | ---: |
| First | D850 | Missing | 16.479 |
| First | 449 | 14.471 | 16.482 |
| First | Z50 | 6.621 | 16.462 |
| First | Z6 | Ready at input | 16.454 |
| Corrected | D850 | 3.894 | 16.417 |
| Corrected | 449 | 16.223 | 16.429 |
| Corrected | Z50 | 10.695 | 16.467 |
| Corrected | Z6 | Ready at input | 16.469 |

A second corrected window measured 4.330 ms from merge to layer for the
D850. The corrected runs also used the next delivery change. Use the
table to locate waits within a run. It cannot establish a speedup.

On a GFX 100RF JPEG, the initial page, 1,024 px pan, return pan and
rezoom each produced a focus layer and a target layer. Fit retained no
tiles and produced only a target layer. All five targets preceded their
callbacks. Neither the page nor Fit reported a new Full tile merge.
No trace entries, read leases or UI leases were lost or left open.

Recomputing the archived window JSON with the [report](../PERF_E2E.md#选择后立即放大)
kept all prior values on 366 reports with 3,729 inputs. The same
incomplete mock report still failed. A callback measures progress
through the application. Display scanout remains unmeasured.

## A focus tile queued before layout

A metadata change can request a frame before the UI task that receives
Full tiles gets to run. The [photo view](../../apps/desktop-gpui/src/loupe.rs)
now checks the current queue once during layout when zoomed or when
Space is pending. It takes at most six ready updates, including the
size, in producer order. It never waits or requests another frame
from inside that draw. The receiving task remains active on the same
UI thread and checks both the selection and the channel. Either path
can finish the stream and wake a waiting receiver.

In the isolated GPUI test, queue the dimensions and seven tiles with
the center tile first, then draw before polling the receiver. The old
frame had no tiles. The new frame has the center and four more. The
task merges the remaining two and completes in order. Replacing the
channel on the same selection discards a stale size. A terminal error
consumed during pending Space wakes the task and leaves no receiver.

The four windows above ran in ABBA order. A used the original receiver
and B also included the corrected probe. All 16 inputs had ordered
layers. The focus callback followed its layer by 16.053–16.482 ms.
Focus and viewport callback times were equal to the reported precision.

| File | Delay (ms) | First pair, input to viewport (ms) | Second pair, input to viewport (ms) |
| --- | ---: | ---: | ---: |
| D850 | 0 | 366.93 → 347.85 | 211.19 → 262.76 |
| 449 | 50 | 299.99 → 383.34 | 233.36 → 216.70 |
| Z50 | 150 | 216.66 → 116.65 | 166.62 → 183.26 |
| Z6 | 500 | 16.64 → 16.65 | 16.65 → 16.60 |

D850 response changed from 133.59 to 131.17 ms and from 161.17 to
203.26 ms. In B all six pending centers had merge records. Both Z6
centers were ready at input. None of these first four camera runs established
that the draw itself claimed a focus tile. Keep the first-frame
coverage improvement in the controlled case. Real latency under a
sustained backlog and 120 Hz behavior remain open.

## Marks and tiles in the same window

The [offscreen scan](2026-12-30-gpui-foreground.md#counting-ui-delivery-during-a-scan) delivered too few
ordinary changes to exercise the GPUI receiver under sustained load.
For a separate stress case, use the same four foreground files and input
delays as [the focus check](#a-focus-tile-queued-before-layout). Append
768 distinct local camera paths to the session only. Keep the four replay
targets fixed. Use a new temporary profile per Release window, preview
and lease traces, and the 60 Hz display on the M1 Mac.

In a temporary build, wait 40 ms after opening the session. Then on
one background thread post a Ready projection and a tag change per
extra path to the in-memory inbox. Use revisions 1,000,000 through 1,000,035,
cycling ratings 1 through 4. Sleep 28 ms after each pass. This bypasses
the commit and receipt limits to isolate UI work. It does not simulate
the rate of a disk scan or change the photos. Continued changes to the
same path can replace earlier revisions in the inbox. Count those 768 paths
with both the last revision and rating 4 before the lease check and at close.

Time the synchronous calls in a separate copy of pinned GPUI 0.3.0.
Keep the samples on the UI thread until close. Charge thumbnail completion
callbacks and the changes receiver to the interval ending at the next
`Window::draw` start. Separately total window image drops, atlas frame
retirement and reaping between those boundaries. Use the image ID at
merge and the pixel callback in `paint_image` to identify a new atlas
entry. The latter spans allocation and CPU-side insertion. No GPU
completion, driver reclamation or display presentation time is available.

In the pilot the two controls without the injected changes peaked at
1.030 and 0.884 ms of ordinary merges. With the burst, 17 and 26 intervals
exceeded 1.667 ms. The peaks were 3.215 and 5.394 ms. Up to 105 nonempty
batches ran between draws despite yielding between ready receives.
This first probe timed `apply_changes` only for inbox work. The comparison
below includes the outer decision and any deferral.

## Sharing a frame across many small receives

[The receiver](../../apps/desktop-gpui/src/inspector/management.rs)
lets the first batch through. Once it has processed four batches or
spent a tenth of the display interval on changes, leave further ordinary
marks and tags in the inbox. Use the next Viewer render to resume, with a
single timer after one display interval if rendering stalls. The display
reported 16,666 µs. A frame without a reported period uses 60 Hz.
A long batch, a timer firing before a draw or a priority event can still
exceed the threshold.

Coalesce ordinary arrivals against the pending wake or deferred batch.
Check the selected path before deferring. While deferred, a mark or tag
for that path, or a configuration or progress update, can wake the
receiver. Preserve per-lane order, byte limits, latest revisions and
receipts. The separate selected stream, Full, thumbnail delivery and
image retirement continue as before. [Short checks](../PERF_E2E.md#网格与胶片栏快速检查)
cover resuming with and without a draw, the two display periods by
calculation, and the selection changing between batches.

In the first ABBA comparison the foreground intervals over 1.667 ms
were 23, 0, 1 and 23. Keep two caveats. Core also publishes revisions
in the original test range of 1000–1035. Counting that exact final
revision across the entire window yielded 657, 359, 360 and 724 and
could not establish completeness. A second confound was a 5.5 s lease
grace check in the two middle runs. The viewer kept warming the
filmstrip. One interval during that wait reached 12.124 ms, including
8.833 ms for a thumbnail callback. This is outside the zoom sequence.
The remaining comparison uses the higher revisions, checks each extra
path and stops foreground accounting before the lease check.

### Foreground results at 60 Hz

Use one temporary binary with the ordinary wake and budget changes
switched off (A) or on (B). Both modes have the same instrumentation.
Run ABBA then BAAB with D850 first. The interval includes work between
draws, even when no draw followed a final callback. Count only intervals
with measured merge work when reporting how many exceeded 1.667 ms.

| Window | Receiver batches | Over / active intervals | Peak merge (ms) | Cumulative merge (ms) | Last tag batch (ms) | D850, 449, Z50, Z6 viewport callbacks from input (ms) |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| A1 | 1518 | 22 / 125 | 3.927 | 63.611 | 1487 | 674.22, 699.99, 533.31, 249.98 |
| B1 | 376 | 1 / 134 | 1.818 | 26.092 | 1544 | 241.45, 833.32, 466.67, 16.65 |
| B2 | 364 | 0 / 136 | 1.405 | 30.314 | 1594 | 266.99, 633.34, 333.32, 16.65 |
| A2 | 1612 | 23 / 117 | 4.710 | 76.850 | 1400 | 235.43, 466.66, 116.66, 16.65 |
| B3 | 417 | 0 / 143 | 1.220 | 28.607 | 1572 | 447.58, 899.97, 349.98, 199.99 |
| A3 | 1644 | 16 / 124 | 2.877 | 55.235 | 1505 | 235.27, 399.97, 416.66, 16.65 |
| A4 | 1758 | 27 / 136 | 5.061 | 77.884 | 1424 | 238.03, 950.00, 383.31, 16.64 |
| B4 | 406 | 0 / 148 | 0.679 | 24.170 | 1793 | 306.30, 616.69, 316.65, 16.65 |

The four A windows had 88 over-budget intervals out of 502 with merge
work. B had one out of 561. Cumulative merge time was 273.580 and
109.184 ms across the four windows respectively. There were 554 and
608 draws. There were fewer receiver batches and more draws in B. In 51 and
55 intervals respectively, a tag batch, a thumbnail callback and a
Full tile all arrived. A draw took a ready Full batch five times in
A and three in B. One such batch in A completed the focus. The timing
cannot show that the new budget accelerated focus.

The last tag batch arrived later in every B run, measured from the
start of each trace. The latest was at 1,793 ms. Of 215 deferrals,
22 resumed from the timer. Up to 14 batches could land between draws
when several refresh periods elapsed or urgent work arrived. The
largest synchronous image retirement sum was 0.249 ms in A and
0.098 ms in B. Keep immediate retirement. The largest per-draw atlas
insertions totaled 1.091 / 0.610 ms for thumbnails, 7.408 / 10.857 ms
for base photos and 10.443 / 13.547 ms for tiles. For centers that
arrived after input, the interval from merge through insertion of the
last required tile ranged from 3.322 to 22.125 ms in A and 5.699 to
25.653 ms in B. There is no evidence for delaying a visible upload.

### The second HIF during a burst

Three D850-first pairs had a slower HIF viewport in B. The fourth
reversed direction. The HIF decode times in pair order were 731 → 871,
502 → 598, 415 → 880 and 950 → 638 ms. First tile publication to merge
was at most 1.586 ms. Only A3 still had tag arrivals during that HIF.
Keep these slow samples. There is no zoom release decision from these
small groups.

Repeat ABBA replacing only the D850 with the EOS 800D JPEG. Times are
in ms. In the second pair both windows still received tags on the HIF.

| Mode | Over / active intervals | Peak merge | HIF tag paths merged | HIF decode | 800D, 449, Z50, Z6 viewport callbacks from input |
| --- | ---: | ---: | ---: | ---: | --- |
| A | 5 / 125 | 2.531 | 0 | 1251 | 2633.45, 1283.33, 299.98, 199.99 |
| B | 1 / 128 | 2.243 | 0 | 572 | 1572.32, 550.00, 383.34, 16.65 |
| B | 1 / 114 | 3.650 | 6869 | 393 | 1465.75, 383.31, 299.98, 16.62 |
| A | 23 / 89 | 6.325 | 5376 | 472 | 1090.06, 433.32, 399.99, 16.65 |

Both B overruns included the decision to defer, at 1.886 and 3.513 ms.
Those spans include the pending lock, the selection check and arming
the fallback. Separate them before changing the limit or locking.
The two pairs do not establish a uniform effect on the first JPEG.

In all twelve corrected windows, all 768 extra paths had the expected
last revision and rating at both observations. No mark or tag batch
remained at either point. Every window completed four zoom targets
with no trace loss or outstanding UI or read leases at exit. The
follow-up needs a real edit producer in the window and separate
120 Hz hardware. The Metal timings only cover the Mac.

### Committed ratings and ordinary builds

Exercise [the same defer decision](../../apps/desktop-gpui/src/inspector/management/tests.rs)
with a real edit producer in a temporary profile. Hold all available
receipts after the sidecars have been written. An update to the current
selection must pass. Change selection to the next unserved photo and
defer the pending batch. A foreground details request for that photo
must be able to publish through Core and wake the inbox while the edit
worker is still blocked. Drain the changes and check every rating and
the error on the missing final file.

| Held receipts | Delivered paths | Time to delivery (ms) |
| ---: | ---: | ---: |
| 1 with a one-byte limit | 4 | 14 |
| 2 | 5 | 18 |
| 512 | 515 | 435 |

This checks the actual producer and the inbox with a controlled consumer.
The separate GPUI test advances the clock and resumes through the real
receiver. Their combination with a live edit in a zooming window remains
open.

Finally run one ordinary Release window before and after the changes,
without the extra paths, timing instrumentation or injected changes.
Keep the D850, 449, Z50 and Z6 sequence. Each had a new profile.

| Build | Preview frame callbacks (ms) | Zoom responses (ms) | Focus and viewport callbacks (ms) |
| --- | --- | --- | --- |
| Before | 254.45, 133.32, 216.64, 50.00 | 237.31, 16.66, 16.64, 16.65 | 437.31, 233.32, 166.64, 16.65 |
| After | 168.79, 133.35, 216.66, 49.99 | 134.80, 16.65, 16.66, 16.64 | 184.94, 233.34, 166.61, 16.64 |

All preview callbacks were inside the [800 ms cold guard](../PERFORMANCE.md).
Neither window reported reuse of an existing preview. Both exited with
zero leases and no dropped trace events. This short run checks the path.
Other media work changed between builds, so only the same-binary
comparisons above isolate the receiver.

## A changed selection while marks wait

A pending ordinary batch used to watch the photo selected when it was
deferred. Switching photos did not replace that watch until a draw or
the fallback. The controlled edit test above had explicitly called
`defer_marks` a second time. It did not exercise that transition through
the viewer.

When work is deferred, [loading](../../apps/desktop-gpui/src/app.rs) a
different photo or [clearing](../../apps/desktop-gpui/src/browsing/grid.rs)
the selection now posts to the existing single wake slot. The receiver
checks the current path in the backlog and watches for later arrivals.
The selection handler takes no inbox lock. The independent selected
projection stream remains available. If an urgent receive consumes the
held work, cancel the timer when there is no further wake. When some
paths remain, taking a batch always queues another wake. Keep the
original deadline in that case.

The [GPUI tests](../../apps/desktop-gpui/src/inspector/management/tests.rs)
exercise the real load path with a waiting mark, an arrival after
switching back, an old selection that must stay quiet and clearing
the selection before a new arrival. A drained
inbox incurred zero extra batches on the next draw or after a timeout.
With 256 ordinary tags, a selected tag and projection halfway through
the interval left the last ordinary path eligible at the original time.

### Waiting for the inbox during zoom

In a temporary Release executable, repeat the 800D, 449, Z50 and Z6
sequence above at 60 Hz with sharpening off. Time the pending lock,
selection check including the owned path, unlocking, fallback setup
and any scan notification separately. Save observations on the UI
thread in a preallocated buffer and write them at close. Count only
receives up to the last viewport callback. The following A and B modes
both have the frame budget and the fixes above. A checks the pending
maps for the selected path. The B experiment compares just the arriving
path while holding the producer lock.

| Mode | Deferrals | Longest wait / selection check / timer setup (µs) | Intervals over 1.667 ms | Total merge (ms) | Last tag (ms) | Viewport callbacks from input (ms) |
| --- | ---: | --- | ---: | ---: | ---: | --- |
| A1 | 46 | 148.5 / 2.1 / 4.1 | 0 / 89 | 20.027 | 1467 | 546.77, 266.67, 50.01, 16.66 |
| B1 | 42 | 290.5 / 2.6 / 2.9 | 0 / 96 | 21.206 | 1520 | 832.09, 266.66, 183.31, 16.68 |
| B2 | 39 | 689.8 / 5.3 / 2.4 | 1 / 85 | 20.810 | 1334 | 530.71, 300.00, 183.32, 16.68 |
| A2 | 42 | 546.9 / 2.5 / 3.6 | 2 / 82 | 25.441 | 1418 | 547.75, 299.99, 183.32, 16.65 |

Each window received 36 waves over 768 distinct camera paths. At
close all paths showed rating 4 and revision 1,000,035. Unlocking
peaked at 3.4 µs and the scan branch at 0.5 µs. The longest deferral
spent 689.8 of 698.5 µs acquiring the lock. The earlier 1.886 and
3.513 ms deferrals did not recur. The two pairs moved in different
directions. Discard the producer experiment and keep the same fallback
and frame limit. The B1 first JPEG took 398.70 ms to respond. Preserve
that startup sample separately from B2 at 131.36 ms.

### Rating writes in the zoom window

Keep the four foreground photos read-only. Copy one JPEG into the
new temporary profile, create 768 private names linked to that private
copy and give the paths to the filmstrip. After 40 ms send one
`patch_in_view` request for four stars on those paths through the
normal edit service with the production receipt window. Keep the same
paths in controls without submitting the edit. Count receipts present
when a projection is taken. Coalescing and replacement can release
receipts before that observation. Check all session ratings separately.
A and B refer to the producer experiment above. Times start just
before adding the photos, except for the viewport column.

| Background file and mode | Foreground end (ms) | Receipts during zoom / by foreground end / by close | Last receipt (ms) | Four stars at close | Viewport callbacks from input (ms) |
| --- | ---: | ---: | ---: | ---: | --- |
| Z50 A | 2086 | 0 / 0 / 767 | 5454 | 768 | 800.56, 333.34, 183.32, 16.66 |
| Z50 B | 1855 | 0 / 0 / 0 | None | 130 | 603.40, 283.37, 183.31, 16.67 |
| Z50 control | 1748 | 0 / 0 / 0 | None | 0 | 547.28, 283.32, 183.32, 16.65 |
| DSCF0075 control | 1790 | 0 / 0 / 0 | None | 0 | 555.98, 299.96, 183.33, 16.69 |
| DSCF0075 B | 1982 | 109 / 304 / 764 | 3777 | 768 | 630.49, 333.32, 183.33, 16.65 |
| DSCF0075 A | 1822 | 168 / 323 / 767 | 3574 | 768 | 587.98, 283.33, 183.33, 16.66 |

The larger background file was 8,975,811 bytes. In A the first receipt
arrived at 3781 ms. In B the window closed before the edit worker
reported completion. Keep B as an incomplete foreground run. The
418,612-byte file produced the first receipts at 1209 and 1091 ms,
overlapping zoom on the third photo. The lock wait peaked below 0.5 µs
and the measured foreground merge intervals peaked at 0.047 and
0.052 ms. Both jobs returned successfully, at 3767 and 3565 ms.
The 768 names represent editing load from a repeated source. They do
not count as distinct foreground samples.

Across these ten windows all 40 targets reported a viewport callback
and every exit reported zero UI leases, reads and dropped trace events.
Six windows waited for a media lease check after the foreground ended.
That wait incidentally gave edits and filmstrip work more time. It
cannot serve as an edit completion condition.

### Watching the edit job independently

Keep the small background file. Extend the foreground sequence with
D850, 2043.ARW, Sony FX3, Canon EOS R6, GFX 50S II and DSC_0293. In
a first run the job returned at 3712 ms, the last observed receipt
arrived at 3716 ms and foreground zoom ended at 10,828 ms. All 768
ratings were present at close. The ninth preview took 966.67 ms,
including 894.90 ms in pixel processing. The job had already returned
when that photo was selected.

For the next pair, freeze the count of four-star ratings, nonzero
revisions and job status on the last foreground callback as well as at
close. Use the same rebuilt instrumented executable for the pair.
No edit or wait for completion was added to the shipping replay.

| Sequence | Job returned (ms) | Receipts during zoom / total by foreground end | Last receipt (ms) | Foreground end (ms) | Four stars then / at close | Longest preview (ms) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Ten, control | — | 0 / 0 | — | 10438 | 0 / 0 | 753.78 |
| Ten, write | 4162 | 557 / 762 | 4165 | 7796 | 768 / 768 | 611.79 |
| Four, write | Incomplete | 127 / 278 | 2127 | 2130 | 278 / 278 | 845.21 |
| Four, control | — | 0 / 0 | — | 2098 | 0 / 0 | 746.49 |

In the ten-photo write run every path already had a positive revision
at the foreground boundary, with a minimum of 119. All 254 intervals
with measured merge work stayed within 1.667 ms. The ninth preview
took 499.93 and 449.98 ms in the control and write runs. The slow
GFX sample did not repeat. RAW viewport callbacks took 2500.04,
2516.73 and 2416.73 ms across the three ten-photo runs. Keep those
times separate from the preview guard. The different readiness states
and times spent on earlier photos preclude a speed comparison.

The short write run closed with 490 ratings still unobserved. The
on-screen count says nothing about the durability of those writes.
The first EOS 800D preview exceeded 800 ms. Its Core and pixel
intervals were 11.40 and 784.05 ms compared with 10.53 and 690.26 ms
in the control. Its viewport callback took 978.42 versus 863.06 ms.
Both windows had zero outstanding leases at foreground end. Further
investigation should separate overlapping JPEG work from time in
the UI receiver. This was a temporary instrumented test, with no
production logging of edited paths.

### JPEG work during the two slow previews

Reprocess the same traces. Intersect the interval from `BaseBytesReady`
to `BaseReady` with the selected `FullDecodeStarted` to `FullPixelsReady`
interval. Separately take the union of thumbnail jobs between `start`
and `media_return` during the base interval. Exclude Loupe priority from
that union. Use the timestamp of each job and selection in the same
process. These are elapsed intervals, with no CPU attribution.

| Photo and run | Preview callback (ms) | Base interval (ms) | Full overlap (ms) | Other thumbnail jobs | Their overlap (ms) |
| --- | ---: | ---: | ---: | ---: | ---: |
| 800D, short write | 845.21 | 784.12 | 582.60 | 5 | 190.35 |
| 800D, short control | 746.49 | 690.31 | 269.24 | 5 | 108.34 |
| 800D, ten with write | 611.79 | 530.92 | 379.86 | 5 | 77.27 |
| 800D, ten control | 753.78 | 674.32 | 400.27 | 5 | 115.46 |
| GFX, original long run | 966.67 | 894.96 | 0 | 1 | 9.85 |
| GFX, ten control | 499.93 | 415.55 | 0 | 0 | 0 |
| GFX, ten with write | 449.98 | 410.03 | 0 | 3 | 17.25 |

Each 800D row had three visible and two nearby jobs, with at most
one in flight at any instant. The short write's first receipt reached
the UI at 928 ms, after that preview callback. On all three GFX
selections Full started after base readiness and both neighbors on
selection eight had been skipped. The slowest GFX base had little
overlap with thumbnail work. Neither result supports extending the
mark delay or changing Full admission for all JPEGs. If the slow
samples recur, time the base decoder, resize and orientation separately
and retain the matching thumbnail and Full intervals.

### Checking the ordinary Release executable

Repeat the four foreground photos without extra files or writes, using
the previous and rebuilt executables. Neither reported a reused preview.

| Build | Preview callbacks (ms) | Zoom responses (ms) | Focus and viewport callbacks (ms) |
| --- | --- | --- | --- |
| Previous | 647.44, 199.97, 266.62, 66.65 | 298.02, 16.65, 16.65, 16.65 | 846.73, 316.66, 199.99, 183.31 |
| Rebuilt | 481.13, 133.32, 233.32, 70.48 | 163.99, 16.65, 16.66, 16.64 | 614.03, 233.29, 183.34, 16.64 |

The [cold preview budget](../PERFORMANCE.md) applies to the preview
column only. Each preview was below 800 ms. The last TIFF was already
ready at input in the rebuilt window. Its response and viewport timings
belong in the ready group. Neither window had an outstanding lease at
the final frame. The builds include other media work and this single
pair cannot establish a change in performance.

## One early lease check

In the ten four-photo windows above with the original exit check, six
had one UI owner and zero readers at the last foreground callback.
Match the outstanding serial at the final `SelectionEnded` to its
`Released` event. The elapsed times were 1.801, 0.539, 0.498, 3.368,
10.186 and 1.443 ms. The corresponding `drain_ms` values were 5516.54,
5384.98, 5516.48, 5357.72, 5493.43 and 5406.98 ms. The old check always
scheduled the five seconds of publication grace plus 250 ms. Delivery of
that callback can be later. Filmstrip warming continued in the meantime.

For [window checks](../../apps/desktop-gpui/src/diagnostics.rs), keep
the initial pending counts. If any UI or read lease exists, take one
additional snapshot after 50 ms. Report success from that same snapshot
only if both counts are zero. Otherwise schedule the remaining time to
the original deadline. Outstanding leases at the deadline still fail
the run. The probe never releases or renews a lease. It has no extra
timer during browsing. The separate offscreen and three-second grid
checks retain their own shutdown observations.

The rebuilt Release executable with timing enabled covered each path.
Five windows were already clear and reported 0.07–0.14 ms. A 36-wave
window went from one UI lease to zero and reported 63.38 ms. A control
still had a UI lease at 57.10 ms, waited for the final check and
reported 5390.97 ms. All seven ended with zero owners, zero readers
and complete traces. These are separate windows with different work
in flight. Do not extrapolate a fixed saving to every run.

The deadline test covers either owner, both owners, a short remaining
deadline and a late callback. The timing of edits and other background
work needs a separate observation. An empty registry at a particular
instant does not certify that work has completed or cannot publish later.

## Releasing a queued thumbnail on folder exit

Closing the single-reply channel stops late sends. A detached UI callback
can still own a receiver and keep an already sent image alive. On folder
change and window close, [the grid](../../apps/desktop-gpui/src/browsing/grid.rs)
now checks each closed slot once and drops the queued reply. The sender
may have closed the channel first. No decoder is awaited. A weak image
reference expires before the old callback runs, a late send fails, and
reusing the same index in the next folder leaves its new reply intact.

Run `retiring_a_thumbnail_` and `reversing_selection_takes` for the
immediate drop, in-progress copy and reuse checks. The 24 grid tests took
0.19 s after compilation. For a real shutdown check, use
[`grid-exit`](../PERF_E2E.md#gpui-网格首屏与短暂停留). These macOS
Release windows used fresh profiles and the same 240 different camera
JPEGs, with preview and lease traces enabled.

| Order | Build | Page ms | First frame ms | Exit ms | Join ms | Received | Pending |
|---|---|---:|---:|---:|---:|---:|---:|
| 1 | Previous | 104.33 | 147.86 | 3039.16 | 1.06 | 71 | 4 |
| 2 | Updated | 113.44 | 156.83 | 3090.26 | 1.10 | 73 | 4 |
| 3 | Updated | 122.37 | 168.95 | 3064.04 | 0.90 | 71 | 4 |
| 4 | Previous | 116.57 | 161.58 | 3013.84 | 11.98 | 76 | 4 |

All four closed with zero errors, open producers, leases, read pins and
dropped trace events. The updated first frame was 8.97 and 7.37 ms later
in these pairs. Most of the difference was present at page receipt,
before the changed exit path ran. Pending slots include work still in the
decoder. The window probe cannot identify how many contained a queued
image. Only the isolated test proves earlier release. These timings do
not establish a speedup or a process memory saving.

## Taking a selected thumbnail during grid draw

A selected grid cell could show the placeholder for one more draw
despite a successful reply waiting in its slot. The
[grid](../../apps/desktop-gpui/src/browsing/grid.rs) now resolves the
visible slot through the current filtered or paged list and tries the
reply only for the selected photo. The ordinary prepaint callback
records the viewport and refills available capacity. It neither waits
for a reply nor starts an extra redraw. GPUI also asks for row zero
alone to measure the list. That ambiguous range, including a window
showing only the first row, retains asynchronous delivery.

Run `grid_draw_claims_only` with `oxyviewer-gpui/quality-check`.
Queue images for the first two photos, scroll off row zero and return
before the callbacks run. In the old build both replies remained queued
on return. Now only the second stays queued. The first photo already
has an atlas entry in the test window. Both callbacks finish with no
new requests. The 25 grid tests took 0.32 s after compilation.

The 240-photo Release exit check is a separate smoke test. First
frames in observation order were 206.77 ms (updated), 161.61 ms
(previous) and 139.04 ms (updated). All closed with four slots
pending at exit and no thumbnail errors or outstanding leases or reads
after shutdown. The check does not force the selected-cell race and
cannot establish a time saving.

### Scrolling away while a selected reply is pending

Continue the same 96-photo test. Select the second photo and scroll to
position 92 before its asynchronous reply runs. Previously the saved
selection forced a redraw despite the visible range excluding it.
The assertion for an empty notification channel failed in 0.15 s.
After the change the receiver retains the image and refills the slot.
It requests no redraw for that hidden cell. Returning to the first
row puts the second image in the atlas with no new requests. Check the
filtered order as well. A seed range, an unmeasured viewport, a switch
between grid and filmstrip and a selection in Loupe still need the
original wake. The 25 grid tests completed in 0.30 s.

On the 60 Hz Mac put the [48 different JPEGs](2026-12-30-gpui-neighbors.md#repeated-zooms-on-one-jpeg-build)
in a temporary directory, numbered in replay order. Run the Release
`scroll` window once per build, updated first. The first page reached
the UI at 106.89 ms updated and 72.93 ms previous. The first grid
frame callbacks were 151.24 and 250.24 ms. The updated and previous
windows both kept 48 thumbnails, with 16.67 / 16.69 / 16.69 ms
median / P95 / maximum hot scroll intervals. A separate updated
offscreen check gave 19.38 / 21.50 / 22.98 ms. All three reported
zero repeat requests, errors, intervals over 50 ms, remaining UI or
read leases and lost trace rows. This directory is smaller than the
100,000-path budget fixture. Only the deterministic check forces the
hidden delivery, so the first-frame difference cannot be attributed
to suppressing that notification.

## Timing a fitted JPEG before UI delivery

On the same Release build, the RX0 II at selection 17 took 549.67–733.12 ms
to cover the viewport. Two of eight windows spent 453.321 and 418.752 ms
between `BaseBytesReady` and `BaseReady`, compared with 279.261–302.731 ms
in the other six. No Core thumbnail, preview or Full job overlapped the
interval. The previous Full worker ended at least 254 ms earlier and the
current Full decode started at least 8 ms after base readiness. Those
observations alone do not identify a slow decoder or a slow color pass.

Repeat the first 17 entries of the same JPEG list and append the
800D and GFX from the [earlier check](#jpeg-work-during-the-two-slow-previews).
Use `zoom 1` with preview, lease and atlas traces. Three separate Release
windows recorded the following ranges in ms. The last column runs from
color completion to receipt in the UI, including BGRA conversion and
recent-preview handling. For transposed photos the existing conversion
can combine orientation with RGBA expansion.

| JPEG | Decode | Resize | Orientation and RGBA | Color | Remaining handoff |
|---|---:|---:|---:|---:|---:|
| RX0 | 73.05–73.69 | 51.94–52.34 | 6.10–6.14 | <0.01 | 5.57–6.07 |
| RX0 II | 105.37–129.43 | 51.98–52.44 | 6.03–6.18 | 94.46–95.08 | 5.72–6.06 |
| 800D | 102.61–105.11 | 54.98–55.67 | 6.04–6.24 | 96.59–104.47 | 5.53–6.05 |
| GFX | 333.99–336.20 | 36.92–38.22 | 13.29–13.96 | <0.01 | 6.20–6.33 |

54 of 57 conversions had all endpoints. Their six intervals, including
the time from byte availability to decode start, sum to the base interval
on the same trace clock. In every run selection 6 left after Full tiles
arrived while the preview was unfinished. Keep those zoom samples and
omit the incomplete conversions. There were no remaining leases or
reads. The earlier slow RX0 II base did not recur. Only the repeatable
color cost on the selected DCF previews warrants a separate experiment.

## Color conversion with and without a Full handoff

On a local 60 Hz GPUI Release build, use the
[same JPEG sequence](2026-12-30-gpui-neighbors.md#repeated-zooms-on-one-jpeg-build)
with preview, lease and atlas traces on, sharpening off and a fresh
profile for each process. For the short handoff test take positions
13–17 and append `canon_eos_800d.JPG` and `fujifilm_gfx_50s_ii.JPG`.
The RX0 II at position 5 used prepared Full tiles in all six initial
windows. Its Fit conversions never completed. The 800D at position 6
had a thumbnail and requested 100% after a nominal 50 ms.

The first experiment let any selected large DCF Fit borrow the existing
idle JPEG helper for Little CMS. It reduced the color pass but delayed
the 800D viewport in both orders. A is the serial build and B is that
discarded experiment. All times are ms.

| Order | Color A → B | Selection to base A → B | Input to viewport A → B | Full source A → B |
|---|---|---|---|---|
| AB | 99.69 → 55.19 | 277.14 → 249.85 | 250.00 → 283.34 | Joined → joined |
| BA | 99.52 → 54.80 | 275.99 → 244.44 | 250.00 → 266.69 | Joined → joined |
| AB | 99.42 → 51.36 | 278.93 → 234.11 | 249.99 → 500.02 | Joined → new read |

In the first two pairs Full input validation started about 84 ms after
selection, before color conversion started at 170–189 ms. The joined
decode took 309 → 331 and 311 → 318 ms. In the last B window Full read
started at 250 ms and the previous neighbor did not hand off its pixels.
The last pair changed delivery state. It cannot isolate the cost of
color work. Keep the first-photo outlier too, 416.46 → 575.12 ms with
no significant color pass. The next two went from 344.33 → 333.92 and
349.82 → 321.32 ms.

### Lending a worker only when zoom waits for Fit

Run the serial build and the guarded build in AB, BA, AB order for each
list. Use the seven photos above, then prepend positions 9–12 for the
eleven-photo test. The extra photos change the space left for neighbors.
Check actual delivery in each trace. A Full cache hit alone does not
say whether a neighbor delivered decoded pixels.

On the short list the RX0 II used prepared tiles all six times. Its
viewport callback came in 66.47–66.52 ms. All six 800D selections joined
the neighbor, with serial color passes of 97.61–115.57 ms. The following
times are in ms. Input is relative to selection.

| Pair | Input A → B | Input to 800D viewport A → B | Selection to 800D viewport A → B |
|---|---|---|---|
| AB | 66.65 → 66.65 | 250.01 → 250.00 | 316.681 → 316.668 |
| BA | 66.63 → 66.65 | 266.69 → 266.66 | 333.345 → 333.335 |
| AB | 66.64 → 50.00 | 250.01 → 266.64 | 316.674 → 316.665 |

In the last pair input arrived one refresh earlier. Keep the 16.63 ms
increase from input even though the callbacks were at almost the same
time from selection. The first photo varied from 312.51 to 431.67 ms.

On the longer list, every 800D selection waited for Fit and read Full
bytes without a pixel handoff. The middle pair also matched the producer
of the cached Full artifact. In the other two, the producer changed
from selected to neighbor and back respectively. The focused tile and
viewport callbacks coincided to two decimals in all the following pairs.

| Photo and order | Color A → B | Selection to base A → B | Selection to Full request A → B | Input to viewport A → B |
|---|---|---|---|---|
| 800D AB | 98.12 → 58.98 | 278.24 → 237.28 | 283.57 → 250.25 | 533.33 → 516.69 |
| 800D BA | 97.77 → 53.98 | 271.45 → 236.02 | 283.53 → 250.21 | 533.33 → 500.00 |
| 800D AB | 96.20 → 51.48 | 272.20 → 226.67 | 283.57 → 233.57 | 533.33 → 483.32 |
| RX0 II BA | 94.22 → 50.83 | 273.13 → 248.21 | 283.52 → 250.16 | 533.12 → 516.33 |

The 800D response took 16.64–16.66 ms. The RX0 II response in the
middle pair took 16.43 → 16.32 ms. Keep the two other RX0 II viewport
pairs separate. One side used prepared pixels, with 549.81 → 66.53 ms
and 66.47 → 532.87 ms respectively. Neither compares two color passes.

On the eleven-photo list the first viewport ranged from 214.19 to
316.38 ms. The last GFX viewport took 666.70 → 683.36, 666.67 → 683.34
and 683.33 → 683.33 ms. Its color pass took at most 0.002 ms. In each
of the first two pairs its base arrived just across the 400 ms boundary
and the Full request started at 417 ms instead of 400 ms. On the shorter
list the GFX viewport took 666.68 → 666.65, 700.02 → 666.68 and
666.68 → 666.67 ms. Retain this variation when checking later builds.

All 108 selections in the guarded comparison had response, focus,
viewport and Full merge timestamps. Every process ended with zero
reported leases, reads and dropped trace records. On the long list
process CPU was 6.29–6.31 → 6.30–6.48 s and peak RSS was
1,182–1,262 → 1,185–1,260 MiB. These runs establish neither a CPU
saving nor a release percentile. The callbacks do not measure display
presentation.

Keep the borrowed worker limited to a centered 100% zoom waiting for
its selected original JPEG. The helper is shared with resizing and Full
color work. Both real DCF photos matched the serial RGBA result byte
for byte, including fallback with a busy helper or an ineligible zoom.
The policy is shared across platforms. Windows timings remain open.

## Requesting Full when Fit arrives

For each selection in the [eight 48-photo windows](2026-12-30-gpui-neighbors.md#repeated-zooms-on-one-jpeg-build),
compare `full.atMs` with `stagesMs.baseReady` in the same timeline.
Keep a thumbnail first, a response before the base, and a subsequent Full
request. All 168 matches out of 384 had a Core Full hit and a separate
read of the artifact bytes. The median interval was 7.44 ms, the 95th
percentile 15.38 ms and the maximum 16.70 ms. In 65 cases it exceeded
8.33 ms. The interval includes submission to Core. It cannot identify
time spent waiting for a display refresh on its own.

The regular JPEG path started Full in the next photo draw. Try submitting
it when the first Fit reaches the UI if a previous draw already had a
base at centered 100% and no overlapping Full was prepared. Check the
selection, current zoom, visibility and original-size shortcut again.
Submit via the existing Full path and let the next draw see the started
request. A busy selection lock leaves the draw in charge.

### Waiting zooms in the eleven-photo sequence

Use the same eleven-photo list and Release settings as the color
comparison. Both builds include the restricted DCF conversion. A starts
Full from the draw. B can submit it at Fit delivery. Start with three
process pairs, then run BA and AB again to investigate first-photo
variation. Times are in ms. Intervals start at Fit receipt and end at
the Core Full request. Viewport times start at zoom input.

| Order | 800D interval A → B | 800D viewport A → B | GFX interval A → B | GFX viewport A → B |
|---|---|---|---|---|
| AB | 7.940 → 0.053 | 499.97 → 483.35 | 15.847 → 0.053 | 700.01 → 666.68 |
| BA | 8.082 → 0.051 | 483.36 → 466.67 | 3.992 → 0.051 | 700.02 → 650.01 |
| AB | 7.585 → 0.102 | 483.33 → 466.68 | 8.483 → 0.096 | 666.67 → 666.68 |
| BA | 6.037 → 0.058 | 483.33 → 466.70 | 4.907 → 0.051 | 666.67 → 666.66 |
| AB | 8.394 → 0.051 | 500.00 → 483.34 | 8.444 → 0.059 | 666.67 → 650.01 |

Both photos used a new read of a cached artifact in all ten windows.
Their responses were 16.64–16.66 ms. For the 800D the producer matched
only in pairs four and five. Input arrived one refresh later in B for
pairs one and five. From selection, those two viewport times stayed
at 550 ms. Pairs two through four went from 550 to 533 ms.
All GFX producers matched. Its input was later in B in the first pair,
and Fit arrived 22 ms earlier in B in the second. The direct effect
supported by these measurements is the shorter interval until the Full
request. Do not credit the entire viewport difference to submission.

RX0 II delivery switched between prepared tiles and a new read in each
of the first three pairs. In the fourth both used prepared tiles. In the
last pair both read from the artifact. The interval fell from 12.478 to
0.107 ms but Fit arrived 18 ms later and the callbacks stayed within
one refresh. Keep the different delivery paths separate.

### Startup and a single-executable check

Keep all five GH7 first-photo comparisons. The three slower B responses
in the table occurred with Full already running before Fit arrived.
The new post-Fit submission was ineligible. Their long JPEG decodes
began before the response. The cause of the startup variation remains
unresolved.

| Order | GH7 Fit decode A → B | Response A → B | Viewport A → B | Full input A → B |
|---|---|---|---|---|
| AB | 62.63 → 314.09 | 176.32 → 256.06 | 334.65 → 430.20 | Read → shared |
| BA | 65.04 → 61.75 | 133.21 → 126.91 | 221.51 → 215.23 | Read → read |
| AB | 61.21 → 308.90 | 126.26 → 189.77 | 214.99 → 373.11 | Read → shared |
| BA | 60.06 → 230.20 | 129.12 → 173.81 | 228.73 → 407.15 | Read → shared |
| AB | 58.95 → 50.07 | 133.14 → 127.04 | 221.90 → 216.36 | Read → read |

To check for differences between builds, use one temporary Release
executable. Disable just the early submission in A after all eligibility
checks. Use the same list in AB, BA, AB order. The first photo used a
fresh read of the Full artifact in all six windows. Decode ranged from
47.39 to 61.98 ms. Responses were 141.00 → 126.50, 133.72 → 133.98 and
132.67 → 132.73 ms. Viewports were 223.86 → 215.01, 221.72 → 217.32
and 216.01 → 221.52 ms. The three slower first photos remain separate
from this comparison.

Positions 7, 9, 10 and 11 all waited for Fit in both arms, with the same
producer per position. The 12 paired Fit receipt to Full request
intervals fell from 0.459–14.217 to 0.046–0.087 ms. Here are all
individual intervals and corresponding input to viewport callbacks.

| Photo | Order | Interval A → B | Viewport A → B |
|---|---|---|---|
| GX800 | AB | 5.720 → 0.059 | 266.64 → 266.65 |
| GX800 | BA | 5.741 → 0.046 | 266.63 → 249.97 |
| GX800 | AB | 3.708 → 0.051 | 266.65 → 249.99 |
| RX0 II | AB | 14.217 → 0.053 | 532.93 → 499.59 |
| RX0 II | BA | 11.972 → 0.087 | 649.80 → 516.35 |
| RX0 II | AB | 0.459 → 0.052 | 499.65 → 516.20 |
| 800D | AB | 7.130 → 0.058 | 483.32 → 483.32 |
| 800D | BA | 8.084 → 0.070 | 500.02 → 483.31 |
| 800D | AB | 1.580 → 0.050 | 500.02 → 483.30 |
| GFX | AB | 2.762 → 0.051 | 683.34 → 666.68 |
| GFX | BA | 5.989 → 0.056 | 666.69 → 666.67 |
| GFX | AB | 6.104 → 0.058 | 666.67 → 683.32 |

In the middle pair RX0 II decode took 268.58 → 130.81 ms, accounting
for most of the viewport difference. In the last pair RX0 II and GFX
each lost one refresh. Fit arrived 2.12 and 8.37 ms later respectively,
and Full started later despite the shorter interval. These raw samples
support earlier submission after Fit. They do not establish a release
percentile or consistent improvement for every photo.

Across both comparisons all 176 selections had one Full request each,
a Full merge and response, focus and viewport callbacks. No reported
leases, reads or dropped trace events remained. With one executable,
process CPU ranged from 6.41–6.46 to 6.35–6.44 s and peak RSS from
1,213–1,215 to 1,213–1,217 MiB. The switch was removed. The rebuilt
executable matched B from the five-pair comparison byte for byte.

## Matching a zoom layer to Metal presentation

Use an isolated Release build on the 60 Hz M1 Mac. Keep the original
Cargo lockfile, native inputs and the normal GPUI build untouched.
In a temporary workspace copy the application, GPUI 0.3.0 and
`gpui_platform_apple` 0.3.0. Point only that workspace at the two
copies using path patches. All dependency versions in the isolated
lockfile matched the main workspace. No instrumentation is enabled by
the ordinary replay.

* Read `CACurrentMediaTime()` when the replay sets its input instant.
  Start with the original centered 100% zoom. The final check below
  also follows view changes and timed switches. During layout record the current selection, input timestamp and
  the result of `drawn_layer` for that scene. Recompute coverage on
  each draw. A prior draw reaching the target is insufficient.
* Put an optional index on `Window::next_frame.scene`. Clear it when
  clearing the scene. Only submissions of that exact scene carry the
  index. Count each submission separately, even for a reused scene.
* In the Apple renderer, after encoding and before requesting
  presentation, record a submission identifier and host time. Use that
  identifier in the command buffer completion handler to read
  `GPUEndTime`, and in the drawable presentation handler to read
  `presentedTime`. Use callback arrival times only to decide whether
  the data was available at each cutoff. Callbacks write to
  preallocated atomic records. They retain no window,
  image or drawable. There are 4,096 scene slots and 4,096 submission
  slots. Reject overflow.
* Take a first snapshot after the ordinary lease check, without adding
  any wait. Only if callbacks are pending, request one more snapshot
  50 ms later in the diagnostic copy. Keep unsubmitted scenes, missing
  callbacks and reported zero timestamps distinct. For each selection
  take the earliest positive presentation time with coverage of at least
  a base, the focus area or the whole viewport respectively. Subtract
  the input host time. Compare with the existing GPUI callbacks using
  the same process, selection and target. No pairing across processes.

The [reproduction steps](../PERF_E2E.md#macos-单独测量-metal-呈现时间)
use a separate executable. Preserve the original callback timings in
the summary and comparisons. Never infer panel response or add a
constant offset to a callback. The [atlas write timings](#foreground-results-at-60-hz)
came from a separate experiment and cannot be joined by photo name.

### First capture and the last drawable

In the prototype use the [seven-photo JPEG sequence](#color-conversion-with-and-without-a-full-handoff)
with sharpening off. All 33 scenes had one submission and GPU end time
each. The first base submission for the first photo returned zero from
`presentedTime`. A later scene confirmed a response. Each pair below
gives elapsed milliseconds from the same zoom input.

| Photo | Response callback | First response presented | Viewport callback | First complete viewport presented |
|---|---:|---:|---:|---:|
| wiki81652598 | 128.71 | 161.39 | 362.05 | 378.07 |
| GF90 | 16.65 | 32.66 | 99.98 | 116.00 |
| GX800 | 16.64 | 32.66 | 216.69 | 232.67 |
| RX0 | 16.63 | 32.64 | 16.63 | 32.64 |
| RX0 II | 16.53 | 32.53 | 66.53 | 82.53 |
| 800D | 16.65 | 32.66 | 266.69 | 282.67 |
| GFX 50S II | 16.65 | 32.63 | 666.67 | 682.66 |

The viewport callback led presentation by 15.98–16.02 ms. For the
first response the gap reached 32.68 ms. On the first six selections
the selection end event also preceded viewport presentation by
15.93–15.99 ms. Use the selection attached to the submitted scene.
The current selection at callback time may already have advanced.

Switch to D850 TIFF, DSC00449.HIF, Z50 JPEG and Z6 TIFF with nominal
zoom delays of 0, 50, 150 and 500 ms, respectively. Four prototype
windows gave 20, 18, 18 and 18 submissions. Each had two zero
presentation times on the first photo. Only the first window had
four confirmed viewports at the first check. Leave the second window's
last viewport unknown. In the next two, inspect a second snapshot.

| Last Z6 input | GPU end (ms) | Viewport callback (ms) | First cutoff (ms) | Actual interval to second check (ms) | Presentation recovered (ms from input) |
|---|---:|---:|---:|---:|---:|
| Third window | 5.028 | 16.62 | 18.424 | 64.982 | 32.610 |
| Fourth window | 5.922 | 16.62 | 19.392 | 63.983 | 32.615 |

Only the last submission changed in each second snapshot. Across these
five prototype windows, the first snapshots had 107 submissions,
nine zero presentation times and three outstanding callbacks. They
confirmed 20 of 23 viewports. For those 20, presentation followed the
viewport callback by 15.89–16.02 ms. Response gaps ranged from 15.98
to 49.33 ms.

### Checking the integrated report

Run the four-photo sequence in three separate windows with the
diagnostic build. Keep the first photo in every window. Times are
milliseconds from input, with the viewport callback on the left and
the earliest confirmed presentation on the right. These are functional
checks of the trace. No comparison between builds is implied.

| Window | Submissions | Zero presentation times | D850 | DSC00449 | Z50 | Z6 |
|---|---:|---:|---:|---:|---:|---:|
| 1 | 20 | 2 | 332.82 → 347.907 | 216.65 → 232.651 | 166.67 → 182.649 | 16.65 → 32.656 |
| 2 | 19 | 2 | 174.42 → 190.301 | 216.65 → 232.664 | 166.67 → 182.649 | 16.66 → pending, then 32.654 |
| 3 | 20 | 1 | 377.33 → 393.330 | 250.01 → 265.987 | 183.28 → 199.276 | 16.66 → 32.637 |

Each of the 59 scenes was submitted once and had a GPU end time.
All five zeros were on D850. Its first response pairs were
131.91 → 181.233, 134.57 → 173.634 and 160.66 → 193.322 ms.
In the second window the last Z6 submission finished on the GPU at
2.682 ms. Only a second snapshot 59.207 ms after the first confirmed
presentation at 32.654 ms. The extra wait belongs to the diagnostic
process and is excluded from the measured presentation time.
All eight windows ended with zero UI leases, zero reads and no dropped
trace rows. Windows, WebView and 120 Hz displays still need separate measurements.

### Presentation across pans and timed visits

Extend the same isolated measurement to the other four window
scenarios. Keep the selection ID and the current [LoupeView](../../crates/oxy-core/src/resources/diagnostics.rs)
on every draw. Each view has its own input time. Fit keeps the same
clock from the first visible base through the fitted preview. A second
click can reset the visit clock without selecting a new producer. For
timed visits also record the input position, starting at one. Associate
the presentation with the scene even if the user has since moved on.

Use the same two JPEGs in this order, GFX 100RF then GFX 100 II.
Each cell gives callback → confirmed presentation in ms from that
step. Fit lists base and preview separately. The first and second pans
move out and back respectively. `pan` goes to a corner and `pan-step`
moves 1,024 pixels horizontally. Both windows used a 60 Hz display.

| Replay | JPEG | Zoom viewport | Out | Back | Fit base | Fit preview | Rezoom viewport |
|---|---|---|---|---|---|---|---|
| pan | 100RF | 205.12 → 217.563 | 46.31 → 62.422 | 99.99 → 116.096 | — | — | — |
| pan | 100 II | 83.25 → 99.369 | 33.33 → 49.425 | 83.30 → 99.413 | — | — | — |
| pan-step | 100RF | 353.24 → 369.354 | 49.99 → 66.091 | 49.98 → 49.426 | 16.65 → 32.763 | 433.32 → unconfirmed | 66.69 → 82.781 |
| pan-step | 100 II | 49.99 → 66.097 | 49.99 → 66.092 | 49.99 → 66.088 | 16.64 → 32.754 | 149.99 → 166.090 | 50.00 → 66.089 |

For the 100RF step back, the scene already covered the target at
0.209 ms. It was submitted at 2.317 ms, finished GPU work at
3.389 ms and was presented **before** the application's callback.
After returning to Fit, the base was presented, but the upgrade's
only qualifying scene gave a zero presentation time after GPU work
ended at 429.152 ms. Keep the preview unconfirmed even though its
callback fired and the next zoom was presented. The replay advances
on callbacks. It cannot establish that an observer saw the upgrade.

Use Z50, the same Z50 again, GFX 50S II, Z50 and 800D for both timed
windows. Only the last visit zooms. The preceding cells give
milliseconds to first base / fitted preview, relative to each click.

| Visit | Selection | 80 ms minimum dwell | 500 ms minimum dwell |
|---|---:|---|---|
| Z50 | 1 | zero / no layer | 238.501 / no layer |
| Z50 again | 1 | 41.979 / no layer | 32.774 / 32.774 |
| GFX 50S II | 2 | no layer / no layer | 49.429 / 432.775 |
| Z50 | 3 | 49.434 / no layer | 32.763 / 49.430 |
| 800D zoom | 4 | viewport 415.986 | viewport 382.643 |

In the fast sequence the first click lasted 132.74 ms and the
second 92.54 ms. The first click had a submitted base with zero
presentation time. The third lacked a qualifying draw altogether.
Neither can take credit for a frame from another visit. In the slow
sequence one base for the GFX had zero presentation time but another
confirmed coverage.

The four windows submitted 13, 19, 10 and 20 scenes respectively.
Each had one final outstanding presentation at the first check.
The second snapshots at +55.110, +52.687, +69.078 and +66.577 ms
confirmed those four. Across 62 submissions, three zero timestamps
remained. All GPU end times were available. Each window exited with
zero UI leases, zero reads and zero dropped trace rows. These single
replays check attribution. They do not establish percentiles for
continuous input or for other displays.
