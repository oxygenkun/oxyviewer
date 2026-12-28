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

The screen locked after the window measurements. The latest WebView
summary fix has component coverage but lacks a new real-window
comparison. GPUI's late checks use offscreen rendering. The earlier
observations on the 60 Hz display cannot establish behavior on
120 Hz hardware, another OS or removable storage. Visible zoom over
SMB, browser and GPU memory attribution, and concurrent video seeking
with person analysis, indexing and tag scanning remain unverified.
