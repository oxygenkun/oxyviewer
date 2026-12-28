# Browse work during selection and paging, 2026-12-28

Follow-up to the [browse and zoom replay](2026-12-28-browse-zoom.md).
The storage and cancellation measurements have a
[separate report](2026-12-28-imageio-cancellation.md).

## Replacing a summary during predecode

In the WebView a refreshed summary object used to change the effect
dependencies for an unchanged neighbor. A label update and the arrival
of another page together produced two submissions for the same photo.
The HEIF canvas also received new callback identities, restarting its
effect. A different file size with the same timestamp could incorrectly
hit the completed set. All three regression tests failed on the earlier
implementation.

`aeea5a2` keys the in-flight effect, completion callback and completed
set by the same source facts. Each new request sees the current summary.
A changed source or a candidate leaving the window still cancels the
old consumer. The host's key only governs speculative work in this
selection. Core continues to verify the underlying file.

The two adapters read [nine common cases](../../tests/shared/full-neighbors.json).
WebView assertions check requests through the predecoder with a mock
transport. GPUI assertions exercise the real session, offsets and
format admission up to dispatch. Neither harness simulates a cache hit.
Forward, reverse, both directory ends, a filter, a skipped video, a
closed readiness gate and reversing after a jump agreed. With one
unloaded position before a known photo the WebView can resolve the
second position. GPUI stops at the gap. The GPUI fixture places the
missing slot at the end of a storage block, leaving the next loaded
block contiguous. Placing a hole inside a block triggered its debug
assertion during fixture development.

A [tenth shared case](../../tests/shared/burst-reversal.json) collapses
the first two of three frames into one grid tile. Both hosts retain the
middle frame as the first Loupe neighbor, even after jumping from the
first frame to the last and reversing direction. The WebView test
checks that the old subscription aborts and cannot trigger another
request. GPUI rejects insertion under the old generation while allowing
the same path under the new generation. These are adapter tests with
controlled completions. They do not measure preemption of a native call.

## Work on the GPUI thread

Temporary Release timing build, M1, 60 Hz, local SSD. Three isolated
launches each of `gpui:perf jump` on the 600-path synthetic grid,
`scroll` on 100 camera JPEGs, and `zoom` on 30 different HIFs.
The timing copy buffered durations on the UI thread and printed them
after the last input. Results below sum work between successive Viewer
render calls, including the final interval. Empty intervals are omitted.
The jump and scroll trials cleared the folder after completing the hot
scroll to exercise thumbnail retirement. The production code has no
added per-frame recording.

| Scenario | Work | Calls | Nonempty intervals | Interval sum in µs, P50/P95/max |
| --- | --- | ---: | ---: | --- |
| 600 paths | Thumbnail delivery and pump | 1800 | 495 | 27/42/347 |
| 600 paths | Drop requests | 1800 | 3 | 27/31/31 |
| JPEG | Thumbnail delivery and pump | 300 | 83 | 12/295/334 |
| JPEG | Drop requests | 300 | 3 | 10/18/18 |
| HIF | Full update batches | 10220 | 283 | 14/33/50 |
| HIF | Thumbnail delivery and pump | 90 | 12 | 37/268/268 |
| HIF | Tile drop requests | 10431 | 87 | 6/20/24 |

No measured interval reached 10% for merges or 5% for drop requests
at 60 Hz (1667 and 833 µs). Even halving those cutoffs offline left no
overrun. This does not measure 120 Hz behavior. There is no evidence
here for delaying a visible update or holding a queue of retired
images. Request time can omit actual renderer work. In particular,
GPUI 0.3.0 can queue a drop until the window update returns. The
atlas can also retain painted images across frames.

A separate timing copy of the same GPUI version instrumented atlas
insertion, hits, drop handling and reaping. The first run had an
inactive window at both independent samples, with 128 thumbnails,
128 summaries, a pending page and zero frame intervals. It timed out
and the macOS lock check confirmed a locked display. This run has
no timing samples. The repository's dependency versions and lockfile
were unchanged.

## Indexing and manual tag scans

