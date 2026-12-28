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

## WebView source changes and incremental updates

All three steps used the same M1. Each step retained the current Full
start policy, neighbor count, directory retention and hard cache limits.
The isolated measurements used production Vite bundles in a nonpersistent
WKWebView without a window. Each comparison ran six pairs in alternating
order with a new process per measurement. Times below are milliseconds.
The timer ticks in whole milliseconds, so a zero can include work within
the same tick. The tests for the projection mirror and cache accounting
exclude file access, IPC, pixel decoding and presentation.

### Replacing a source during decode

Eight targeted checks failed against `a94db8e` in two runs of four failures
each. In `4f41383` the pending folder load belongs to a specific attempt
for a path, timestamp and byte size. A late response cannot reclaim the
path after removal and undo. A changed source can abort an obsolete
fetch. Native renewal is followed by another URL check. A failed
browser decode no longer makes the resource ready. The checks cover
both the folder store and speculative Full, including a size-only change
in the filmstrip. The 74 focused tests and 638 frontend tests passed.

In WebKit, hold the first fetch until a replacement is ready. The old
load returned AbortError. The retained replacement decoded at 160 px
wide and its Blob URL became unreadable after discard. For Full, delay
the JavaScript completion after a 4096 × 2048 decode, invalidate, then
load the same URL again. Releasing the old completion preserved the new
drawable. An invalid JPEG failed. All 1,100 generated 160 × 120 JPEGs
decoded again in reverse order, with 2,028,819 encoded and 84,480,000
logical decoded bytes before clear and zero entries in both caches
afterward. The same checks passed on `4ab3573` with the original script
entry point. An intermediate module harness failed to install its entry
point and produced no samples.

### Path subscriptions

Compare `4f41383` with `09b69b1`. Generate one native resource descriptor
per synthetic path. Insert all records, publish 100 newer revisions, then
invalidate those 100 paths one at a time. The first 100 inserts in each
process serve as warmup. Ranges below cover all six launches per build.

| Paths | Operation | Whole directory copy | Path index |
| ---: | --- | ---: | ---: |
| 1,100 | Insert | 16–17 | 0–1 |
| 1,100 | Update 100 | 3–4 | 0 |
| 1,100 | Remove 100 | 9–10 | 0 |
| 5,000 | Insert | 317–336 | 0–1 |
| 5,000 | Update 100 | 13–15 | 0–1 |
| 5,000 | Remove 100 | 40–47 | 0 |

A second replay used the sequence of 1,101 thumbnail results from the
first recorded 1,100 PNG window run. Group equal timestamps into 1,085
synchronous React updates, omit idle time and subscribe 100 mounted text
nodes through the old or new thumbnail selector. Mount the filmstrip
preloader with ten paths and stub out its actual fetching and direct
URL lookup. Check each node's final revision. Every run passed with
201 text-node renders including initial mount. Cumulative update times
were 50, 47, 46, 47, 46, 52 vs 6, 6, 5, 5, 6, 5. Longest group times
were 1–2 vs 1. The preloader now updates URL protection only for changes
to its first five paths. Separate tests cover detachment, invalidation,
retained snapshot identity, revision ordering and RAW interim waiters.

### Native pins and drawable lifetime

Compare `09b69b1` with `4ab3573`. The size object copied into React state
contained the drawable, release callback, resource ID and byte count.
A test reproduced these references after eviction. The replacement
exposes a stable width and height object. Native lease callbacks now
follow drawable recency in a separate ordered map capped at 256. Each
insertion used to enumerate all retained entries to find leases.

Each run protected the first five URLs, touched a prior entry every
seventh insertion and discarded an earlier entry every third insertion.
One GPUI endurance replay ran concurrently throughout this comparison.
The table shows the total loop times, including these operations.
Native IDs exercise local lease ownership with the Tauri bridge absent.

| Ordered inserts | Old | New | Final entries |
| --- | ---: | ---: | ---: |
| 1,100 at 160 × 120 with IDs | 18–21 | 1–2 | 735 |
| 5,000 at 160 × 120 with IDs | 128–135 | 2–3 | 1,024 |
| 5,000 at 160 × 120 without IDs | 78–85 | 1–2 | 1,024 |
| 5,000 at 3840 × 2160 with IDs | 4–6 | 2 | 16 |

