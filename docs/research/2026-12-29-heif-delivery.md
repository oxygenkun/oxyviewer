# HEIF tile delivery on macOS

## Separate first detail from completion

A GPUI Release replay of a local JPEG, ARW and DSC00449.HIF with
`OXY_PREVIEW_TRACE=1` put 289 and 333 ms between the ImageIO attempt
and first tile publication. The first tile reached the viewer in another
2.6 and 4.6 ms. Focus and viewport were covered in the same simulated frame.
After native completion the remaining tiles took 459 and 468 ms to merge.
This last interval is the target of the queue change.

Use `--perf-zoom --offscreen`, capture stdout and stderr separately, and
concatenate them after exit. Run `tests/perf/preview-work.mjs` for the
native intervals and `tests/perf/gpui-zoom-report.mjs` for the zoom
measurements. Each invocation has an isolated profile. The nominal 60 Hz
replay drains ready tasks between frames. A sleeping producer can miss a
drain, so the completion interval is particularly sensitive to the queue
capacity. It does not measure window presentation or upload latency.

## Fixed byte budget

Compare the instrumented baseline (fbf7305c) against the same build with
a 24-tile limit for native sessions with edges up to 512. Six 1024² BGRA
tiles and 24 512² tiles each take 24 MiB. This limit covers queued payloads
only. Artifacts still use six slots. The UI still consumes at most six
updates in a single merge. No change to decode, sharpening, tile order,
the library budget, or the number of workers.

Use the first twelve files of the prior local 30-HIF set, each a different
camera image. Source order in the pinned camera fixtures was
`20240525_162308_IMG_0009`, `20241120-214155-cam0-000-000004-0`, `7M405992`,
`AJKL0637`, `AJKL0638`, `DSC01419`, `DSC03385`, `DSC04673`, `DSCF7629`,
`DSCF9627`, `DSC_0040`, `DSC_0090`. Use three pairs AB, BA, AB, first
application access, OS cache uncontrolled, no other build or test load.
1040 × 640 logical pixels, scale 2, Actual at 0/50/150/500 ms in rotation.
All 72 selections used native tile sessions. Each trace had zero dropped
events. Each process finished with zero UI and read leases. All session
workers eventually saw cancellation on leaving the already delivered image.

| Metric (ms, P50 / P95 / maximum) | Six slots | By tile size |
| --- | --- | --- |
| Native attempt to first tile | 385 / 880 / 910 | 388 / 857 / 900 |
| First tile to first merge | 10.3 / 23.0 / 23.8 | 11.5 / 22.0 / 22.1 |
| Native completion to Full merge | 286 / 799 / 801 | 88 / 171 / 200 |
| Selection to leave | 775 / 1487 / 1532 | 559 / 1053 / 1102 |
| Zoom response with a base (33) | 20.9 / 29.6 / 30.7 | 21.6 / 30.7 / 30.7 |
| Focus and viewport (36) | 321 / 664 / 669 | 320 / 666 / 726 |

Full was ready before input 6/36 times in both versions, all at 500 ms.
All responses with a base were within two nominal refresh periods.
The first photo in each process lacked a base. Its response was 136, 127,
110 vs 115, 91, 152 ms. It was also the slowest focus in every process.
The 726 ms wait included 771 ms from decode attempt to first tile starting
before zoom input, vs 679–697 ms in the three baseline runs. The corresponding
first merge to focus interval was 8 ms vs 8–11 ms. At 150 ms the slowest
candidate also waited longer before the first tile (717 vs 657–665 ms).
There was no repeatable improvement in first detail.

Each row gives raw focus and viewport timings in ms, in selection order.
The frame probe reported the same values for both.

| Version | 0 ms | 50 ms | 150 ms | 500 ms |
| --- | --- | --- | --- | --- |
| A1 | 669,472,121 | 344,431,94 | 162,529,321 | 4,19,416 |
| B1 | 650,474,111 | 324,378,94 | 121,577,300 | 4,20,350 |
| B2 | 666,406,105 | 347,338,93 | 88,503,320 | 22,18,414 |
| A2 | 644,412,101 | 328,409,93 | 90,516,314 | 22,19,355 |
| A3 | 664,416,106 | 342,304,94 | 89,516,366 | 13,20,408 |
| B3 | 726,409,110 | 346,350,95 | 91,521,304 | 22,17,378 |