`4f61a32` extends the [isolated service replay](../PERF_E2E.md) with
optional concurrent indexing and manual tag scanning. Each fresh profile
delivered the same 12 camera JPEGs in sorted order. The background root
contained 2401 paths to a single synthetic JPEG in 24 subdirectories and
the root. This stresses directory and metadata work with warm filesystem
caches. It does not simulate 2401 independent camera reads. Each pair
ran with and without the background root, in AB, BA, AB order.
The zero dwell sequence requests the next selection as soon as the CPU
delivery checks finish. The paced sequence holds each result for an
additional 500 ms. These differ from an 80 ms rapid skip.

| Dwell | Work | CPU delivery ms, P50/P95/max, N=36 | Whole process elapsed s | CPU s | Peak RSS MiB |
| --- | --- | --- | --- | --- | --- |
| 0 | Foreground | 360/901/935 | 6.34, 5.43, 5.40 | 7.2, 7.2, 7.1 | 1599, 1599, 1598 |
| 0 | Both | 357/894/912 | 6.60, 6.58, 6.58 | 8.0, 8.0, 8.0 | 1603, 1602, 1601 |
| 500 | Foreground | 392/919/929 | 11.83, 11.83, 11.97 | 7.4, 7.5, 7.5 | 1599, 1599, 1599 |
| 500 | Both | 387/940/946 | 11.77, 11.81, 11.78 | 8.4, 8.4, 8.4 | 1602, 1602, 1602 |

CPU delivery includes preview, selected metadata, thumbnail and all Full
tiles. The figure excludes the dwell and the diagnostic sample. It cannot
measure zoom or contention on the renderer. All 144 deliveries passed.
All 12 processes reported zero reads and leases immediately after the
sequence, finished shutdown within three seconds and joined every worker.

In the continuous trials, the first fresh empty index queue occurred
at 3297, 3283 and 3303 ms. At the last selection the first tag pass
had processed 528, 441 and 514 entries respectively. Both stages of
the tag scan finished by 6549, 6531 and 6539 ms, about 1.2 s after the
last delivery. With 500 ms dwell, the first empty index samples were at
1218, 1235 and 1244 ms. The final embedded passes reached 2401 by
4418, 4441 and 4446 ms while selections continued. These are upper
bounds at the sampling instants. Queue drain alone cannot verify
database contents. Keep the existing quiet period. The paced P95
increased by 21 ms and these tests give no evidence for admitting
more work. They exclude person inference and video playback.

A first invocation selected Cargo's normal application executable
instead of its test executable. It opened the ordinary profile and
reported an unsupported image type before being terminated. It supplied
no measurements. No file action was issued. Startup writes to the ordinary
profile were not audited. The corrected launcher requires the test profile
and the test itself opens temporary storage. A separate pilot during
compilation confirmed that the tag count restarts on the embedded pass.
The recorded runs include the phase flag and ran without concurrent builds.

## Offscreen texture costs

A separate temporary build instrumented the pinned GPUI 0.3.0 source
in an isolated copy. It timed the UI-side atlas lookup and insertion
call, distinguishing a miss by execution of the pixel callback. It also
timed drop requests inside the window, end-of-frame atlas accounting and
reaping. Each of the same 30 local HIFs ran in a fresh process. The
camera probe used its scale-1 scene up to 512 × 384, with a Full crop
across interior tile boundaries. After capture, the trial replaced the
scene with one pixel, requested drops for the previous base and tiles and
drew two additional frames. No capture time enters the table. Timers
measure synchronous wall time on the thread. The Metal command queue
can still have outstanding work on return.

| Stage | Calls | Nonempty draws | Sum per draw, µs P50/P95/max | Above 1667 µs for inserts or 833 µs for drops |
| --- | ---: | ---: | --- | ---: |
| Thumbnail insert | 30 | 30 | 136/172/188 | 0 |
| Selected preview insert | 30 | 30 | 5364/5776/5849 | 29 |
| Full scene inserts | 250 | 30 | 1373/2265/2271 | 3 |
| Full scene hits | 240 | 60 | 0.2/0.5/0.5 | 0 |
| Full scene drops | 3623 | 30 | 197/301/302 | 0 |