An additional seeded differential replay applied 20,000 operations
across 1,700 URLs. Both versions agreed after each operation on counts,
bytes and the sequence of lease callbacks. All 647 full snapshots of
URLs, dimensions and resource IDs matched. Recorded calls comprised
10,155 acquisitions and 10,155 releases per implementation. Focused
tests cover replacement, repinning, touches, removal and an entirely
protected cache. Frontend totals reached 640 tests after the path
change and 643 after the lease change. Type checks, production builds,
pinned dependency checks and Tauri Release builds passed.

## Window replay with concurrent browsing

After the display became available again, the normal Tauri Release
build from `4ab3573` ran with an independent GPUI process continuously
zooming and panning JPEGs. The workspace verification and Release
builds also overlapped the initial smoke tests, mixed runs and start of
the directory series. Each window used isolated state. OS caches
remained intact. Keep these measurements separate from the earlier
runs without that load.

### Directory and navigation

The 1,100 generated PNGs warmed in 7,304 ms. The 1,100 files derived
from one HIF took 18,489 ms. All entries remained available, with zero
warm native requests in both cases. The four viewport waits were
54, 49, 52, 59 ms and 67, 55, 54, 51 ms respectively. After 20 folder
changes the last folder held all 96 thumbnails, zero unavailable, zero
general-cache entries and zero native read or UI leases. Navigation
cache and video playback checks passed. In the repeated-file probes,
all four early RAW viewports and the rapid HIF final viewport matched.
The HIF response took 7 ms with a base and the viewport took 1,048 ms.

For 100 different SSD camera JPEGs run the four versions in table order,
then reverse and repeat the original order. Each version completed 300
retentions and 12 warm viewport checks with zero unavailable images
and zero new native requests during warm scrolling.

| Step | Folder warm times in order, ms | Warm viewport P50 / max, ms |
| --- | --- | --- |
| Before source fixes | 21480, 10321, 10091 | 47 / 55 |
| Source fixes | 15461, 10323, 10328 | 48 / 51 |
| Path subscriptions | 10319, 11346, 9818 | 48 / 54 |
| Native pin recency | 10066, 9813, 10092 | 46 / 50 |

The first two launches overlapped a Rust build. The last two rounds
are close and give little evidence for an overall warmup speedup.
Keep the lower measured per-update work and the stale-result guards.
Do not extrapolate 5,000 synchronous updates to folder-open time.

### Three complete mixed pairs

Replay the earlier JPEG, video and scan fixture in alternating order.
All six launches completed the video sequence and all 180 final
viewport checks passed. Each background run finished 2,430 entries
with zero failures, a fresh index sample and no active indexing by
the last zoom. Person inference was absent.

| Work | Ready at input | Response with base, N | P50/P95/max, ms | Over two frames | Viewport P50/P95/max, ms |
| --- | ---: | ---: | --- | ---: | --- |
| Control | 21/90 | 84 | 14/49/260 | 13 | 186/1008/7032 |
| Index and scan | 19/90 | 85 | 15/41/92 | 9 | 186/1151/6033 |

All 22 above-budget response samples with a base occurred on immediate
zoom. That group had response P95 of 220 ms in the control and 43 ms
with the scan. At 50, 150 and 500 ms, the maximum with a base was
33 ms. Every slowest viewport was again the sixth progressive JPEG.
Other concurrent work varied across the runs. The pair does not
establish a benefit from adding scans.

## Full worker occupancy