Elapsed seconds were 10.60, 10.26, 10.22 vs 8.20, 6.94, 7.06.
Total process CPU seconds were 16.96, 16.38, 16.47 vs 15.76, 15.15, 15.39.
Peak retained CPU images were 253,811,712 bytes in every run. RSS peaks
in MiB were 2471, 2572, 2734 vs 2459, 2876, 2491. This does not establish
a reduction in peak memory. The console was locked. Live window frame
times, 120 Hz behavior, and performance on other hosts remain unverified.

## Pixel and service checks

Keep the small-tile change for its shorter completion interval. On the same
12 pinned inputs, run `tests/cameras/check.py --full --enforce-budgets --pinned`
with their original filenames in a separate pass. All twelve delivered
ImageIO tiles. The camera suite reported zero failures and zero missing
inputs. The largest per-channel Metal mean absolute errors across these
samples were 1.649, 1.238 and 1.278. ExifTool reported overlapping MakerNotes
or out-of-order entries on some inputs.

| Local service | First P95 ms | Repeat P95 ms | HIF budget ms |
| --- | ---: | ---: | --- |
| Metadata | 3.904 | 0.309 | 6 / 1 |
| Thumbnail | 179.402 | 1.252 | 200 / 4 |
| Stable preview | 463.918 | 5.364 | 600 / 10 |
| Full | 938.467 | — | 1500 |

With twelve files, nearest-rank P95 is the maximum. The camera check
enforces individual preview limits. The table compares the saved results
against the HEIF-specific service limits separately. These are scoped
checks and do not qualify the entire camera manifest.

## WebView tile timing

An archived 30-photo HIF replay contained 59 HEIF requests including
29 preloads. Request IDs matched the native log, but the drawn canvases
had no generation and the replay predates separate zoom focus and visible
events. The current offline report rejects this incomplete timeline.
A later five-photo pan report passes all zoom checks and yields null for
the missing per-tile timing. No matching by file name or timestamp.

With tracking enabled, the canvas now keeps a rectangle and the time
immediately after its draw. The existing gap subtraction returns the
draw that first closed the target. Focus and viewport can use different
draws. Their frame callbacks may run before the separate callback that
samples the first tile. The canvas generation and request UUID link
the two process logs without subtracting their timestamps.

A nonpersistent WKWebView used real component code, the early zoom probe,
Blob fetch and canvas draws. Native calls, events, shortcuts and a 16 ms
frame scheduler were simulated. A center tile arrived before the session
reply, and a wrong-generation event was ignored. Pixel samples at the
centers of all nine 256² tiles matched. Focus was drawn at 35 ms and
observed at 40 ms, viewport at 91 and 111 ms. These are harness timestamps,
not window latency. The native timings stayed empty in this run.

## Starting both WebView subscriptions

The baseline at 7e8f5fae waited for the tile listener before requesting
the status listener. The candidate starts both in one turn, still waiting
for both handles before asking Core for Full. Delaying the tile handle in
the test shows that the status subscription can complete independently.
If it fails or the view closes, no Full starts and any late handle is
released exactly once.

Repeat the nine-tile WKWebView fixture above with an 8 ms simulated delay
per listener. In one baseline and one candidate process, registration
start to Full request was 24 and 11 ms, request to first accepted tile was
4 ms in both, and all nine pixel checks passed in both. No listeners
remained after React unmounted the view. This shows removal of the serial
dependency with a controlled delay. The real Tauri registration latency
and effect on window zoom remain unmeasured while the console is locked.

## Holding distant thumbnails during zoom

Compare 05fce65b with a zero-length speculative prefix only while a
zoomed HIF was waiting for Full. Keep active work, selection, visible
and nearby slots, and the warm cursor. Same offscreen Release setup
and twelve files as above, AB/BA/AB. Counts below use Core worker
starts after ZoomInput and before FirstTileMerged for selection one.

