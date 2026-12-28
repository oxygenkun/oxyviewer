# Browse and zoom replay on macOS, 2026-12-28

The main correctness gain was preserving 100% zoom when the first drawable
or final geometry arrived late. The final GPUI comparison showed little
change in overall JPEG zoom latency. Some runs missed response, shutdown
and quality requirements. The [timing tables](#timing-by-requested-delay)
separate input delays. See [remaining limits](#verification-scope-and-stage-5-decision)
before using these local results to decide on release.

## Method and baselines

Mac mini M1, arm64, 60 Hz, local SSD. Same desktop, default window and scale,
Release builds with the workspace's pinned dependencies and local GPUI styling
changes. Tauri used the packaged custom protocol. Each launch used temporary
application state. Filesystem and server caches were left intact. Independent
processes and the compositor could run concurrently. No comparison relies on
the absolute timestamps of different processes.

The camera JPEG series comprises 30 different files in sorted order from
the local camera corpus. Each process visits all 30, with requested delays of
0, 50, 150 and 500 ms repeated in order. The first selection uses the immediate
shortcut. GPUI schedules delayed input on a frame, so actual delays can be
longer. The rapid series skips at 80 ms and checks the last selection.
The WebView ARW series uses four paths to one file (DSC00529.ARW). The
100-path HIF replay likewise reuses DSC00449.HIF. These catch ordering bugs
but cannot establish camera diversity. Synthetic paths measure scale only.

The first three pairs ran AB, BA, AB. Longer repeats continued alternating order. Values are nearest-rank P50 / P95 / max in ms.
Use the same-version repeats to judge scatter. Require correct final geometry,
no stale selection, and a repeatable benefit before retaining a scheduling
change. Treat fewer than 30 operations in a stratum as exploratory. Do not
equate a short run or a change smaller than one frame with an improvement.

WebView measures input through the first animation callback with a drawable
100% view and through Full with the final DOM dimensions. HEIF tests Full status
and the label only. GPUI measures frame callbacks at the requested ratio,
coverage of a central 256-pixel square, and coverage of the viewport.
These proxies do not measure scanout. GPUI tiled regions must cover the
requested area before counting. WebView has no independent focus-pixel clock.
A missing response is not a zero. The viewport column includes the callback
that detected a wrong size, with the failures listed separately. This matters
when comparing a corrected frame with an earlier incorrect one.

### Stage 0 and 0.1–0.4

Original code at `37f11a1` with the replay instrumentation in `bf301e3`.
An early prototype counted an interim image as Full and was discarded.
In the corrected same-version repeat, 9 of 90 JPEG and 6 of 12 ARW zooms
had incorrect final dimensions in WebView. The first ARW could stay fitted
at about 395 CSS pixels across instead of 4672. Later ARWs could be off by
nearly seven pixels. The problem also occurs before the scheduling refactor.

| Build and host | JPEG responses | Focus / viewport | Full at input | Wrong geometry |
| --- | --- | --- | --- | --- |
| Original GPUI | 16.6 / 168.6 / 249.8 | 316.5 / 941.3 / 1266.7 | 12/90 | 0 |
| Refactor GPUI | 16.7 / 193.1 / 371.4 | 316.5 / 933.4 / 1338.1 | 10/90 | 0 |
| Original WebView | 9 / 274 / 344 | 150 / 758 / 3534 | 30/90 | 16 |
| Refactor WebView | 11 / 263 / 481 | 116 / 909 / 5282 | 27/90 | 18 |

Both WebView ARW samples failed 9/12. GPUI rapid last-photo readiness was
749.9 / 883.2 / 883.2 and 533.2 / 599.9 / 599.9 (three runs each). The same
refactored binaries in the next pair gave JPEG viewport P95 of 733.3 and
568 ms. Tails vary considerably. These data establish neither a speedup
nor timing equivalence in every stratum.

- `122a10a` replaced priority-based ownership in ordinary Full and HEIF
  admission with `FullPurpose`. The Tauri adapter translates its existing
  priority contract once. GPUI passes the purpose explicitly. The selected
  path owns the epoch, including A → B → A. A speculative consumer can only
  attach to a live epoch. Purpose never changes the cache key.
- `9b422f9` moved both directional predecoder loops' bounds, defaults,
  readiness and skip kind into Core and its generated finite offsets.
  The GPUI session resolves adjacent loaded positions. WebView can resolve
  later positions across sparse pages. A video consumes its position. Neither
  host wraps. A grid can collapse bursts while the loupe retains its own
  filtered order. No second catalogue or per-frame IPC was introduced.
- The thumbnail comparison found distinct policies. GPUI admits four jobs,
  counts a retiring read, and walks visible rows before margins. WebView
  reconciles mounted candidates by distance, with separate intent scopes
  and browser image observers. A schedule update does not start a producer.
  Selection, layout and display readiness remain host facts.
- `0aeba3d` consolidated admission checks around source observation, queue
  insertion and reply. Scoped intents, waiter sharing and cancellation
  remain in the render queues. Foreground quiet periods stay in `jobs`.
  Media owns native limits, source revisions and leases. A running native
  call consumes its slot until it returns. The host verifies selection and
  presentation again on receipt.

### Stage 1

| Build and host | JPEG responses | Focus / viewport | Full at input | Wrong geometry |
| --- | --- | --- | --- | --- |
| Refactor GPUI | 16.6 / 142.9 / 173.0 | 283.3 / 733.3 / 816.7 | 12/90 | 0 |
| Trial GPUI | 16.6 / 174.7 / 238.5 | 266.7 / 770.9 / 883.3 | 12/90 | 0 |
| Refactor WebView | 11 / 262 / 299 | 100 / 568 / 3049 | 41/90 | 8 |
| Pixel target WebView | 13 / 275 / 472 | 85 / 543 / 2986 | 44/90 | 0 |

The WebView ARW failures fell from 6/12 to 0/12. The corrected viewport
was ready in 15 / 235 / 235 ms. Kept `cf3c577` for correctness. A pixel target
survives the initial layout and later geometry changes. Relative zoom, Fit
and navigation can supersede it.

The GPUI trial reordered remaining 1024-pixel tiles toward a moving focus.
Focus and whole-viewport times coincided in this JPEG workload. The upper
tail increased, so the viewport tracking and reorder were removed. Kept
`d179cc5` for cancellation before source access, native tile acquisition,
copy and conversion. The active-Full regression proves a promotion uses
one producer with both waiters. Previously the second admission cancelled
the first producer and transferred waiters to a restart. Cache clear now
also fences prepared work and cancels native Full sessions.

### Stage 2

`040e5b0` reuses immutable query pages and independent thumbnail and sidecar
cursors. A replaced prefix rewinds the scan. XMP batches compare source
versions. The 200 × 500 append test visits 100,000 candidates once. A full
prefix walk at each append would visit 10,050,000. The flat list still copies
references for existing consumers. Filtered and sparse replacements can
still require rebuilding the candidate set.

| WebView operation | Before | After |
| --- | --- | --- |
| 100k first page, three runs | 169, 257, 129 | 162, 118, 161 |
| 1100 PNG warmed | 4791, 4524, 4278 | 4775, 4786, 4798 |
| Worst warm viewport per run | 62, 54, 51 | 55, 56, 55 |
| Warm native requests | 0, 0, 0 | 0, 0, 0 |
| HIF filmstrip worst stop | 29, 28, 47 | 29, 28, 28 |
| JPEG response | 12 / 276 / 483 | 14 / 277 / 488 |
| JPEG viewport | 88 / 542 / 2998 | 89 / 525 / 3051 |
| ARW viewport | 17 / 273 / 273 | 6 / 248 / 248 |

All six sessions retained all 1100 thumbnails (84,480,000 decoded bytes).
All 180 JPEG and 24 ARW geometry checks passed. Keep the reduction in
candidate visits. Time to warm the entire folder did not consistently improve.
In all six small-grid runs 600 images loaded, then the old maintenance probe
failed because it looked for native URLs on browser-owned Blob images.
The revised probe acquires native thumbnail leases separately for the
concurrent clear/read/prune check and drops them before checking settlement.

#### Motion trial, reverted

Used the post-burst build with the jump probe as control. The trial entered
fast mode at six viewports per second or a full jump, exited below three or
after 120 ms at rest. GPUI kept four visible slots and limited distant work
to one. WebView kept DOM overscan but suppressed offscreen image requests
during motion. These were trial thresholds. Scroll range and mount lifecycles
differ between hosts, so there is no new shared per-frame IPC.

| SSD, 600 JPEG, three launches | First at worst stop | All at worst stop | WebView requests |
| --- | --- | --- | --- |
| Control | 719, 447, 121 | 1589, 1296, 374 | 1046, 1054, 1045 |
| Trial | 421, 340, 84 | 1533, 1097, 347 | 1210, 1210, 1216 |

Request counts include canceled consumers. They increased in every pair.
GPUI requested 49, 51, 46 items by the third jump in the control and
39, 35, 43 in the trial. Only the first pair both drained
within the 80 s watchdog. Preheat took 11.46 / 16.13 s and hot scroll P95
17.95 / 33.38 ms, with different active-window status.

On a real SMB volume with 383 HIF files, the earlier serial runs had worst
stop P50/P95 of 170/420 ms first and 1182/1407 ms all in WebView.
GPUI reached the three target views in 583/217/300 ms, retained 383 in
6035 ms, P95 16.69 ms with zero repeats and zero intervals above 50 ms.
Under concurrent load, WebView completed only 1/3 controls (3241 ms all)
and 2/3 trials (5798 and 1579 ms all). GPUI completed 2/3 controls and
0/3 trials. The first control already took 5950/6734/4033 ms just to reach
the targets. Timeouts include incomplete warmup. These data cannot isolate
network, compositing and local CPU pressure. Keep the original warm cursor,
slots and overscan. No scheduling change based on network type.

### Stage 3

`79659ac` applies the 256 MiB cache budget before GPUI submits neighboring
Full work when a size is known, again on the projection and at insertion.
When no size is known, a RAW or TIFF requires a matching artifact. HEIF
remains cache-only. An oversize known raster never reaches the producer.
The existing real-camera predecode test consumed the expected warm pixels.
The budget is shared with recent previews. Begin/clear separate removal
from destruction and reject stale generations even after a long decode.

| GPUI, 90 JPEG operations per build | Response | Focus / viewport | Ready | Peak RSS median / max MiB |
| --- | --- | --- | --- | --- |
| Refactor | 33.3 / 129.0 / 366.6 | 300.0 / 799.7 / 966.7 | 12/90 | 1992.9 / 2105.5 |
| Before-production checks | 16.7 / 141.3 / 273.9 | 300.0 / 866.7 / 1933.0 | 12/90 | 1873.6 / 1884.9 |

Final viewport after rapid selection was 566.5 / 699.9 and 599.8 / 733.1
(P50 / max, three runs each). The guard rejects oversize projections before queueing when dimensions are known. Do not infer a zoom improvement. The high outlier motivated
a further paired run below.

### Stage 4

`491bdfd` keeps the earliest still-open burst boundary. On a subsequent
page only this suffix can merge into a later group. The split-page tests
compare against whole-input grouping, including RAW+JPEG groups. Filtering,
representative changes and expansion remain session decisions.

`2dee66b` combines the RGBA tile copy and R/B exchange without changing
decoded source pixels or allocating a second tile. A separate local
optimized Rust replay on a 6000 × 4000 buffer alternated both loops for
30 pairs after warmup, checking identical bytes. Median / P95 of the
whole pass fell from 30.36 / 51.68 to 24.66 / 38.22 ms under compilation
load. This measures neither decoding nor GPU upload. Output and active
raster size are unchanged. No extra memory allowance or workers.

| GPUI Release, 3 × 30 JPEG | Response | Focus / viewport | Ready | Peak RSS median / max MiB |
| --- | --- | --- | --- | --- |
| Two passes | 33.3 / 132.8 / 200 | 366.5 / 966.7 / 1133.3 | 12/90 | 1948.1 / 2138.3 |
| Fused | 33.3 / 123.1 / 310.2 | 300.0 / 799.7 / 1200.0 | 12/90 | 1932.7 / 1982.1 |

All 180 reached the requested ratio. The slowest sample was worse. After
rapid selection, the final viewport took 666.4 / 666.6 vs 633.2 / 799.9
(P50 / max, three runs). Keep the measured copy reduction and verify
tails separately. Both builds include `ef11499`. A temporary release window
on DSC00529.ARW at 73%, two pans, 100% and 200% retained the same subject
detail at the center. The former behavior reset to the image center.
The isolated WebView geometry probe also checked 50/73/91/100/150/200/400%.

## Additional stage 2 and 3 checks

`dbf8ed2` merges changes in filter membership once per GPUI metadata batch.
Membership tests compare the visible order and selected item across additions
and removals. `d296603` resolves one virtual filmstrip window and reuses it
for rendering and scheduling. A Shift selection still resolves the complete
range when requested. `7b53d87` excludes protected decoded browser images
from the 512 MiB available to speculative Full. A test changes the protected
set during decode. The retained limit is checked again on insertion.

Five alternating launches per build, 30 JPEG selections each, overlapped
other work including native builds. Both passed all 150 geometry checks.
Before these WebView changes, response was 15/277/1037 and viewport
132/1882/13033 with 47 ready. After, response was 15/239/1452 and viewport
182/1575/6552 with 42 ready. The HIF filmstrip worst stops were 30, 28, 28
vs 28, 31, 28. All HIF navigation runs passed. One JPEG report was truncated
when the runner stopped its writer. The runner now waits for parseable JSON.
The replacement run passed. These changes reduce work in the tested code
paths. The wall-clock effect under contention is inconclusive.

### Switching roots

`4ae8aa5` exercised the real WebView open action with 21 folders, 96 PNG
files per folder, one distinct color and filename prefix per generation.
A transition required the current first decoded URL in a visible card and
the preceding first URL absent from the cards and retained lookup. On
transition 20 it also required all 96 thumbnails. Three launches completed
all 60 switches. Maximum intermediate wait per launch was 189, 224, 188 ms.
Final waits were 592, 606, 644 ms. Each ended with exactly 7,372,800 decoded
bytes, 96 entries, generation 20, zero UI and zero read leases.

An initial fixed 3 s check found 10 UI leases and zero reads. It fell within
the native 5 s publish grace. The probe now polls only during final drain,
with an 11 s deadline. No grace or release rule changed. The 1,100-item
retention test holds 84,480,000 bytes at the same pixel size. These measures
exclude encoded Blobs, compositor memory and transient allocations.

### Directional predecode experiments

Isolated Release service replay, 30 different JPEGs per run, three launches
per arm in rotated order. The same queue, offset function, foreground cache
and worker limits applied. Base and Full are elapsed ms from selection to
CPU delivery. For a small original the base already satisfies Full. The
replay requested all Full pixels before prefetch, then held the selection
200 ms for a zoom and 500 ms otherwise. The tour checks every seventh photo.
Hits count consumed predecoded Full results, distinct from preview reuse.
CPU is user plus system seconds for the entire test process.

The JPEG path cannot supply an independent cheap fit at this size. The A
trial therefore used the existing direct path for at most one neighbor,
withdrawing it on zoom. AB allowed one after consecutive checks. This
bounds the benefit of changing the count for this path. It does not measure
a new fit decoder or the complete proposed interest detector.

| Sequence | Arm | Base | Full | First Full | Last Full | Hits / decodes | CPU s by run |
| --- | --- | --- | --- | --- | --- | --- | --- |
| zoom | control | 221/444/511 | 427/919/969 | 26, 21, 23 | 699, 558, 529 | 3 / 12 | 16.62, 17.56, 16.81 |
| zoom | a | 242/669/847 | 486/1118/2317 | 39, 20, 28 | 1207, 544, 536 | 0 / 0 | 20.41, 15.96, 15.99 |
| zoom | ab | 223/498/920 | 423/1052/2000 | 62, 26, 30 | 545, 1034, 617 | 3 / 9 | 19.52, 16.65, 16.88 |
| tour | control | 298/980/1202 | 541/1836/3035 | 24, 26, 25 | 632, 720, 799 | 6 / 12 | 17.93, 17.1, 22.64 |
| tour | a | 248/545/878 | 469/1112/1528 | 26, 26, 22 | 556, 545, 572 | 5 / 12 | 18.96, 16.24, 18.87 |
| tour | ab | 230/449/622 | 437/1048/1309 | 43, 25, 23 | 553, 560, 682 | 5 / 12 | 18.18, 16.44, 17.81 |

| 80 ms HIF | Sessions | Final Full | Tail sum ms | CPU s |
| --- | --- | --- | --- | --- |
| control | 5, 6, 8 | 892, 838, 764 | 6423, 7608, 4879 | 7.43, 7.2, 8.31 |
| ab | 9, 10, 6 | 3735, 567, 636 | 11553, 4657, 5540 | 16.98, 10.22, 11.68 |
| abc | 14, 5, 13 | 653, 712, 602 | 4568, 4097, 3445 | 12.94, 5.06, 8.5 |

In the rapid series the next HIF selection came after 80 ms. No neighbor
was admitted before the next selection, so control and AB exercise the
same path and show the spread between runs. ABC added an experimental
wait of at most 80 ms on the expensive miss path only for selections
4–29, checking cancellation during the wait. The known final Actual input
bypassed it. This uses the known trace, which favors the trial. Tail sums
add time from first cancellation through native session return, excluding
the final session. Intervals can overlap and do not equal blocked time.

Six initial instrumented launches failed before reaching the test. They
were repeated as a separate round. All 27 valid sessions drained UI and
read leases with no dropped trace rows. Other load during the experiment
included the long-running service loop. A saved decodes at the cost of
lost hits. AB produced the same number of zoom hits with three fewer
decodes, but a higher zoom P95. ABC reduced measured tail sums without
consistently reducing session starts, CPU or final wait relative to AB.
The trial code was removed. Keep the default of two, no delay on Full
and no zoom debounce.

### Repeated panning and memory

Three passes through each set in a single process. Each selection first
requested 100%, then panned to the top left and back to center. Coverage
is sampled on application frames. RSS is the per-process high-water mark.

| Photos × 3 | First viewport | Viewport | Corner | Return | Reused base | RSS MiB |
| --- | --- | --- | --- | --- | --- | --- |
| 2 | 226.88 | 33.1/1020.7/1020.7 | 16.7/16.7/16.7 | 16.6/23.8/23.8 | 4/6 | 910.6 |
| 4 | 157.39 | 33.1/749.9/749.9 | 16.6/16.7/16.7 | 16.6/16.7/16.7 | 8/12 | 1639.1 |
| 8 | 147.67 | 100/883.3/1033.3 | 16.7/16.7/16.7 | 16.6/16.7/16.7 | 16/24 | 1651.1 |
| 12 | 160.46 | 216.7/950/1150 | 16.7/33.3/33.3 | 16.6/33.3/33.4 | 11/36 | 1807.0 |

All four final runs completed, with 78 viewports and 156 pan callbacks.
Earlier attempts lost Actual on selection 1 in two 2-photo runs and on
selection 2 in an 8-photo run. One 4-photo replay stopped advancing and
was terminated. In one failure the probe observed Fit with factor 1 and
zoom disabled. Its cause is unresolved. There is no retry inside the
probe to conceal it. Two 102 MP GFX images took 1214.53 and 1066.68 ms to
reach the viewport in the earlier replay. Corner and return waits were
66.64/166.63 and 133.31/299.99 ms respectively. The later loaded run took
3616.19 and 733.33 ms to reach the viewport. The sample is too small for
a change to region decoding.

## Release verification

### Cumulative comparison

A further five paired GPUI launches of the original and final production
paths yielded 150/150 correct each, including 40 immediate, 40 at 50 ms,
35 at 150 ms and 35 at 500 ms. Both had 20 Full results at input. Response
was 33.3/151.9/199.9 vs 33.2/148/254, focus 300/825.2/900 vs
333.1/816.7/929.1 and viewport 300/825.2/900 vs 333.1/822/929.1. Peak RSS
median/max was 1995.2/2089.3 vs 1954.9/2105.8 MiB. The 50 ms and 500 ms
viewport P95 grew by roughly one frame. The other groups were almost
unchanged. This does not demonstrate a general reduction in zoom latency.

Repeating the WebView comparison without a concurrent release build gave
90/90 correct in both versions. Response was 14/280/412 vs 14/278/287,
viewport 98/531/3266 vs 91/552/3083, with 39 vs 35 ready. The repeated
ARW sample passed all 12 layouts per arm but viewport P95 changed from
246 to 465 ms. This small sample prompted further launches.

### Camera selection and cancellation

| Real input sequence | Response | Focus / viewport | Ready before input |
| --- | --- | --- | --- |
| GPUI, 30 distinct HIF | 16.6/16.7/211.2 | 216.6/1066.5/1083.3 | 5/30 |
| GPUI, 30 embedded-preview RAW | 16.6/16.7/143.8 | 183.3/349.9/427.2 | 6/30 |
| WebView, 30 distinct HIF | 14/28/289 | 617/3944/4066 | 2/30 (status) |
| WebView, 3 × 30 embedded-preview RAW | 15/208/244 | 196/690/870 | 21/90 |

For 2663.CR3, a 6000 × 4000 JPEG represents a square 4000 × 4000 crop.
The original WebView probe wrongly required the frame to match the JPEG
dimensions. The revised probe checks the clipped frame and the scaled
underlying raster separately. All 90 corrected RAW checks passed.

GPUI rapid over 100 JPEGs reached the final viewport in 483.1 ms at
the 80 ms setting and 509.4 ms at 500 ms. WebView selected the final
6240-pixel image at the slower setting and showed it at 100% in 20 ms.
The separate rapid traces over 30 RAW and 30 HIF took 299.9 and 433.3 ms
to reach the last viewport. The latter started nine native sessions for
30 requests. A canceled session still ran for 1931 ms. `d0b7501` checks
cancellation before mapping and after ImageIO returns, before allocating
and copying the Rust raster. An explicit cancellation test covers both
checks and the native buffer has an owning guard.

A traced 100-JPEG run recorded 202 Core requests, 200 starts and two
hits. Returned diagnostics reported 935,382,430 source bytes. Direct
JPEG pixels are materialized after the Core projection, so those counts
cannot quantify all wasted decoding. A shorter trace dropped two rows and
was excluded from producer counts. In HIF the normal preview queue and
native session events are separate. Missing byte counters are unknown.

Three further paired HIF traces under load gave last viewport times
917, 550, 867 vs 900, 1067, 1167 ms before and after the native guard.
At lighter load the next six controls took 1233, 350, 317, 1150, 433,
467 ms. Five complete guarded runs took 500, 400, 1183, 1033, 400 ms.
A sixth reached the viewport in 433 ms with zero leases, then missed
the 3 s Core shutdown deadline. It failed and retained its isolated
profile under the existing timeout policy. In complete runs the largest
observed cancellation tails were 3452 vs 3305 ms. These include time
inside non-preemptible native code. Preserve the deadline and report
unfinished sessions in failed traces as well.

### Existing budgets and quality

| Release check | Observations in ms unless specified |
| --- | --- |
| 100k first page | 164/279 median/P95, repeated at 180/246 under other load |
| Cold ARW, JPEG, HIF preview | 128/130, 76/77, 46/52 median/P95 |
| Warm ARW, JPEG, cached HIF preview | 60/116, 92/110, 53/54 median/P95 |
| GPUI full ARW first frame | 273.57, 244.12, 414.50 |
| GPUI full ARW delivery | 383.07, 349.83, 333.15 |
| GPUI HIF first thumbnail | 49.93, 49.91, 49.95 |
| GPUI HIF Full | 366.62, 333.28, 333.30 |
| GPUI jump, 600 JPEG | zero errors, repeat requests and warm intervals above 50 ms |
| GPUI loop | 10 deliveries, 89 RSS observations, peak 2,119,581,696 bytes |
| Maintenance | four concurrent native leases at clear/prune, none after settlement |

Both HEIF sharpening modes delivered tiles then used the cached artifact,
with zero final leases. The existing video, navigation and folder retention
replays passed. An isolated mixed WebView test used two directories of
100 camera JPEGs with generated sidecars on private copies. All three tag
scans completed 200 files with zero failures. When the viewer switched
photos a second scan was running in every launch. The next image loaded
after 39, 45 and 39 ms. This run does not test concurrent face analysis.

| Service stage, 19 camera files | First P50/P95 ms | Repeat P50/P95 ms |
| --- | --- | --- |
| Metadata | 2.058/19.140 | — |
| Thumbnail | 124.371/429.597 | 0.044/0.228 |
| Preview | 162.917/604.830 | 1.151/5.472 |
| Full | 687.911/2140.768 | 4.988/7.010 |

The eight orientation controls passed. The quality run generated 136
snapshots and reported zero tile mismatches. The camera window service
suite passed its timing budgets, with four color failures among 27 inputs
including controls. Re-running the preserved original quality binary
reproduced the same deviations at threshold 3. Values were 4.22 for
2713.RW2, 5.44 for 4915.ARW, 4.36 native and 5.07 Full for `_PAN0301.HSP`,
and 24.77 for DSC_0090.NEF. No thresholds or references were changed.

Initial window runs stopped advancing on selections 4 and 3 with 204
and 48 tiles available. Subsequent visible runs completed both orders.
Forward passed 19 inputs with 2063.5 MiB peak RSS. Reverse under load
reached 1843 MiB and missed the 800 ms first-frame budget on sigma_fp.DNG
(916.63 ms) and fujifilm_gfx_50r.JPG (1233.29 ms). Repeating reverse after
the build finished passed all 19, with 649.94 ms worst first frame and
2333.73 MiB peak RSS against a 2560 MiB limit. Window checks include
ordered metadata, dimensions, full tile bytes, opens, lease drain and stop.

### Sensor development

Three independent launches per binary. Each requested Actual at 0, 50 and
150 ms respectively. GPUI delivered Developed artifacts from RawSensor.
The first pair overlapped compilation. Each cell contains all three
viewport waits in ms, rounded to the nearest ms. These small sets are
independent of embedded-JPEG measurements.

| File | Original GPUI | Final GPUI | Final WebView |
| --- | --- | --- | --- |
| 1865.RAF | 19629, 13074, 22557 | 17151, 11843, 19760 | 19495, 20192, 19137 |
| 3255.ARQ | 1867, 1250, 4083 | 1150, 1167, 2900 | 2762, 3386, 2131 |
| 4722.NEF | 2967, 2333, 5850 | 2850, 2233, 4050 | 4415, 6462, 2888 |

### Thirty-minute service replay

A window loop stopped on selection 90 with 70 tiles ready after about 152 s.
An independent Release service test therefore kept one profile and GPUI
service instance alive, cycling through 12 real JPEGs, holding each full
set of CPU tiles for three seconds. It completed 494 selections, with
226 preview reuses. The test verified total coverage, zero UI and read
leases after the publish grace, shutdown within three seconds and zero
active workers. Sampled process RSS at approximately one-second intervals
with other test processes and builds active. Only this PID was counted.

| Elapsed minutes | Samples | RSS MiB P50/P95/max |
| --- | --- | --- |
| 0–5 | 296 | 857.7/1368.7/1647.8 |
| 5–10 | 295 | 665.5/1080.7/1267.2 |
| 10–15 | 296 | 859.8/1312.7/1629.3 |
| 15–20 | 297 | 992.5/1487.9/1758.3 |
| 20–25 | 296 | 1040.2/1477.7/1640.8 |
| 25–30 | 294 | 951.8/1407.3/1627.5 |

RSS varied with the working set and other machine activity. Peaks are
nonmonotonic. The later medians exceed the first, so these measurements
cannot demonstrate a stable GPU or whole-application memory plateau.
The replay does not allocate renderer textures or exercise window teardown.

### Failure trace follow-up

`416cd08` preserves opt-in event rows on failed runs, including a partial
snapshot if Core times out. A simulated child verified that only trace
lines enter the trace field. Eight more alternating 30-HIF sequences per
version included compilation and a short service test during early runs.

| ImageIO copy guard | Completed viewport waits, ms | Reached viewport but missed shutdown, ms | Missing viewport |
| --- | --- | --- | --- |
| Before | 2733, 1950, 1966, 867, 1033, 567 | 1183, 933 | 0 |
| After | 2267, 833, 900, 967, 1467, 433 | 1550 | 1 |

All three shutdown failures reported zero leases. In the instrumented
failure, the normal queue had a matching end for every start. Native
session 23 started at 1.890 s and still had no end at shutdown. Session
30 had already ended at 4.162 s. No rows were dropped. In the incomplete
run, selection 30 had responded at 16.6 ms but did not report full coverage
before the separate 28 s harness watchdog. It was stopped. The copy guard
saves a raster allocation for an already canceled native return. These
runs provide no basis for promising a bounded native return or a faster
last image. Keep the timeout visible. A [subsequent comparison](2026-12-28-imageio-cancellation.md)
tested checks inside ImageIO, including a separate loaded series.

A final WebView pass completed three runs each of video playback, small-grid
maintenance, 1100-image retention and warm JPEG and ARW. Warm median/P95
was 112/139 ms for JPEG and 105/111 ms for ARW.

### Additional ARW launches

Ten further pairs alternating order, one four-path session per build in
each pair. Every geometry check passed. Before and after the WebView
budget guard and filmstrip change the aggregate viewport P50/P95/max was
112/382/451 and 134/386/401 ms. The earlier 219 ms difference in P95 did
not recur at this sample size. The 401 ms late result remains an outlier.

| Requested delay | Before, viewport ms | After, viewport ms |
| --- | --- | --- |
| 0 | 347, 329, 435, 380, 382, 451, 276, 290, 380, 262 | 386, 352, 319, 363, 355, 347, 302, 263, 343, 388 |
| 50 | 185, 182, 199, 182, 209, 150, 132, 166, 231, 100 | 332, 183, 216, 165, 185, 134, 166, 133, 218, 216 |
| 150 | 112, 133, 100, 86, 65, 65, 17, 50, 84, 14 | 133, 101, 217, 101, 99, 33, 67, 18, 67, 401 |
| 500 | 3, 3, 2, 2, 2, 2, 2, 2, 2, 2 | 2, 2, 2, 2, 2, 2, 3, 2, 2, 2 |

### First three seconds versus folder drain

100 distinct JPEG files, including large images, local SSD, fresh profiles,
AB/BA/AB. The first 3 s is a prefix of the same launch from the folder-open
request. Byte estimates count reported source bytes once per filename with
a completed result by that point. They exclude in-flight reads, unwitnessed
disk operations and cache writes. This does not simulate closing at 3 s.

| WebView version | First page ms | Retained at 3 s | Source MiB at 3 s | Warm ms | Worst stop ms |
| --- | --- | --- | --- | --- | --- |
| Admission refactor | 134, 125, 108 | 61, 63, 64 | 271.5, 278.0, 284.1 | 10879, 9611, 9391 | 56, 55, 53 |
| Final | 163, 126, 109 | 56, 56, 63 | 262.6, 262.6, 278.0 | 9688, 9630, 9630 | 50, 53, 58 |

All six retained 100 decoded thumbnails using 72,894,464 bytes, reported
935,382,430 source bytes at drain and made zero new native requests during
warm scrolling. Each launch returned 16 visible and 34 nearby results,
with 51–57 preload replies. Total replies can exceed producer count.
Fewer thumbnails were ready at 3 s on the final build. These runs show
no total byte reduction. The first attempt timed out after retaining all
100 because the runner omitted the scenario's expected count. `efb34e3`
forwards that existing field. A 96-image regression ran three times.

The GPUI scroll probe on the same inputs produced a first grid callback
after 187.59 ms on the original and 302.71 ms on the final version.
The runs did not reach the joint warm condition for thumbnails and metadata
before the 45 s and 35 s outer watchdogs, respectively. The final version
had used 1.98 CPU seconds and 374.3 MiB RSS at 3 s in the latter run.

A longer attempt gave the original a 32.8 s process lifetime with 11.24 CPU
seconds, 667.4 MiB peak RSS and 16.79 ms hot P95. The pre-fix candidate
still had no warm callback after 90 s. At 18 s the native sampler showed
idle thumbnail and metadata workers and the main thread waiting for events.
A stack sample alone cannot identify the cursor position.

Inspection found a missed wakeup. Metadata admission follows the retained
thumbnail count, but finishing an offscreen thumbnail need not cause a
render. The last partial batch could wait for unrelated input.
`4475ec5` resumes an idle cursor when a batch or the loaded prefix is ready.
A 100-entry regression reaches 32, 64, 96 and 100 without re-requesting
visible entries. Each of three Release launches then warmed all 100 with
zero errors, zero repeated hot requests and no intervals above 50 ms.
The windows reported inactive and 54 of 100 intervals exceeded two 60 Hz
periods in each run. Do not compare that cadence to an active 60 Hz run.

| Run | First grid ms | CPU s / RSS MiB at 3 s | Warm ms | Hot P95 ms | Whole process CPU s / peak RSS MiB |
| --- | --- | --- | --- | --- | --- |
| 1 | 167.53 | 1.71 / 384.3 | 14184.52 | 33.36 | 14.51 / 673.3 |
| 2 | 159.58 | 2.27 / 402.4 | 14359.97 | 33.34 | 14.60 / 667.4 |
| 3 | 176.73 | 3.18 / 412.8 | 12776.98 | 33.35 | 13.73 / 583.4 |

With the independent progress probe in `c6a662f`, three additional runs
showed 64/64, 59/58 and 69/63 thumbnails/summary cursor at 3175, 3262
and 3260 ms. They warmed in 8506, 9565 and 7139 ms, all retaining 100,
again with no repeat requests, errors or intervals above 50 ms. The
600-file jump replay reached its three destinations in 89, 78 and 117 ms
and warmed in 3354 ms. A final 30-JPEG zoom replay passed, with response
16.6/107.4/147.2 and focus and viewport 283.3/756.6/850 ms. Both the
pre-fix failures and the successful original run matter. This establishes
that the final builds can drain repeatedly on the fixture, without
isolating the cause of every timeout or demonstrating a general speedup.

## Verification scope and stage 5 decision

- The workspace passed formatting, dependency and contract generation and
  consistency checks, TypeScript, the production frontend build and all 613
  frontend tests. Both workspace Clippy and test runs passed, with and
  without `oxy-core/contracts` (1240 passed, 72 ignored per test run).
  Changes after this matrix were checked with the affected frontend tests,
  builds, GPUI Clippy and GPUI tests (122 passed in the final Release run, six ignored). The
  fixture-dependent predecode and mixed camera lease tests also passed.
  Existing ts-rs attribute and frontend chunk warnings were observed.
- The native presentation and queue changes kept the existing thread,
  cache and decode limits. No new dependency, normal-path delay, speculative
  priority increase, per-frame IPC or continuous polling. Synthetic tests
  check promotion with both consumers alive, A → B → A, generation fences,
  cache clear, native cancellation, shutdown, stale predecode rejection
  and source or geometry changes. The separate camera comparisons
  above still have failures.
- This Mac only provides a 60 Hz display. No 120 Hz, removable volume,
  Windows or Linux comparisons. The SMB results cover browsing, without a
  full zoom timing matrix on that volume. No deliberate disconnect of a
  mounted share. Network failure, source replacement and corrupt-input
  behavior are covered only where isolated tests exist. No physical scanout
  or independent WebView focus pixels. The two-frame response objective
  remains open, particularly when a thumbnail appears before the application
  knows source geometry. Frame callbacks can stall when a window is covered.
- CPU figures include the whole measured process. Trace counters omit
  unknown bytes, shared backing stores, platform caches and GPU uploads.
  They cannot allocate all work to analysis, visible display and discarded
  speculative results, or distinguish overlap from time blocking a new
  target. Browser process and GPU memory were not separately instrumented.
  The initial folder switch replay covered WebView. The [GPUI follow-up](2026-12-28-browse-work.md#switching-directories)
  checks image retirement, with separate sparse paging and texture measurements.
  A short visit and full drain have not been compared for every workload.
  The automation does not establish a complete 100k jump/filter/Shift-selection timeline.
- The existing gate checks in tag scan, library indexing and snapshot
  persistence remain in place. No per-volume tuning, universal pressure
  threshold, or new 10%/5% frame quotas were enabled. Missing evidence
  includes the cost of GPU upload vs merge and release, progress during
  simultaneous indexing, tag scanning, person inference and video seeking,
  and real hardware with a second refresh rate. This platform
  cannot run the Windows DirectML verification harness. An individual
  tag scan or video check does not establish fairness for all these jobs.
- Keep whole-folder retention. Changing the retained set would change
  backward scrolling and offline behavior. The sensor development timings
  warrant further backend-specific investigation. They do not yet validate
  regional decoding, color consistency or boundary pixels for those inputs.
  Keep the existing large-JPEG path. Do not change the native presentation
  architecture or send pixels over JSON on the basis of these proxies.

Use the [replay instructions](../PERF_E2E.md) with the same ordered files
and separate profiles. For comparison builds set `OXY_GPUI_BINARY` and
`OXY_GPUI_REPORT_DIR` or pass `--app` to the WebView runner. Capture traces
only in separate diagnostic sessions. Keep paths, sidecars and isolated
profiles out of published reports.

## Timing by requested delay

One row per build and delay. Times are ms from input, nearest-rank
P50/P95/max. For GPUI, focus equals viewport unless shown separately.
WebView has no focus marker. Ready means Full at the time of the command,
a conservative proxy for ready pixels. Missing response callbacks are
listed separately from wrong geometry. The four delays occur at different
photo positions. Compare builds within a delay, never delays with each other.
The four-path ARW test has one operation per delay per launch. Its viewport
values below are individual observations in launch order. The early traces
measure the first attempted final layout, including failed attempts.

### Ownership and admission

| Host and build | Delay | N | Ready | Response | Focus / viewport¹ | Wrong / missing | First viewport |
| --- | --- | --- | --- | --- | --- | --- | --- |
| GPUI original | 0 | 24 | 0 | 16.5/215.1/225.6 | 399.8/799.7/1033 | 0 / 0 | 168.6 |
| GPUI original | 50 | 24 | 0 | 16.7/190.6/249.8 | 683.4/1066.7/1266.7 | 0 / 0 | 807.3 |
| GPUI original | 150 | 21 | 0 | 16.7/24.2/25.4 | 250/383.3/616.7 | 0 / 0 | 116.7 |
| GPUI original | 500 | 21 | 12 | 16.7/25.1/25.8 | 23.3/500/600 | 0 / 0 | 283.4 |
| GPUI refactor | 0 | 24 | 0 | 16.5/233.8/253.7 | 366.5/816.4/933.1 | 0 / 0 | 144.6 |
| GPUI refactor | 50 | 24 | 0 | 16.7/224.4/371.4 | 533.4/1324.4/1338.1 | 0 / 0 | 759.7 |
| GPUI refactor | 150 | 21 | 0 | 16.7/33.3/33.4 | 250/366.6/383.3 | 0 / 0 | 133.3 |
| GPUI refactor | 500 | 21 | 10 | 16.7/33.3/33.3 | 116.7/433.3/699.3 | 0 / 0 | 333.4 |
| Web original | 0 | 24 | 8 | 191/344/344 | 191/709/758 | 16 / 14 | 104 |
| Web original | 50 | 24 | 2 | 14/279/281 | 250/3299/3534 | 0 / 0 | 544 |
| Web original | 150 | 21 | 2 | 14/16/16 | 116/217/250 | 0 / 0 | 3 |
| Web original | 500 | 21 | 18 | 2/4/6 | 2/301/332 | 0 / 0 | 116 |
| Web refactor | 0 | 24 | 7 | 206/319/319 | 205/644/909 | 17 / 13 | 113 |
| Web refactor | 50 | 24 | 2 | 14/198/481 | 264/3282/5282 | 1 / 1 | 531 |
| Web refactor | 150 | 21 | 0 | 9/16/16 | 101/437/515 | 0 / 0 | 16 |
| Web refactor | 500 | 21 | 18 | 2/7/15 | 2/116/599 | 0 / 0 | 116 |
| ARW original | 0 | 3 | 0 |  | 228, 351, 243 | 3 / 3 | 228 |
| ARW original | 50 | 3 | 0 | 13, 15, 3 | 114, 164, 102 | 3 / 0 | 114 |
| ARW original | 150 | 3 | 0 | 15, 3, 14 | 15, 34, 30 | 3 / 0 | 15 |
| ARW original | 500 | 3 | 3 | 4, 3, 2 | 4, 3, 2 | 0 / 0 | 4 |
| ARW refactor | 0 | 3 | 0 |  | 325, 242, 409 | 3 / 3 | 325 |
| ARW refactor | 50 | 3 | 0 | 15, 3, 14 | 165, 100, 214 | 3 / 0 | 165 |
| ARW refactor | 150 | 3 | 0 | 16, 32, 3 | 49, 215, 34 | 3 / 0 | 49 |
| ARW refactor | 500 | 3 | 3 | 2, 3, 2 | 2, 3, 2 | 0 / 0 | 2 |

With a base at input, response samples / operations and timings were GPUI original 84/84 at 16.6/24.2/25.8, 0 over two frames. GPUI refactor 84/84 at 16.6/33.3/33.4, 4 over two frames. Web original 73/84 at 8/226/344, 8 over two frames. Web refactor 74/84 at 9/244/319, 8 over two frames.

### Pixel target and tile order trial

| Host and build | Delay | N | Ready | Response | Focus / viewport¹ | Wrong / missing | First viewport |
| --- | --- | --- | --- | --- | --- | --- | --- |
| GPUI refactor | 0 | 24 | 0 | 16.5/171.1/173 | 366.5/699.7/699.8 | 0 / 0 | 173.0 |
| GPUI refactor | 50 | 24 | 0 | 16.7/142.9/143.2 | 483.4/816.7/816.7 | 0 / 0 | 709.5 |
| GPUI refactor | 150 | 21 | 0 | 16.6/16.7/16.7 | 216.6/300/316.7 | 0 / 0 | 116.7 |
| GPUI refactor | 500 | 21 | 12 | 16.6/16.7/16.7 | 16.7/266.7/266.7 | 0 / 0 | 266.7 |
| GPUI trial | 0 | 24 | 0 | 16.4/178.7/179.5 | 333.3/699.8/716.4 | 0 / 0 | 178.7 |
| GPUI trial | 50 | 24 | 0 | 16.6/190.4/238.5 | 483.4/874/883.3 | 0 / 0 | 756.4 |
| GPUI trial | 150 | 21 | 0 | 16.6/16.7/16.7 | 216.6/316.6/316.7 | 0 / 0 | 100.0 |
| GPUI trial | 500 | 21 | 12 | 16.6/16.7/16.7 | 16.7/266.7/283.3 | 0 / 0 | 266.7 |
| Web refactor | 0 | 24 | 16 | 212/294/294 | 212/526/626 | 8 / 6 | 79 |
| Web refactor | 50 | 24 | 4 | 13/238/299 | 194/3016/3049 | 0 / 0 | 568 |
| Web refactor | 150 | 21 | 3 | 9/16/17 | 60/104/116 | 0 / 0 | 3 |
| Web refactor | 500 | 21 | 18 | 2/6/9 | 2/83/92 | 0 / 0 | 92 |
| Web pixel | 0 | 24 | 16 | 191/279/308 | 227/543/574 | 0 / 0 | 113 |
| Web pixel | 50 | 24 | 6 | 12/214/472 | 180/2971/2986 | 0 / 0 | 508 |
| Web pixel | 150 | 21 | 4 | 13/16/16 | 60/99/99 | 0 / 0 | 3 |
| Web pixel | 500 | 21 | 18 | 2/3/3 | 2/60/168 | 0 / 0 | 36 |
| ARW refactor | 0 | 3 | 0 |  | 297, 221, 221 | 3 / 3 | 297 |
| ARW refactor | 50 | 3 | 0 | 16, 3, 15 | 100, 117, 96 | 3 / 0 | 100 |
| ARW refactor | 150 | 3 | 3 | 2, 3, 2 | 2, 3, 2 | 0 / 0 | 2 |
| ARW refactor | 500 | 3 | 3 | 6, 3, 5 | 6, 3, 5 | 0 / 0 | 6 |
| ARW pixel | 0 | 3 | 0 | 136, 151, 143 | 235, 234, 226 | 0 / 0 | 235 |
| ARW pixel | 50 | 3 | 0 | 15, 16, 16 | 99, 100, 115 | 0 / 0 | 99 |
| ARW pixel | 150 | 3 | 2 | 2, 15, 2 | 2, 15, 2 | 0 / 0 | 2 |
| ARW pixel | 500 | 3 | 3 | 6, 6, 5 | 6, 6, 5 | 0 / 0 | 6 |

With a base at input, response samples / operations and timings were GPUI refactor 84/84 at 16.6/16.7/16.7, 0 over two frames. GPUI trial 84/84 at 16.6/16.7/16.7, 0 over two frames. Web refactor 81/84 at 10/243/294, 16 over two frames. Web pixel 84/84 at 12/274/308, 16 over two frames.

### Page cursors

| Host and build | Delay | N | Ready | Response | Focus / viewport¹ | Wrong / missing | First viewport |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Web pixel | 0 | 24 | 15 | 161/310/325 | 216/542/577 | 0 / 0 | 115 |
| Web pixel | 50 | 24 | 6 | 14/328/483 | 195/2988/2998 | 0 / 0 | 527 |
| Web pixel | 150 | 21 | 5 | 8/16/19 | 60/117/118 | 0 / 0 | 8 |
| Web pixel | 500 | 21 | 18 | 2/3/3 | 2/54/88 | 0 / 0 | 88 |
| Web pages | 0 | 24 | 15 | 207/277/312 | 227/525/527 | 0 / 0 | 76 |
| Web pages | 50 | 24 | 6 | 12/469/488 | 181/2984/3051 | 0 / 0 | 503 |
| Web pages | 150 | 21 | 3 | 15/16/17 | 64/118/122 | 0 / 0 | 6 |
| Web pages | 500 | 21 | 18 | 2/9/16 | 2/66/93 | 0 / 0 | 66 |
| ARW pixel | 0 | 3 | 0 | 133, 126, 94 | 232, 222, 273 | 0 / 0 | 232 |
| ARW pixel | 50 | 3 | 0 | 16, 18, 2 | 99, 134, 100 | 0 / 0 | 99 |
| ARW pixel | 150 | 3 | 2 | 2, 2, 3 | 17, 2, 3 | 0 / 0 | 17 |
| ARW pixel | 500 | 3 | 3 | 5, 3, 5 | 5, 3, 5 | 0 / 0 | 5 |
| ARW pages | 0 | 3 | 0 | 137, 128, 164 | 235, 229, 248 | 0 / 0 | 235 |
| ARW pages | 50 | 3 | 0 | 2, 15, 16 | 100, 132, 132 | 0 / 0 | 100 |
| ARW pages | 150 | 3 | 3 | 3, 5, 2 | 3, 5, 2 | 0 / 0 | 3 |
| ARW pages | 500 | 3 | 3 | 5, 5, 6 | 5, 5, 6 | 0 / 0 | 5 |

With a base at input, response samples / operations and timings were Web pixel 84/84 at 10/263/325, 15 over two frames. Web pages 84/84 at 13/260/312, 15 over two frames.

### Neighbor admission

| Host and build | Delay | N | Ready | Response | Focus / viewport¹ | Wrong / missing | First viewport |
| --- | --- | --- | --- | --- | --- | --- | --- |
| GPUI refactor | 0 | 24 | 0 | 33.1/188.7/216.8 | 366.6/733.1/799.7 | 0 / 0 | 188.7 |
| GPUI refactor | 50 | 24 | 0 | 33.3/129/366.6 | 500/933.3/966.7 | 0 / 0 | 766.6 |
| GPUI refactor | 150 | 21 | 0 | 33.3/33.3/33.4 | 233.3/333.3/366.6 | 0 / 0 | 83.3 |
| GPUI refactor | 500 | 21 | 12 | 33.3/33.3/33.3 | 33.3/266.7/300 → 33.3/300/300 | 0 / 0 | 266.6 |
| GPUI guard | 0 | 24 | 0 | 16.5/145.3/197.3 | 366.6/716.4/1933 | 0 / 0 | 143.9 |
| GPUI guard | 50 | 24 | 0 | 16.7/141.3/273.9 | 500/1058/1366.7 | 0 / 0 | 709.7 |
| GPUI guard | 150 | 21 | 0 | 16.7/33.4/33.4 | 216.8/366.7/500 | 0 / 0 | 116.6 |
| GPUI guard | 500 | 21 | 12 | 16.7/33.4/33.4 | 33.4/266.7/616.9 | 0 / 0 | 266.7 |

With a base at input, response samples / operations and timings were GPUI refactor 84/84 at 33.2/33.3/33.4, 4 over two frames. GPUI guard 84/84 at 16.6/33.4/33.4, 8 over two frames.

### BGRA conversion

| Host and build | Delay | N | Ready | Response | Focus / viewport¹ | Wrong / missing | First viewport |
| --- | --- | --- | --- | --- | --- | --- | --- |
| GPUI two passes | 0 | 24 | 0 | 33.2/156.2/165.8 | 433.2/899.7/899.8 | 0 / 0 | 132.8 |
| GPUI two passes | 50 | 24 | 0 | 33.3/166.7/200 | 666.7/1105.5/1133.3 | 0 / 0 | 733.3 |
| GPUI two passes | 150 | 21 | 0 | 33.3/33.4/33.4 | 266.7/400/633.3 | 0 / 0 | 133.3 |
| GPUI two passes | 500 | 21 | 12 | 33.3/33.3/33.3 | 33.3/466.6/566.8 | 0 / 0 | 300.0 |
| GPUI fused | 0 | 24 | 0 | 33.2/161.3/310.2 | 399.9/766.3/799.7 | 0 / 0 | 161.3 |
| GPUI fused | 50 | 24 | 0 | 33.3/133.3/183.3 | 533.3/900/1200 → 533.3/900/1200 | 0 / 0 | 783.3 |
| GPUI fused | 150 | 21 | 0 | 33.3/33.4/33.4 | 266.7/366.7/400 | 0 / 0 | 133.3 |
| GPUI fused | 500 | 21 | 12 | 33.3/33.3/33.3 | 33.3/433.3/466.6 | 0 / 0 | 300.0 |

With a base at input, response samples / operations and timings were GPUI two passes 84/84 at 33.3/33.4/33.4, 10 over two frames. GPUI fused 85/85 at 33.3/33.4/33.4, 13 over two frames.

### Browser admission and filmstrip under load

| Host and build | Delay | N | Ready | Response | Focus / viewport¹ | Wrong / missing | First viewport |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Web before guard | 0 | 40 | 16 | 74/280/353 | 224/609/2009 | 0 / 0 | 86 |
| Web before guard | 50 | 40 | 3 | 14/507/1037 | 275/5649/13033 | 0 / 0 | 2237 |
| Web before guard | 150 | 35 | 1 | 16/17/17 | 99/566/633 | 0 / 0 | 166 |
| Web before guard | 500 | 35 | 27 | 2/15/17 | 2/784/1882 | 0 / 0 | 1882 |
| Web guard | 0 | 40 | 11 | 28/260/310 | 224/685/1812 | 0 / 0 | 80 |
| Web guard | 50 | 40 | 0 | 15/263/1452 | 383/3337/6552 | 0 / 0 | 1783 |
| Web guard | 150 | 35 | 2 | 13/16/17 | 133/583/800 | 0 / 0 | 156 |
| Web guard | 500 | 35 | 29 | 2/17/29 | 2/832/1575 | 0 / 0 | 1575 |

With a base at input, response samples / operations and timings were Web before guard 140/140 at 14/244/353, 21 over two frames. Web guard 140/140 at 14/209/310, 15 over two frames.

### Original and final GPUI builds

| Host and build | Delay | N | Ready | Response | Focus / viewport¹ | Wrong / missing | First viewport |
| --- | --- | --- | --- | --- | --- | --- | --- |
| GPUI original | 0 | 40 | 0 | 33.1/156.7/170.3 | 433.2/733.1/766.5 | 0 / 0 | 170.1 |
| GPUI original | 50 | 40 | 0 | 33.3/159/199.9 | 533.3/866.7/900 | 0 / 0 | 824.9 |
| GPUI original | 150 | 35 | 0 | 33.3/33.3/33.4 | 233.3/366.6/366.7 | 0 / 0 | 133.3 |
| GPUI original | 500 | 35 | 20 | 33.3/33.3/33.3 | 33.3/333.3/366.7 → 33.3/333.3/366.7 | 0 / 0 | 300 |
| GPUI final | 0 | 40 | 0 | 33.1/148/175.9 | 433.2/733.1/766.5 | 0 / 0 | 146.6 |
| GPUI final | 50 | 40 | 0 | 33.3/171.8/254 | 600/883.3/929.1 → 600/883.3/929.1 | 0 / 0 | 799.9 |
| GPUI final | 150 | 35 | 0 | 33.3/33.4/33.4 | 233.3/366.7/400.1 | 0 / 0 | 133.3 |
| GPUI final | 500 | 35 | 20 | 33.3/33.3/33.3 | 33.3/350/400 | 0 / 0 | 350 |

With a base at input, response samples / operations and timings were GPUI original 140/140 at 33.2/33.3/33.4, 10 over two frames. GPUI final 140/140 at 33.2/33.3/33.4, 8 over two frames.

### Browser admission and filmstrip repeat

| Host and build | Delay | N | Ready | Response | Focus / viewport¹ | Wrong / missing | First viewport |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Web before guard | 0 | 24 | 15 | 185/328/412 | 228/511/537 | 0 / 0 | 84 |
| Web before guard | 50 | 24 | 3 | 14/231/256 | 212/3116/3266 | 0 / 0 | 505 |
| Web before guard | 150 | 21 | 3 | 14/17/18 | 67/101/102 | 0 / 0 | 18 |
| Web before guard | 500 | 21 | 18 | 2/6/14 | 2/77/84 | 0 / 0 | 77 |
| Web guard | 0 | 24 | 14 | 178/283/287 | 206/511/542 | 0 / 0 | 97 |
| Web guard | 50 | 24 | 1 | 14/242/256 | 213/3051/3083 | 0 / 0 | 690 |
| Web guard | 150 | 21 | 2 | 14/16/16 | 57/99/117 | 0 / 0 | 2 |
| Web guard | 500 | 21 | 18 | 2/11/11 | 2/61/442 | 0 / 0 | 61 |
| ARW before guard | 0 | 3 | 0 | 127, 161, 134 | 210, 246, 227 | 0 / 0 | 210 |
| ARW before guard | 50 | 3 | 0 | 17, 15, 15 | 116, 115, 99 | 0 / 0 | 116 |
| ARW before guard | 150 | 3 | 3 | 2, 2, 3 | 2, 2, 3 | 0 / 0 | 2 |
| ARW before guard | 500 | 3 | 3 | 2, 2, 5 | 2, 2, 5 | 0 / 0 | 2 |
| ARW guard | 0 | 3 | 0 | 355, 197, 162 | 465, 280, 243 | 0 / 0 | 465 |
| ARW guard | 50 | 3 | 0 | 16, 2, 17 | 148, 117, 117 | 0 / 0 | 148 |
| ARW guard | 150 | 3 | 3 | 5, 3, 2 | 5, 3, 2 | 0 / 0 | 5 |
| ARW guard | 500 | 3 | 3 | 3, 5, 5 | 3, 5, 5 | 0 / 0 | 3 |

With a base at input, response samples / operations and timings were Web before guard 84/84 at 14/280/412, 15 over two frames. Web guard 84/84 at 13/278/287, 14 over two frames.

¹ A single triplet for GPUI means that focus and viewport coincided. For WebView only viewport is available. An arrow separates focus from viewport when measured separately.