The most expensive individual Full insertion took 640 µs. The most
expensive atlas finish after retirement took 21 µs. An individual
preview can cross the proposed ordinary-work limit by itself. A quota
on merges cannot split that insertion and the selected preview is on
the critical path. Continue to prioritize it. No new production timer
or deferred queue. These small crops omit large viewports, work on the
compositor and memory actually reclaimed by the driver.

## Sparse range selection

The GPUI quality replay now sets an anchor at index 127, dispatches
Shift with the pointer down and up on the distant visible tile and
checks file targets in display order. A name filter leaves the target
alone. Clearing it restores exactly the earlier set. The test reads
targets without invoking a filesystem action. This preserves the
[documented host difference](../architecture/02-folder-browsing.md).
GPUI acts on loaded photos. WebView waits for missing range pages.

The default fixture of 2200 PNGs reached index 1980 in 64 ms and
selected 318 photos. With `OXY_GPUI_PAGING_FIXTURE` pointing to the
generated 100,000-path PNG folder, index 90,000 took 107 ms and Shift
selected 274 photos. Both had 640 loaded entries at the jump. In the
larger case the three subsequent keyboard transitions took 67, 55 and
43 ms. The first crossed a grid page, the next crossed a filmstrip
page and the third lost its selection to a newer explicit choice.
These are individual headless checks, with a simulated frame and real
page reads. They measure neither a complete directory drain nor scanout.

## Switching directories