| Metric | Control | Hold |
| --- | --- | --- |
| New Preload starts during first zoom | 5/5/5 | 0/0/0 |
| Total Preload starts | 5/5/5 | 5/5/5 |
| First response without base, ms | 155.9/166.2/154.3 | 150.9/148.1/147.3 |
| First focus and viewport, ms | 714.9/704.8/771.4 | 686.9/703.6/676.8 |
| Final response, ms | 18.0/26.4/19.6 | 25.9/20.1/20.1 |
| Final focus and viewport, ms | 342.8/343.6/403.1 | 369.3/373.6/331.6 |
| Full ready at input | 6/36 | 6/36 |

The 150 ms group's focus median rose from 335 to 378 ms. On extending
to the 30 different local HIFs, BA, the first 23 speculative starts
moved from the first zoom to gaps after Full. Both arms still had 29
bases at input and five Full hits at input. The first selection had no
base at input. Control showed a thumbnail at 145 ms on the Core clock.
The candidate never showed a base for the first selection. Its common
thumbnail job finished with two consumers at 117 ms, no cancellation
and no decode timing. First response was 165.1 → 771.8 ms despite
focus and viewport of 907.6 → 771.8 ms. Second focus was 347.6 → 356.3 ms.
Last response 21.9 → 22.6 ms and focus 309.4 → 347.1 ms. Neither a causal
link to scheduling nor the reason for the missing thumbnail can be
established from these traces. Remove the trial.

With the original scheduler and anonymous media outcomes, one new run
of all 30 showed the first thumbnail at 138 ms on the Core clock.
First response 155.4 ms, focus 826.6 ms. All 30 thumbnail calls returned
ok and were accepted, including the job shared by both readers of the
first thumbnail. All nine processes finished with zero outstanding
leases, zero reads and no dropped events. The console remained locked.

A separate two-file grid check deliberately failed on an invalid JPEG.
It reported one cache error and rejection and one successful call and
acceptance. Neither had a decode duration. No cancellation or dropped
events. Older logs leave both outcome counts null. This negative check
ends on the expected grid failure before normal exit lease validation.

## Offscreen tiles at Actual

HEIF transfers can finish out of order. A visible canvas with a single
draw outside the clipped stage was sufficient to report a response in
the WebView probe. The probe now projects the visible rectangle into
canvas coordinates at input and while waiting for a response. A tracked
tile must overlap by a positive area. A native base or thumbnail can
still supply the first pixels. Focus and viewport require the same full
coverage as before.

A deterministic five-frame test uses a 1536 × 1536 canvas and a centered
800 × 400 stage. The first tile starts at y = 1024, beyond the visible
bottom at 968. Without a base the response moved from frame 1 to 2.
With either base it stayed at 1. Focus, viewport detail and completion
followed on frames 3, 4 and 5. A scaled pre-input case also covers edge
contact, one pixel of overlap and a new generation on the same canvas.
All 846 frontend tests passed. This does not change rendering. Historical
traces lack the full per-frame geometry to correct old response samples.

## Queueing completion after the last tile

The single producer used the six-large-tile limit for Finished, including
after a stream of small tiles. When 6–23 updates remained, it slept in a
2 ms retry loop despite free channel space. Keep all pixel limits, FIFO
delivery, the bounded channel and the six-update merge limit. Only the
final message can use any remaining slot. A regression checks 6, 23, 24
and receiver closure. The old sender failed at six.

