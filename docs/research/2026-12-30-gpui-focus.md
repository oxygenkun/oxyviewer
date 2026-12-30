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