Three Release runs of the [GPUI quality replay](../PERF_E2E.md#gpui-跨页选择与切目录)
jumped to 90,000 in 93, 64 and 92 ms. In each case 640 entries were loaded
at the jump and 274 photos were selected. Each process then opened the
same WebView fixture root with 96 PNGs plus 20 child folders. The root
and each child encode a different red value. The check validates the
parent and the first BGRA pixel of each resident thumbnail at the
checkpoint. Each odd step left with 10–16 thumbnails available. Each
even step waited for all 96.

| From open to grid delivery | N | P50/P95/max ms |
| --- | ---: | --- |
| First thumbnail | 60 | 32.08/46.86/76.51 |
| All 96 thumbnails | 30 | 399.23/622.42/642.89 |

This excludes the initial root, which took 36, 31 and 32 ms for its first
thumbnail. No checkpoint contained an old path or a wrong sampled color.
Weak references to the previous grid's render images had zero strong
owners at every checkpoint. Final read and UI lease counts were zero.
The probe cannot detect a transient between checkpoints or tell when
the GPU releases its backing store.

An observer ran the same sequence three more times, reading macOS
`ps -o rss=` for the quality process when it received each log line.
All measurements are MiB. These are samples of the entire test process,
including earlier workspace scenarios. A line may reach the observer
after the next operation has started.

| Run | After Shift | Root | Switch 4 | Switch 10 | Switch 20 | Next HIF test |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 1717 | 1682 | 1728 | 1728 | 1729 | 1433 |
| 2 | 1719 | 1682 | 1685 | 1698 | 1731 | 1436 |
| 3 | 1718 | 1696 | 1730 | 1730 | 1730 | 1438 |

The last switch retained the current 96 thumbnails. At this point RSS
was 34–49 MiB above the root sample. It fell after the workspace
scenario ended. This cannot establish an in-place plateau or attribute
the entire decrease to retirement of a grid.

## Producer and consumer counts

The [offline reader](../PERF_E2E.md) in `f1e1a50` summarizes each
process independently. In one WebView RAW trace it found five
selected requests including three hits, three visible requests and
three neighbors. There were eight actual starts and at most four
active jobs in the event stream. All eight ended. No read-byte samples
were available.

In the [rapid HIF replay](2026-12-28-imageio-cancellation.md#rapid-selection),
the unburdened six launches per version had 186 selected, 36 visible,
12 nearby and 132 folder requests each. Their counts of actual starts
were 50, 34, 12 and 132 before the checks, then 166, 31, 12 and 132
with the checks. The difference in selected work includes native
sessions and races to start the same thumbnail. All 24 traces including
the loaded series had zero dropped rows, no unmatched ends and no open
producer at the snapshot. At most six jobs overlapped in each series.
These counts exclude user analysis and work outside the preview queue.

One loaded run reused a redacted ID for three selected HEIF base
thumbnails. One start, one join and one hit have unknown attribution
in that report. Subsequent traces preserve the `base-` prefix only for
recognized Full IDs. The cancellation timing analysis excludes the last Full
session. The offline reader includes cancellation at teardown.

## Verification scope

The final matrix passed `pnpm deps:check`, `pnpm check`, `pnpm test`
(626 tests), the three Node trace tests, workspace formatting, Clippy
with warnings denied and workspace tests. Both Rust configurations,
with and without `oxy-core/contracts`, passed 1244 tests and ignored 72
each. The quality feature also passed its own GPUI Clippy run. Existing
ts-rs attribute and Vite chunk size warnings remain. The frontend
production build and both Release hosts built successfully. No IPC
contract changed in this follow-up.

On macOS all seven native ImageIO tests including the HDR controls
passed in Release, as did the real HEIF cache reuse test. The
[full manifest](2026-12-28-imageio-cancellation.md#complete-camera-manifest)
uses the retained pixel implementation. The later change in
`8e0ce73` only affects identifier filtering when tracing. The final
tests include that change.

The screen locked after the initial window measurements. The
[follow-up window runs](#window-replay-after-unlock) exercised the WebView
summary change and GPUI HIF zoom on both volumes. They cover one 60 Hz
display on macOS. Refresh behavior at 120 Hz, other operating systems
and removable storage remain unverified.

## Offscreen loupe memory

After `25bf7cb` we used the [offscreen replay](../PERF_E2E.md#选择后立即放大)
in a Release quality build. This series also included the local desktop
layout changes. Three isolated launches per row on the M1 used the SSD
camera sets from the first report. The synthetic window was 1040 × 640 at
2×. Actual ran on the last selection of each rapid sequence. The other
sequences cycled through 0, 50, 150 and 500 ms delays, moved to the top
left, returned to center and fit each image. Each comparison used the
first N JPEGs of the same 100 files, repeated to 36 selections per run.
The 2 and 8 photo cases have a different mix of file sizes, so the table
cannot isolate the effect of cache size.

All 27 runs completed 1,302 selections, 621 zooms and 1,224 pans in total.
Each zoom reported a response, focus and viewport. All 27 shutdowns
completed within the three-second limit with no read or UI leases.
The [trace reader](../../tests/perf/preview-work.mjs) found zero dropped
rows, ambiguous events, unmatched ends or open producers. For the three
HIF rapid runs the selected cancellation tail P95, including teardown,
was 289, 195 and 132 ms. These are worker measurements. The headless
clock does not establish a visible response or a display refresh rate.

Peaks in MiB across 23,194 samples taken on the replay thread. The
warm column is the largest simultaneous sum of recent and neighboring
CPU pixel buffers. The last column includes warm and the three drawable
owners at the same sample. Drawable IDs count once in photo, tile, grid
order. Separate column peaks can occur on different frames.

| Case | Recent | Neighbor | Warm | Grid | Photo | Tiles | Combined |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| JPEG 100, 80 ms | 143.7 | 0 | 143.7 | 69.5 | 45.8 | 99.0 | 354.9 |
| JPEG 100, 500 ms | 255.0 | 212.6 | 255.2 | 69.5 | 48.0 | 151.9 | 474.0 |
| JPEG 2 | 42.6 | 0 | 42.6 | 1.7 | 42.7 | 151.9 | 238.8 |
| JPEG 4 | 110.6 | 0 | 110.6 | 3.1 | 48.0 | 155.7 | 312.0 |
| JPEG 8 | 242.6 | 0 | 242.6 | 5.8 | 48.0 | 229.7 | 520.8 |
| JPEG 12 | 242.6 | 0 | 242.6 | 8.5 | 48.0 | 229.7 | 523.5 |
| HIF 30, 80 ms | 0 | 0 | 0 | 14.2 | 9.4 | 189.8 | 210.7 |
| HIF 30, pan | 0 | 0 | 0 | 14.2 | 9.4 | 229.7 | 250.5 |
| RAW 30, pan | 237.8 | 78.8 | 238.9 | 19.7 | 61.0 | 173.3 | 473.5 |

A separate process polled macOS `proc_pid_rusage` v2 with a 50 ms sleep.
RSS and physical footprint are independent sampled maxima, both in MiB.
Read and write are the largest per-run disk byte counters in MiB. These
include other work in the app and depend on OS cache state. CPU is
median user plus system seconds per launch from child resource usage.

| Case | RSS | Footprint | Read | Write | CPU s |
| --- | ---: | ---: | ---: | ---: | ---: |
| JPEG 100, 80 ms | 1632.7 | 1581.8 | 1195.6 | 43.0 | 25.7 |
| JPEG 100, 500 ms | 2210.3 | 2141.4 | 1703.3 | 43.9 | 69.5 |
| JPEG 2 | 1108.0 | 1033.0 | 20.8 | 2.5 | 10.2 |
| JPEG 4 | 1593.0 | 1511.3 | 29.8 | 3.1 | 13.4 |
| JPEG 8 | 2028.6 | 1965.8 | 50.2 | 4.6 | 17.4 |
| JPEG 12 | 2053.2 | 1990.4 | 29.3 | 6.1 | 21.1 |
| HIF 30, 80 ms | 1976.3 | 1666.8 | 208.5 | 9.5 | 7.6 |
| HIF 30, pan | 3351.8 | 3917.4 | 108.1 | 9.6 | 41.0 |
| RAW 30, pan | 1685.1 | 1624.1 | 140.3 | 145.6 | 15.4 |

Warm stayed within 256 MiB. No neighbor pixels were resident at the
HIF samples even though HIF panning had the highest footprint. Reducing
this cache alone cannot account for that peak. Decoder temporaries,
queued buffers, graphics allocations and allocator retention remain
unattributed. Some allocations can be shared. Keep the current limits
and avoid inferring a global pressure threshold from these runs.

## Window replay after unlock

On the same 60 Hz display we ran the normal GPUI Release build from
`31f02ba` with preview tracing. Each of three rounds used 30 different
HIFs on each volume, the same sets as the
[paired service checks](2026-12-28-imageio-cancellation.md).
The files differ between volumes. Storage order was SSD first, SMB first,
SSD first. System caches stayed intact. Each fresh rapid session used
the fixed filename order. Each separate zoom session rotated the order by
0, 1 or 2 positions. This changes the delay assigned to each photo.
All 12 processes completed with no leases or reads left, trace drops,
ambiguous events, unmatched ends or open jobs. The earlier shutdown
timeout did not recur here. These launches do not prove a shutdown bound.

Application frame callbacks after Actual in ms, nearest-rank P50/P95/max.
The last two columns distinguish the center 256 × 256 from the entire
visible region. The identical percentiles do not imply atomic delivery.
Ready is Full at input. Base is a subset across delays with a drawable
available when Actual was requested.

| Volume | Delay | N | Ready | Response | Focus | Viewport |
| --- | --- | ---: | ---: | --- | --- | --- |
| SSD | 0 | 24 | 0 | 16.5/134.5/169.6 | 317/1083/1133 | 317/1083/1133 |
| SSD | 50 | 24 | 0 | 16.6/16.7/16.7 | 300/817/1100 | 300/817/1100 |
| SSD | 150 | 21 | 4 | 16.6/16.7/16.7 | 217/750/933 | 217/750/933 |
| SSD | 500 | 21 | 15 | 16.6/16.7/16.7 | 17/667/733 | 17/667/733 |
| SSD | Base | 87 | 19 | 16.6/16.7/16.7 | 200/817/1133 | 200/817/1133 |
| SMB | 0 | 24 | 0 | 15.6/196.4/197.4 | 299/621/680 | 299/621/680 |
| SMB | 50 | 24 | 0 | 16.7/16.7/16.7 | 233/350/417 | 233/350/417 |
| SMB | 150 | 21 | 0 | 16.6/16.7/16.7 | 133/183/183 | 133/183/183 |
| SMB | 500 | 21 | 21 | 16.6/16.7/16.7 | 17/17/17 | 17/17/17 |
| SMB | Base | 87 | 21 | 16.6/16.7/16.7 | 200/316/417 | 200/316/417 |

The six starts without a base were the first photos. SSD response took
170, 134 and 135 ms with viewport at 969, 584 and 417 ms. SMB response
took 196, 138 and 197 ms with viewport at 680, 621 and 597 ms. With a
base the two-frame response target passed for both sets. Original detail
can still take over a second on the local set. There is no paired earlier
build in this series, so the difference between the sets cannot establish
a storage advantage or a change in native service cost.

Rapid switch intervals measured 83/93/128 ms on SSD and 83/95/120 ms
on SMB. The six final zooms had a base and none had completed Full.
SSD response was 16.6, 16.6 and 16.6 ms with viewport at 383, 267 and
250 ms. SMB response was 16.6, 16.6 and 16.0 ms with viewport at 333,
350 and 366 ms. Focus matched viewport on those six zooms.

## WebView retention and zoom

The Release host with `8881a13` passed three runs each of
`loupe-rapid-hif`, `warm-loupe-hif-artifact`, `cold-preview-hif`,
`navigation-cache-hif` and `loupe-early-raw`. Warm HIF first preview
median/P95 was 49/50 ms against 150 ms, cold 47/49 against 800 ms.
The 100-selection HIF cases used repeated copies of one fixture.
After the final zoom, full viewport took 447, 418 and 493 ms.
A single tour through 100 different camera JPEGs at the 500 ms setting
ended with Full ready at input and a viewport callback after 10 ms.

With 30 different photos per set, one launch each, all 60 Actual
requests reported correct geometry and complete delivery. HIF uses the
presentation state and cannot verify individual focus pixels. Timing
triplets are P50/P95/max in ms. Image bytes are the highest logical RGBA
charge to the general cache sampled at zoom input and viewport, in MiB.

| Format | Base at input | Full at input | Response | Viewport | First viewport | Image MiB |
| --- | ---: | ---: | --- | --- | ---: | ---: |
| HIF | 28 | 5 | 15/26/272 | 409/1288/1349 | 1288 | 510.3 |
| RAW | 29 | 16 | 7/159/159 | 15/242/249 | 242 | 498.5 |

One additional launch per directory fixture exercised the new Blob
and drawable checks. Both 1,100-entry folders retained 84,480,000
logical decoded bytes outside the general cache. HIF retained 9,163,000
Blob bytes, PNG 44,775,500. All four warm stops per folder were drawable
with zero new native requests. Waits including a 40 ms settling interval
were 50, 48, 51, 48 ms and 59, 52, 53, 48 ms respectively. After 20
directory switches the final 96 images held 3,924,576 Blob bytes and
7,372,800 logical decoded bytes. Excluding the initial directory, first
drawable P50/P95/max was 100/127/503 ms. The last step also required
all 96 thumbnails. All three final snapshots had zero invalid references,
UI leases and reads.

In separate diagnostic launches, we polled the host and newly appearing WebKit
processes every 100 ms with the same macOS counters as above. Exactly
one new WebContent, GPU and Networking process per run shared the host's
responsible process. The host itself belonged to its launcher. This
associates processes by launch interval and common responsibility without
proving exclusive ownership. The first small pilot required the host to
be the direct responsible PID and yielded no browser attribution.
Each pair shows sampled peak RSS / physical footprint in MiB. Keep these
figures separate because shared pages and accounting can overlap.

| Scenario | Host | WebContent | GPU process | Networking |
| --- | --- | --- | --- | --- |
| PNG 1100 | 123/46 | 349/262 | 64/59 | 58/51 |
| HIF 1100 | 116/40 | 379/244 | 67/58 | 23/18 |
| Switch 20 | 118/41 | 410/318 | 97/61 | 17/10 |
| Rapid HIF 100 | 1756/1938 | 287/387 | 212/63 | 13/9 |

A separate isolated headless Chrome check bundled the production cache
modules. It preloaded 1,100 different canvas JPEGs at 512 × 384, then
36 JPEGs at 4096 × 1024. The general cache held 32 entries at 512 MiB,
kept the protected first entry and evicted entries 2–5. All 1,100
folder drawables decoded again in reverse order, with 3,103,744 Blob
bytes and 865,075,200 logical decoded bytes. Clearing during another
load aborted it, detached the old image, revoked its Blob URL and zeroed
both counters. This checks browser behavior independently of the native
lease implementation and WebKit's physical memory policy.

## Mixed playback and scans

The [mixed WebView replay](../PERF_E2E.md#放大期间插入视频和后台扫描)
in `b469129` used 30 different camera JPEGs, playback.y4m and 2,400 paths
to one synthetic JPEG in subdirectories. Independent profiles ran control,
loaded, loaded, control. Both loaded passes added the test root and started
a manual tag scan. All four completed 30 zooms and the muted playback,
pause, seek to 3000 ms, resume and release sequence. There were no wrong
viewport results. The standalone video scenario also passed. During the
third control launch the screen locked. It reached 12 viewport results
and timed out at 96 s. The final loaded launch was skipped. The figures
below are for the two complete pairs only. This falls short of three pairs.

| Work | Ready at input | Response, N=60 | Response with base, N=56 | Viewport, N=60 | First status polls | Video until release |
| --- | ---: | --- | --- | --- | --- | --- |
| Control | 26 | 14/261/328 | 12/261/328 | 83/470/3035 | 31, 32 | 971, 981 |
| Index and scan | 25 | 14/258/397 | 14/258/280 | 96/525/2935 | 40, 31 | 970, 975 |

Triplets are P50/P95/max in ms. The first poll is a status sample and
does not measure first display. At video start both tag scans were
running. Index work remained in the first launch. After release both
index queues had drained and the embedded passes had processed 605 and
2,430 entries. By the last zoom both scans had processed 2,430 entries
without failures and both index samples were fresh and empty. The
background work made progress. The timings give no reason to raise its
priority. Person inference was absent. The required SCRFD and AdaFace
weights were absent from the local application model directories. No
download, substitution or use of the ordinary profile was made for this
experiment.

With the same sampling method as the retention tests, peak host RSS was
399 and 446 MiB vs 429 and 461 MiB. Associated WebContent peaked at
2,674 and 2,286 MiB vs 2,516 and 2,187 MiB. Host disk counters at the
last samples were 352/14 and 100/14 MiB read/written in the control,
95/181 and 103/182 MiB loaded. OS caches stayed intact. General image
charges peaked at 510.4 MiB at the zoom checkpoints in all four cases.

**The two-frame response target failed even with a base.** In the first
control, selection 13 already had Full at input yet required 233 ms
for the next measured Actual callback. The 0 ms delay cases accounted
for every above-budget response with a base. The coincident wait for
metadata and Full projection results does not establish the cause.

The slowest original detail in every complete run was the sixth photo,
a progressive 9504 × 6336 JPEG. The viewport took 3035 and 2917 ms in
the controls, 2917 and 2935 ms under load. Main and navigator image nodes
each reported a decode completion. To check whether the second node
explained the delay, six alternating pairs loaded this file in a fresh
nonpersistent WKWebView with no window. A single image used
`decoding="async"` and awaited `decode()` after load. In the paired
case a second element with the same URL and 180 px CSS width started
50 ms after the first. The first element's load-to-decode waits were
2928, 2892, 2961, 3085, 2929, 2911 ms alone and 2887, 2913, 2885,
2891, 2890, 2892 ms with the second element. Both promises finished
within the same millisecond in each paired run. This reproduces the
delay outside the viewer without evidence of additional latency from
the navigator. It does not measure the number of internal decodes.
Keep the navigator and original-file path. Any regional alternative
needs the same-file crop, color, geometry and panning checks.

### Verification after replay changes

The new focused cache and mixed tests passed. All 630 frontend tests,
type checks, production build, dependency checks, workspace formatting,
Clippy with warnings denied and workspace tests passed. The two Rust
configurations passed 1,244 tests with 72 ignored each. GPUI with
`quality-check` passed Clippy and 127 tests with six ignored. The
Release quality suite completed with 136 snapshots, the 100k paging
fixture and 20 directory switches. Both normal Release hosts built.
The new probes use existing performance events and commands.