On the M1, time the send itself with temporary Release instrumentation
on both sides of the change from 413e4b9f. Use the first five HIFs in the
[fixed order](#fixed-byte-budget), local files, fresh profiles, nominal
60 Hz offscreen replay. Each cell gives queue length before the send and
microseconds spent submitting it. Zero means less than one microsecond.

| HIF | Old queue / µs | New queue / µs |
|---|---:|---:|
| IMG_0009 | 12 / 17660 | 12 / 0 |
| cam0-000-000004-0 | 20 / 12690 | 24 / 15176 |
| 7M405992 | 14 / 17671 | 14 / 0 |
| AJKL0637 | 22 / 10063 | 22 / 0 |
| AJKL0638 | 2 / 0 | 4 / 0 |

A separate pair of 60 Hz window runs used the original and rebuilt
executables without the timing code. Both runs used the same file order.
The other changes in the rebuild concerned folder paging and indexing.
No folder was opened. All times below are frame proxies from input in ms.

| Input delay | Response old / new | Focus old / new | Viewport old / new |
|---|---:|---:|---:|
| 0, no base | 296.41 / 238.06 | 1013.11 / 938.01 | 1029.76 / 938.01 |
| 50 | 16.54 / 16.61 | 483.22 / 416.58 | 499.88 / 416.58 |
| 150 | 16.61 / 15.69 | 183.42 / 215.66 | 183.42 / 215.66 |
| 500, Full ready | 16.62 / 16.65 | 16.62 / 16.65 | 16.62 / 16.65 |
| 0, base ready | 16.54 / 16.47 | 433.17 / 449.80 | 433.17 / 449.80 |

All four processes finished with zero outstanding leases, reads or
dropped trace events. The worker avoided a wait at three matching queue
depths. Focus was slower twice. A single pair cannot establish a change
in window latency. The five pinned inputs passed the camera suite with
no missing files. Maximum first metadata, thumbnail, preview and Full
times were 2.323, 162.198, 513.930 and 679.092 ms. The independent GPU
check on DSC00449.HIF covered all 140 native and 35 artifact tiles.

## Sharing the Metal display frame

Measure native publication first. Previously macOS could sharpen one
whole frame on Metal, split it into RGBA payloads, copy the payloads for
the GPUI consumer and later rebuild the same frame for JPEG encoding.
Keep one immutable frame for the native session whenever the dimensions,
tile count and existing 256 MiB assembly limit permit it. Publish each
region in the existing order. The sole consumer takes the region and
copies it to BGRA outside the store lock. Drop pending regions on
cancellation or replacement. Preserve the one-second dwell, background
permit, generation and source checks for writing the Display variant.
CPU sharpening, other layouts and repeatable WebView reads retain their
original path.

On the M1 Mac compare the Release build with the camera preview changes
against the same build with shared regions. Use a fresh profile per
process, local SSD with the OS cache left in place and three pairs in
AB/BA/AB order. The first two sequences use simulated frames during
screen lock. Use the first five paths for the shorter sequence.

```sh
d=tests/fixtures/cameras
OXY_GPUI_HIF_SHARPEN=1 OXY_PREVIEW_TRACE=1 OXY_PREVIEW_LEASE_TRACE=1 \
  target/release/oxyviewer-gpui --perf-zoom --offscreen \
  tests/fixtures/DSC00449.HIF "$d/7M405992.HIF" "$d/DSC01419.HIF" \
  "$d/DSC03385.HIF" "$d/DSC04673.HIF" tests/fixtures/DSC00511.HIF \
  tests/fixtures/DSC00526.HIF "$d/20241120-214155-cam0-000-000004-0.HIF" \
  "$d/FSC00119.HIF" "$d/JAM07897.HIF"
```

Ten photos per launch, 30 zooms per version. Times in ms use nearest
rank. Publication includes sharpening. First publication to completion
measures the remaining event publications. The consumer still has to
convert and merge the pixels after those events arrive.

| Interval | Control P50 / P95 / max | Shared P50 / P95 / max |
| --- | ---: | ---: |
| Native publication | 52 / 221 / 229 | 31 / 72 / 130 |
| First publication to native completion | 20.65 / 61.45 / 65.98 | 0.051 / 0.089 / 0.094 |
| First publication to first tile merged | 7.95 / 20.57 / 20.82 | 8.64 / 22.57 / 22.77 |
| First tile merged to Full merged | 115.7 / 225.2 / 231.6 | 116.1 / 207.9 / 208.7 |
| Input to focus and viewport | 188.1 / 426.6 / 560.8 | 186.6 / 355.4 / 435.4 |
| Input to Full merged | 283.8 / 621.5 / 758.8 | 278.3 / 554.3 / 609.6 |
| Input to response, 27 with base | 22.3 / 34.3 / 35.4 | 22.5 / 34.8 / 35.4 |

Three per version already had Full. Three lacked a base. The latter
responded in 42/44/43 → 49/49/47 ms, before first tile publication.
Their focus times were 304/319/304 → 319/321/329 ms. Process CPU seconds
were 6.69/6.45/6.33 → 6.21/6.21/6.10. Peak RSS was 3215/3506/3732 →
3481/3464/3570 MiB. No consistent process memory gain on this sequence.

With five photos, first response medians were 42 → 43 ms and first focus
317 → 301 ms. Median peak RSS was 2571 → 2296 MiB, CPU 4.23 → 4.12 s.
Repeat two pairs with the final JPEG row splitter and RAW source guard.
Peak RSS was 2575/2688 → 2280/2283 MiB. Publication medians were 57 →
32 ms, but first focus was 331/304 → 347/303 ms. The short sequences
confirm less producer work. They do not establish faster first focus.

After unlocking the console, remove `--offscreen` and run three more
five-photo pairs at 60 Hz. The control uses the earlier four-strip JPEG
splitter and RAW guards. The candidate includes their final refinements.
Neither enters the sharpened HEIF session. All 30 selections reached
focus, viewport and Full. No outstanding reads, UI leases or dropped
trace events. Publication medians were 83 → 34 ms and first publication
to native completion 31.51 → 0.05 ms. The first tile reached the viewer
in another 0.20 → 0.27 ms at the median. Both builds had a maximum
response of 16.7 ms on the 12 inputs with a base. First response without
a base was 218/130/109 → 160/136/193 ms. First focus took 435/480/392 →
394/372/510 ms. Last focus took 300/250/200 → 233/200/200 ms.
Peak RSS was 2471/2612/2579 → 2319/2321/2319 MiB and CPU seconds
4.66/4.32/4.14 → 4.44/4.12/3.98. These are application callbacks.
The first-focus tail remains open.

With `OXY_HIF_FIXTURE` set to DSC00449.HIF, the native Metal check
consumed all regions from the same allocation, released the frame after
the dwell and found only a Display artifact with one sharpening step
and no assembly. A separate synthetic check compares each BGRA byte
including alpha and partial edges, rejects a stale generation and takes
each region once. Cancellation releases the last unread region. The
unsharpened camera suite uses a different path.

## Rejected sharing without sharpening

Repeat the first five paths from [the Metal comparison](#sharing-the-metal-display-frame)
with `OXY_GPUI_HIF_SHARPEN=0`, a fresh profile per window and the same
GPUI Release build options on the M1. A publishes RGBA tiles. B passes
regions of the canonical cache frame to the native consumer. Six pairs,
alternating AB and BA, 30 zooms per version. The first three pairs
suggested slower focus so the same order was repeated. All windows
closed with zero read and UI leases. Each version had 24 inputs with a
base and none with Full ready.

| Interval in ms | A P50 / P95 / max | B P50 / P95 / max |
| --- | ---: | ---: |
| Native publication | 28 / 51 / 55 | <1 / <1 / <1 |
| Response, base ready | 16.6 / 16.6 / 16.8 | 16.6 / 16.6 / 16.7 |
| Focus, base ready | 166.6 / 200.0 / 216.5 | 166.6 / 233.2 / 249.9 |
| All focus | 166.6 / 358.8 / 389.9 | 183.1 / 404.1 / 405.7 |
| All viewport | 166.7 / 364.3 / 389.9 | 183.2 / 404.1 / 405.8 |
| All Full merged | 198.7 / 391.2 / 430.9 | 206.0 / 436.3 / 436.5 |

First responses in ms were 140/116/114/175/122/114 and
123/131/141/139/137/133. First focus was 390/350/347/359/355/348
and 390/364/341/406/404/366. Peak RSS ranged over 2136–2237 and
2185–2210 MiB. Native completion excludes the consumer's conversion
and merge. Keep the original unsharpened path. Faster publication did
not translate into faster focus. This leaves the separately measured
whole-frame Metal sharpening path unchanged.