`d6fb6e3` records admission under the queue lock and formats events
after unlocking. `edec6cd` handles partial WebView snapshots in the
[offline reader](../PERF_E2E.md#选择后立即放大). Use the same Core clock
for admission, worker start, first cancellation and worker end. Sweep
the time intervals from the later of cancellation or start to end.
Count only time when **all** Full slots are in those intervals and
a selected producer is waiting. Include zeros in the distribution.
The trace records the actual lane capacity, two in these runs. The
reported times are proxies at the worker boundaries. They omit file
observation before admission and cannot predict the effect of a
different policy.

The sample requires a producer that starts while still wanted. Hits,
joins, requests removed before dispatch and speculative producers
do not qualify. At a partial snapshot, exclude selected starts at and
after the earliest still-open Full. An unfinished thumbnail uses a
different lane. Counts below have no dropped, ambiguous or unmatched
events. No change to queue capacity or thread count.

Three GPUI Release offscreen profiles per row ran in parallel with the
long JPEG replay. Some overlapped builds. The order was HIF, JPEG,
RAW and then reverse, then original. The rapid groups selected at
80 ms targets. RAW used the four zoom delays and panning. All nine
runs reached the expected last selection and closed with zero leases
or reads. Times in the last two columns are P95 in ms per process.

| Case | Eligible starts | Affected | Admission to start | Both slots unwinding |
| --- | --- | --- | --- | --- |
| Rapid HIF 30 | 26, 20, 24 | 12, 11, 17 | 68.93, 93.79, 82.60 | 68.93, 93.79, 82.60 |
| Rapid JPEG 100 | 98, 94, 99 | 0, 0, 0 | 0.43, 1.96, 3.07 | 0, 0, 0 |
| RAW 30 | 25, 25, 25 | 0, 0, 0 | 0.70, 0.06, 0.06 | 0, 0, 0 |

Even after the ImageIO checks the two cancelled native sessions
occupied both slots during 40 of 70 eligible HIF waits. The final
HIF sessions spent 13.27, 93.79 and 3.42 ms in the queue. The last
zoom viewport callbacks arrived after 558, 1302 and 620 ms on the
separate offscreen clock. Reducing stale work alone cannot deliver
an immediate full viewport. Keep the existing worker count and
immediate selection policy.

The corresponding Tauri Release rapid checks used the same 30 HIFs.
The runner captured its report before the last session ended in each
launch. This excluded the last start from each queue sample. In run
order, 8/17, 9/23 and 8/19 selected starts encountered both workers
unwinding. Their largest overlaps were 80.63, 61.08 and 49.91 ms.
The last zoom had a base and responded at 7, 12 and 10 ms. Complete
viewport checks passed at 1049, 891 and 826 ms. One additional 100
JPEG rapid launch had eight open thumbnail producers at capture.
Three of 97 eligible Full starts overlapped saturated cancelled work
for up to 13.23 ms. No base was ready at the last input, with response
at 1071 ms and viewport at 1121 ms. This launch and individual HIF
and RAW early-zoom traces overlapped a frontend rebuild. The latter
two runs passed all 60 viewport checks. HIF had 13/29 affected starts
with one excluded. RAW had 0/8 affected starts.

## GPUI window comparison loops

The normal Release host with the new tracing ran one additional
isolated launch per row on the same 60 Hz display during the endurance
run. RAW and large JPEG checks overlapped build work. The JPEG loops
used the first N of the 100 files, 36 selections, Actual at the four
delays and two pans per selection. No trace lost rows or ended with
open producers. All processes released their UI and read leases.
These are app frame callbacks. The different source mixes and single
launches limit inference. The second column is Full-ready at input.
Time columns are P50/P95/max in ms.

| Files | Ready | Response with base | Focus and viewport | Pan | Peak RSS, MiB |
| --- | ---: | --- | --- | --- | ---: |
| RAW 30 | 5 | 16.6/16.7/16.7 | 266.6/749.7/968.1 | 16.6/16.7/16.7 | 1665 |
| JPEG 2 | 18 | 16.6/16.7/16.7 | 16.7/316.6/766.6 | 16.6/16.7/16.7 | 1129 |
| JPEG 4 | 16 | 16.6/16.7/16.7 | 33.0/300.1/794.8 | 16.6/16.7/16.8 | 1644 |
| JPEG 8 | 13 | 16.6/16.7/16.7 | 33.2/900.0/900.0 | 16.6/16.7/21.9 | 1975 |
| JPEG 12 | 8 | 16.6/16.7/16.7 | 200.0/866.6/883.4 | 16.6/16.7/16.8 | 1902 |

The base subset includes 29 RAWs and 34 selections per loop. First
viewport times were 968, 160, 135, 171 and 128 ms in table order.
Across five large GFX JPEGs no Full was ready at input. Response
times were 894, 17, 17, 17 and 16 ms. Only the first lacked a base.
Focus and viewport times were 1377, 1083, 1617, 833 and 1250 ms.
The ten pans took 83, 167, 117, 267, 217, 383, 50, 317, 100 and 183 ms.
The process peaked at 669 MiB RSS.

With 100 different JPEGs at 80 ms target intervals the last photo
had no base and took 667 ms to respond and 1100 ms to fill the
viewport. At 500 ms intervals it had a base and took 17 and 500 ms
respectively. No selected Full wait overlapped two cancelled producers
in the eight window launches.

## Zoom before the first WebView callback

Use the first 30 different camera JPEGs from the same local set,
new profile per launch, 0/50/150/500 ms Actual in turn. The GPUI
endurance process continued in the background. Each arm completed
90 correct viewport checks in three launches and had a base at 84
inputs, including 21 with zero delay. Each pair alternated order
AB, BA, AB. Triplets are nearest-rank P50/P95/max in ms.

| Version | Full at input | Response with base | Immediate with base | Viewport, all |
| --- | ---: | --- | --- | --- |
| Before cache fixes | 31 | 14/217/297 | 27/262/297 | 133/575/3583 |
| Through `4ab3573` | 28 | 14/193/258 | 30/229/258 | 124/609/3334 |

First-image waits were 82, 72, 93 vs 100, 71, 67 ms. Both arms
had eight above-budget responses with a base. Per-launch viewport
P95 was 627, 575, 543 vs 630, 592, 609 ms. The second arm had three
fewer ready at input and a higher viewport P95 in all three pairs.
This warrants further checking. The component benchmarks support
lower frontend work. The window comparison does not establish faster
zoom or equivalence.

Reverse the order for three more pairs, BA, AB, BA, without a build
running. Per-launch viewport P95 was 596, 626, 540 vs 680, 545, 543 ms.
The median within-photo changes in the six pairs were −14, +0.5, 0,
+0.5, −1 and 0 ms. The fifth photo set the per-launch P95 in 11 of
12 launches. Across all six pairs both builds had 58 of 180 ready.
Response with a base was 13/224/326 vs 13/210/345 for 168 inputs each.
Viewport was 121/575/3583 vs 117/602/3334 across all inputs. The
27 ms P95 difference is within the launch-to-launch variation. The
repeated series reversed the readiness difference. Keep the window
latency gate open.

`85cccf8` adds dispatch, first callback and callback count to the
existing response observation. In three further launches with these
fields, dispatch took at most 1 ms for all 84 inputs with a base.
83 met the response check on the first callback. Nine exceeded two
refresh periods. Eight of the nine responded on callback one. The
remaining case had a callback at 14 ms and responded at 86 ms.
Selection 13 had Full ready at input in every launch and waited
209, 210 and 364 ms for the first callback. This locates the wait
outside synchronous shortcut dispatch. The callback cannot identify
how much of the delay went to painting, decoding or other work in
the WebView.

### Same timestamp and different file size

Two additional regressions failed against `85cccf8`. A retained HEIF
image node was attached after a same-path and same-timestamp replacement
with a different size. The render query key also stayed equal. In
`185ca02` render queries, shared thumbnail requests, speculative
candidates, HEIF presentations and the Loupe readiness gate use the
same source fields. The active Loupe resets completed dimensions on
replacement and retains the current zoom intent when the ID is unchanged.
Sidecar-only changes keep the query. The host fields cannot detect a
same-length rewrite with the same timestamp. Core validation remains
necessary.

The focused run passed 52 tests. The full suite passed 647. In the
normal Release app the RAW geometry probe reported a 6000 px source
and widths 3000, 4380, 5460, 6000, 9000, 12000 and 24000 CSS px at
50%, 73%, 91%, 100%, 150%, 200% and 400%. Early RAW, rapid HIF,
warm HIF artifact, HIF navigation and filmstrip checks passed. Both
1,100-entry retention cases passed with zero warm requests. The
20-switch check also passed. All three ended with zero native UI
and read leases.

### Compositing trials

Two scratch Release builds used the same source as `185ca02` and
different Vite inputs. Verify bundled CSS and JS names in the binaries.
In the first pair only the Loupe translation changed from 3D to 2D.
The stylesheet still requested a transform layer. The second comparison
also set will-change to auto for the image container. Its launches
ran after compilation. The first comparison overlapped builds, so
compare only within rows for each experiment.

| Arm | Full at input | Over two frames with base | Response with base | Immediate with base | Viewport, all |
| --- | ---: | ---: | --- | --- | --- |
| First control | 23 | 6 | 7/43/346 | 26/247/346 | 167/1077/5833 |
| 2D translation | 24 | 6 | 14/44/226 | 28/210/226 | 177/712/7134 |
| Second control | 33 | 11 | 15/210/250 | 38/230/250 | 124/591/3267 |
| 2D and auto | 27 | 10 | 14/176/266 | 29/245/266 | 127/561/3332 |

The first pair had no change in above-budget responses. The second
lost six Full-ready inputs and immediate P95 increased. Neither met
the two-frame budget. Keep the original transform and stylesheet.

### Speculative Full and the first callback

The next pair compared the same Release default with a scratch
build that passed zero to the Loupe neighbor predecoder. The
filmstrip still requested base images. Both arms passed 90 viewport
checks, including 24 immediate zooms, 21 of them with a base.

| Measure | Default | No speculative Full |
| --- | ---: | ---: |
| Full at input | 29/90 | 21/90 |
| Full at immediate input | 7/24 | 0/24 |
| Immediate response with base, ms | 29/243/344 | 27/29/29 |
| Immediate viewport, ms | 99/742/788 | 224/559/611 |
| All viewports, ms | 128/742/3469 | 151/559/3450 |

All seven immediate inputs with Full ready in the control exceeded
two refresh intervals. Removing predecode reduced this response tail
while increasing median time to original detail. Keep the default
of two. A second scratch trial submitted new non-HEIF speculative
work on the next frame callback with a 50 ms fallback. Three control
and two trial launches finished. The third trial was interrupted when
the test batch was shortened. Of the 56 trial responses with a base,
three exceeded two frames and the maximum was 162 ms. No scheduling
change was retained. The detached-node experiment was deferred to the short check below.
Another round of general budget tests was skipped. The normal binary was rebuilt
and its embedded bundle matched the normal Vite output.

## Continuous offscreen browsing

One Release quality process on the M1 used the same 12 local camera
JPEGs, alternating 60 selections across the 12 files with 60 across
the first two. It zoomed to Actual, panned to a corner and back, and
returned to Fit. The first sandboxed launch could not open Metal and
produced no data. The isolated replay then ran for 1,965 seconds,
including the concurrent builds and window checks described above.
It completed 3,831 selections and 7,662 pans. The batch was stopped
during selection 3,832 to shorten testing. The wrapper failed its
normal completion assertion. This run has no final shutdown or lease
sample. The separate nine shorter occupancy replays all closed cleanly.

At 18,507 external samples, RSS was 1190/1607/2084 MiB and physical
footprint 1346/1727/2136 MiB, P50/P95/max. Median RSS in consecutive
five-minute windows was 1296, 966, 1235, 1096, 1111 and 1255 MiB.
Median footprint was 1267, 1218, 1365, 1332, 1362 and 1419 MiB.
The last sample showed 2,581 MiB read and 111 MiB written at the
process level. Physical footprint varied with concurrent work and
requires further attribution.

The 91,766 application samples showed peaks of 242.6 MiB of recent
pixels, 8.5 MiB of grid drawables, 48.0 MiB for the displayed photo
and 229.7 MiB for tiles. No sample held neighbor pixels. In the
two-photo phases the combined maximum was 441.7 MiB, including
previously viewed photos from the 12-photo phases. The first and
last four complete cycles each peaked at 523.5 MiB. This is evidence
of bounded retention in the measured CPU owners. The test cannot
establish GPU memory stability.

### Verification and next checks

Frontend checks reached 647 passing tests, plus six offline trace
tests. Both workspace configurations passed formatting, Clippy with
warnings denied and 1,244 Rust tests with 72 ignored. Both Release
hosts built. No changes to IPC, native dependencies or user defaults.
For the next iteration, run focused regressions and one affected
Release smoke case first. Expand to matched pairs for a measurable
candidate or reproducible regression. Reserve prolonged endurance,
the full camera manifest and broad host comparisons for relevant
milestones. The immediate WebView response gate remains open.

## Short WebView zoom checks

One isolated Release replay of the detached-node candidate took 14.45 s
with the same 30 local JPEGs and cyclic input delays. It reused six decoded
nodes including all five delayed responses at immediate Actual. They took
228, 247, 195, 257 and 211 ms on the first callback. Among 28 selections
with a base, P50/P95/max was 13/247/257 ms. The earlier three normal
sessions had 13/204/344 ms across 84 selections with a base. This single
screening run still missed the response target. No node reuse change or
additional paired trials.

With 3c0be1b on the same Mac, the WebView probe tracks successful draws per
canvas and checks their union at Actual. The first four-photo smoke check
used two distinct HIFs, one JPEG and one CR2. Visible detail preceded Full
by 97 and 317 ms for the HIFs. The JPEG and CR2 delivered whole images.
All four final geometry checks passed.

A separate reusable `pnpm perf:zoom` smoke check used the five archived
Sony files, a cold application cache and uncontrolled OS cache. The interval
from harness start to completion was 2,403 ms, excluding build and launch.
These are raw per-input rAF measurements in ms. The base column now includes
visible HEIF canvases. Do not pool this group with older image-only counts.

| File | Planned delay | Base | Focus ready at input | Response | Focus | Visible | Full |
| --- | ---: | --- | --- | ---: | ---: | ---: | ---: |
| DSC00449.HIF | 0 | no | no | 128 | 518 | 518 | 690 |
| DSC00511.HIF | 50 | yes | no | 16 | 316 | 362 | 449 |
| DSC00526.HIF | 150 | yes | no | 2 | 168 | 168 | 298 |
| DSC00529.ARW | 500 | yes | yes | 3 | 3 | 3 | 3 |
| DSC02948.ARW | 0 | yes | yes | 158 | 158 | 158 | 158 |

All five final geometry checks passed. The last RAW took 1 ms to dispatch
and 158 ms to reach its first callback. It missed the two-frame target.
The run distinguishes focus, visible coverage and Full without GPU readback.
It cannot establish color, sharpening, physical presentation or a release
percentile. Both functional sessions and the candidate process exited.

## First draw of a decoded photo

A separate nonpersistent WKWebView on the M1 displayed a 6000 × 4000
camera JPEG at Actual. During a frame callback, attach the decoded photo,
set Fit bounds and then Actual bounds, and measure from the callback
to the next callback. For the same local file with distinct URLs, the
first callback after mounting a new image took 256 ms. Reattaching the
decoded node took 227 ms. Calling decode again took 1 and 0 ms respectively.
The isolated reproduction does not require a media protocol, native
Full queue, React or metadata. It identifies a first-use cost without
distinguishing internal rasterization from upload.

Prepainting a small copy reduced the next response but produced a
73–80 ms gap during preparation. Creating an ImageBitmap from a Blob
on the main thread also caused a 188 ms gap. A worker variant timed out
and then failed to transfer the bitmap. A file-URL pixel check was
rejected by the WebView. The following checks used local Blob URLs.

Creating an ImageBitmap from the already decoded element and transferring
it to a bitmaprenderer canvas took 16–19 ms for three JPEGs. First
callbacks were 16, 17 and 17 ms. Peak frame gaps during preparation
were 32, 25 and 31 ms. For the first file, mounting the original image
took 191 ms, or 209 ms if a separate canvas had been prepared but left
unused. Comparing the center and four corners at native size on each
file found zero differing channels across five 160 × 160 patches per
photo, including one Adobe RGB file. This was a canvas readback check.
It does not establish display color, orientation or large-image parity.

### Short Release screen

Two isolated Vite variants of 6d4b344 prepared a canvas for eligible
speculative Full images. The first mounted it in the main Loupe. The
second stabilized its ref and drew a small navigator copy from it.
On the archived five-photo smoke case, the last RAW responded in
158/72/50 ms in the control and two variants. Preparation took
20/22 ms and the navigator copy took 1 ms. The target was still missed.

One pair then selected nine different local JPEGs in order, from the
open directory, cycling the same four Actual delays. Cold application
state, uncontrolled OS cache, no readback. Both runs passed final
geometry checks. Times in ms, relative to Actual.

| Selection | Response, control | Response, second variant | Visible, control | Visible, second variant |
| --- | ---: | ---: | ---: | ---: |
| 1 | 195 | 139 | 327 | 272 |
| 2 | 33 | 2 | 233 | 217 |
| 3 | 2 | 2 | 49 | 50 |
| 4 | 2 | 3 | 2 | 3 |
| 5 | 96 | 28 | 96 | 28 |
| 6 | 11 | 14 | 93 | 196 |
| 7 | 2 | 2 | 117 | 84 |
| 8 | 4 | 7 | 4 | 7 |
| 9 | 37 | 34 | 182 | 180 |

Only selection 5 used a prepared canvas. Selection 6 started 70 ms
earlier relative to selection 5 in the second variant. Its wait after
the main image load event increased from 126 to 235 ms. A single pair
cannot separate changed timing from a regression. Do not ship either
canvas variant. The normal embedded bundle was restored.

## Retaining a browser decode on a ready step

Both Release traces above submitted speculative Full for selection 6
twice, 47 and 70 ms apart. When the user went from A to cached B,
C moved from second to first neighbor. The selection reset aborted C
before its browser decode finished. The next request fetched the same
descriptor again.

In d6278d7 the new selection retains that one browser consumer only for
the same source and current URL in the same directory session, direction,
cache generation and sharpening mode. Current Full readiness is reported
during layout. Native requests and interim upgrades still belong to their
original Core selection. An unclaimed decode is cancelled in a microtask.
The HEIF session and record of previously attempted candidates reset as
before.

A first attempt to replay the nine JPEGs was interrupted by screen lock.
The harness reported a timeout after 20 s with six complete observations.
The fifth selection missed the cache so the target handoff was never
exercised. This run preceded the final eligibility and layout changes. No matched window result is claimed.

For a deterministic check, bundle production React, Thumbnail, the
predecoder, projection, browser cache and lease code in a nonpersistent
WKWebView without a window. Substitute local Blob URLs and controlled
IPC replies. Hold C after Image.decode until B has mounted. The first
mock viewer with a passive readiness effect still submitted C twice,
despite a passing React act test. A first Thumbnail replay had an
incomplete asset stub and timed out. With complete asset summaries and
real Thumbnail components, the old version submitted B, C, C, D and
called decode twice for C. The final version submitted B, C, D and
called decode once for C. It held D until C completed. Both finished
with the three expected images ready and released all three resources
on clear. The test counts browser calls, not internal JPEG decodes.

79 focused frontend tests passed, including replacement, reversal,
interim, native ownership, lease and cache reset checks. TypeScript,
Vite and the embedded Release build passed. Repeat the short window
case when available before drawing timing conclusions.

### Window handoff check

After unlock, replay the same nine JPEGs in fresh profiles with 6d4b344
(A) and d6278d7 (B). On the same 60 Hz M1 with local SSD, leave the OS
cache alone and reverse the second pair. All six runs completed all nine
geometry checks. F means Full ready, b means a drawable base only and
a dash means neither. Values in selection order are ms from Actual.
Focus, visible coverage and Full coincided on these JPEGs.

| Run | Input | Preload submissions | Response | Viewport |
| --- | --- | ---: | --- | --- |
| A1 | --bFFbbFb | 9 | 195 33 2 2 96 11 2 4 37 | 327 233 49 2 96 93 117 4 182 |
| B1 | --bFFbbFb | 8 | 237 33 15 3 92 14 16 6 38 | 271 218 49 3 92 164 116 6 198 |
| B2 | -bbFFFbFb | 9 | 143 16 3 2 226 7 6 3 30 | 276 232 66 2 226 7 73 3 188 |
| A2 | --bFFFbFb | 9 | 152 98 2 2 93 2 14 5 37 | 268 215 50 2 93 2 47 5 213 |
| A3 | --bFFFbFb | 10 | 278 182 16 2 243 7 5 4 35 | 311 215 49 2 243 7 89 4 199 |
| B3 | -bbFFFbFb | 8 | 236 18 16 2 91 2 17 2 34 | 248 216 52 2 91 2 66 2 190 |

Selection 6 was submitted twice in every A run and once in every B
run. Selection 7 still had a repeated submission in B2 and A3. Total
submissions fell from 28 to 25. The first pair's 93 to 164 ms increase
at selection 6 remains unexplained. In both later pairs this photo was
ready before input. At selection 5 both builds sometimes took over
200 ms even with Full ready. All six responses occurred at callback one
with dispatch at most 1 ms. Keep the narrower reuse for the measured
reduction in submissions. These short runs establish neither timing
equivalence nor a pass on the two-frame target.

## Overlapping JPEG pages

In `b40475f`, a GPUI page change keeps exact native tiles. The worker
decodes one bounding rectangle and builds only the missing images. An
already covered page needs no worker job. A change of target invalidates
the receiver and its viewport revision. Unit checks cover cropped edges,
shifted grids, cancellation partway through conversion, reversal and Fit.

On the same M1, [the short Release check](../PERF_E2E.md#选择后立即放大)
uses two local 101,756,928-pixel originals with different orientations.
Starting with a 3072 × 2048 page, move right 1024 pixels, then down 1024,
then diagonally back. Compare every byte of all six resulting tiles at
each step with rebuilding the whole page. No differences. Times below
are one worker sample in ms, patch first and full reconstruction second.

| Step | New tiles | GFX100RF patch / full | GFX100 II patch / full |
| --- | ---: | ---: | ---: |
| Right | 2/6 | 164.8 / 162.9 | 77.2 / 212.3 |
| Down | 3/6 | 87.7 / 176.1 | 207.7 / 212.9 |
| Return | 4/6 | 167.5 / 167.8 | 210.9 / 218.9 |

Per photo the three steps generated 36 instead of 72 MiB of BGRA tiles.
The decoded rectangles contained 44 instead of 72 MiB of RGBA. Diagonal
return still requires the full rectangle. These are pixel buffer sizes.
JPEG scan work, GPU traffic and RSS can differ.

In one normal Release window at scale 1, selection delays were 1 and
50 ms. The GFX100RF had no base at input and responded at 782.6 ms.
The GFX100 II had a base and responded at 16.7 ms. Focus and viewport
were ready at 1199.2 and 716.7 ms respectively. Horizontal pan and
return reached source offsets 1024 and 0 in 166.7/166.6 and 83.3/83.3 ms.
The process stopped with zero UI and read leases. These frame callbacks
do not measure physical presentation. There is no paired window speed claim.

Both full camera checks passed on Metal, including 9 pages and 108 tiles
per photo. The first run overlapped frontend tests. GFX100RF cold preview
took 1429 ms and its slowest subsequent page took 807 ms, above 800 and
500 ms respectively. The same binary alone with fresh state measured
743 ms cold, 2.9 ms repeat and 385 ms for the slowest subsequent page.
GFX100 II recorded 571, 5.6 and 355 ms. The isolated rerun does not
explain the earlier miss. GPUI quality checks passed. The sample is too
small for the camera group's P95. Keep the reduction in tile work.

## Neighbor migration replay

To distinguish migration from later cache changes, compare the sources
in `122a10a` and `9b422f9` directly. Reuse the nine checked-in
[adapter cases](../../tests/shared/full-neighbors.json) with a count
of two, no cache hits and no source changes. A temporary React/jsdom
harness mounted each historical LoupePredecoder with its own candidate
expression or generated plan. Hold each mocked predecode promise until
the preceding queue assertion finishes. A second temporary harness
compiled each historical GPUI predecode and Session::neighbor method
with the same displayed positions and a recording channel. The old GPUI
caller only invokes the method on success, so the pending case has no
call. Compare the emitted batch before filtering its video slot.
Inspect priority and rank at the subsequent service call in both revisions.

| Trace | WebView calls in both versions | GPUI eligible positions in both versions |
| --- | --- | --- |
| Pending, start, end | none | none |
| Forward | b, c | b at 0, c at 1 |
| Reverse | b, a | b at 0, a at 1 |
| Video then JPEG | c | c at 1 |
| Filter | three, four | three at 0, four at 1 |
| Page gap | c | none |
| Reverse after jump | c | c at 0 |

All WebView sequences contained nine calls in total per revision.
GPUI had eight eligible positions and one skipped video. Both retained
Preload for generated Full. WebView advanced when the preceding request
settled and GPUI still submitted one batch to the existing worker.
The temporary harnesses isolate ordering and count. They do not
exercise native queue timing. Existing Core tables cover the readiness,
direction, bounds and admission decisions, including zero and the cap.
The two current workspace configurations each passed 1247 tests with
73 ignored. The frontend passed 655 tests.
