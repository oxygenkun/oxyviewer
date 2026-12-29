# GPUI first window and batch updates

## Drawing a ready selection

Release on Apple M1, macOS, 60 Hz, local SSD. The control was `881a730b`.
The candidate changed only the thumbnail delivery in the GPUI grid and
the call from the viewer's render path. Both used the same quality-check
build, default window, local sources, fresh application state per launch
and an uncontrolled OS cache.

A separate instrumented launch located the missed draw. Times in ms
from entry to the window builder were 3.5 for selection, 49.8 for
thumbnail pixels, 53.6 for the end of the initial synchronous draw,
90.9 for the next render, 135.5 for the UI receiver and 151.6 for the
following render. These marks were removed before the comparison.

When the loupe has no base, try one nonblocking receive for the selected
index on an existing draw. The async task remains responsible for waking
the window when needed. Both paths finish the same slot. The folder
epoch and reply channel distinguish a late callback from a replacement
read at the same index. The draw itself needs no additional notification.
Single-file opens without a grid or strip do not request this thumbnail.

Run with `OXY_PREVIEW_TRACE=1` and the arguments below. Keep stdout
and stderr separate during collection. Use the selected-to-first-layer
interval and the input-to-response, focus, viewport and Full intervals
within each matching `full-N` trace. The response is a frame callback
proxy. It does not measure display scanout.

```sh
target/release/oxyviewer-gpui --perf-zoom \
  tests/fixtures/cameras/nikon_z50.JPG tests/fixtures/DSC00529.ARW
```

The first three control response samples were 168, 136 and 139 ms.
Use the first drawable layer as the primary measure and check the
response and detail distributions separately. Thirty independent pairs
alternated AB and BA in three blocks of ten. Each pair repeated the
same two photos to isolate the initial window. Times below are nearest
rank P50 / P95 in ms. First and maximum columns give control → candidate.

| Input and milestone | Control | Candidate | First | Maximum |
| --- | ---: | ---: | ---: | ---: |
| JPEG immediate, first layer | 125.1 / 144.1 | 76.8 / 152.7 | 122.3 → 190.5 | 160.5 → 190.5 |
| JPEG response | 138.9 / 168.7 | 129.8 / 168.9 | 134.0 → 204.1 | 173.8 → 204.1 |
| JPEG focus | 331.5 / 418.7 | 327.7 / 387.4 | 433.8 → 387.4 | 433.8 → 402.2 |
| JPEG viewport | 331.6 / 418.7 | 333.3 / 387.5 | 433.9 → 387.5 | 433.9 → 402.2 |
| JPEG Full | 343.8 / 436.1 | 339.3 / 403.0 | 440.0 → 403.0 | 440.0 → 417.9 |
| RAW 50 ms, response | 16.6 / 16.6 | 16.6 / 16.6 | 16.6 → 16.6 | 16.7 → 16.7 |
| RAW focus | 283.2 / 366.6 | 266.6 / 316.6 | 250.0 → 283.3 | 383.3 → 333.3 |
| RAW viewport | 283.3 / 366.6 | 266.7 / 316.7 | 250.0 → 283.3 | 383.3 → 333.4 |
| RAW Full | 299.9 / 406.4 | 291.3 / 333.0 | 274.9 → 298.4 | 409.2 → 361.2 |

JPEG input arrived at a median 0.16 ms without a base on both builds.
The first layer arrived earlier in 27/30 pairs. Its block medians were
126/125/125 → 77/77/75 ms. Keep the earlier delivery. Both slow candidate
launches are included. In pairs 1 and 7, Core finished the thumbnail at
171 and 137 ms, followed by the first layer at 191 and 153 ms. In pair 1
the request itself reached Core at 56 ms. The next two blocks had layer
maxima of 100 and 83 ms. There is no demonstrated tail improvement.

RAW always had a base at input. Its scheduled 50 ms input landed at
50.2 → 66.7 ms median, with P95 66.8 → 66.7 ms. The paired median
input difference was 0.01 ms. Do not infer faster RAW decoding from
the shorter input-to-detail interval. Full was never ready at input.
All 120 operations reported a thumbnail first, response, focus,
viewport and Full. All 60 processes stopped with zero read and UI
leases. This test does not cover a cold OS cache, a 120 Hz display
or a diverse camera population.

## Updating a filtered selection

Select all visible photos under **Untagged** and add one manual tag.
The old GPUI completion handler removed index zero from the visible
vector once for every edited row. At 100,000 rows that moves
4,999,950,000 indices. Apply the edits to the frozen targets and
refresh the affected matches once. Core still reconciles every target,
including a removal where another source might supply the same tag.
Metadata and tag rows in one summary now reach the filter together.
An obsolete tag revision still permits newer metadata to apply.

Measure only the synchronous completion handler in Release. A temporary
driver compiled the original method from `881a730b` beside the new method.
Build a fresh session with numbered JPEG paths, no embedded tags, an
active Untagged filter and all indices in ascending order. Time
`committed_tag` for tag 7 after preparing the targets. Check zero
visible rows, all indices dirty and the remembered tag. Run AB, BA, AB.
The experiment models directory size only. It excludes Core writes,
sidecar handling, rendering and the next summary read.

| Rows | Original µs | Batch µs |
| ---: | ---: | ---: |
| 1,000 | 249, 189, 202 | 148, 80, 85 |
| 10,000 | 8,203, 9,437, 9,924 | 902, 917, 1,042 |
| 100,000 | 789,879, 794,331, 788,560 | 8,011, 7,998, 8,195 |

For the separate real-photo check, use `OXY_GPUI_JUMP=filtered` with
`--perf-scroll --offscreen` on 36 different local JPEGs. Compare the
same control with the combined thumbnail, filter and index changes.
All six isolated sessions warmed and summarized 36 items under an empty
filter, returned to the grid with no duplicate requests or errors and
closed with zero leases. Warm times in ms were 1318/1178/1087 and
1156/1097/1125. Offscreen frame P95 was 23.9/23.7/23.6 and
23.6/23.1/23.9 ms. No frame exceeded 50 ms. This verifies continued
progress and does not establish a frame rate gain.

## Starting an index during continuous browsing

The Core worker used to wait for an idle interval before reserving a
new root. Every Full read extended that interval. Share the manual tag
scan policy across reservation, discovery and the checkpoints for new
asset listings. If foreground work is still active after 300 ms, admit
adjacent entries for 8 ms. Check cancellation independently. A pending
listing shared with browsing still has to complete. A buffered listing
still yields between write batches. Final cleanup waits for idle.

Compare Release Core from `881a730b` against the worker change, in
the same build configuration as GPUI. A local driver created a fresh
database, cache and root, with 18 different real JPEGs at the root and
18 in one child. Start the index after the first selected Full read.
Materialize and release 18 Full reads from the original photos at
80 ms intervals. Record the two library events, sample the index queue
once at 1440 ms and check all 36 assets at completion. Runs alternated
AB, BA, AB. All times below are ms from the start of the driver loop.

| Milestone | Original | Shared admission |
| --- | --- | --- |
| Directory tree, no foreground | 2, 1, 1 | 1, 1, 1 |
| Index complete, no foreground | 4, 3, 2 | 3, 3, 3 |
| Directory tree, browsing | 1670, 1683, 1671 | 326, 331, 332 |
| Assets at 1440 ms | waiting in all three | 36 in all three |
| Index complete, browsing | 1676, 1689, 1679 | 1674, 1683, 1674 |
| Last foreground read finished | 1371, 1375, 1369 | 1376, 1375, 1375 |

Across 54 foreground reads per version the P50 / P95 was
6.92 / 13.75 → 6.31 / 11.64 ms. The longest read increased from 15.96
to 23.82 ms. All leases returned and shutdown took under 1 ms. Keep
the change for earlier directory availability and asset progress.
It does not speed up final publication. A single long read can exceed
the slice. The final idle wait can still delay other roots. This check
does not measure texture upload, a pending fast listing, external drives
or simultaneous person inference.

## Retiring a folder

The async UI task holds a receiver even after the grid is replaced.
Close each retiring channel on directory replacement and window close.
The worker checks the receiver after preparing the request, during
materialization and pixel conversion, and before creating the drawable.
Keep Core cancellation and final epoch checks. A native call in progress
can still run until its next checkpoint.

The regression closes the channel while the read lease is active. The
worker reports cancellation without copying any bytes. UI and read
lease counts return to zero and the next request for the same file
succeeds. Scrolling within the same folder does not close the channel.

Compare the combined changes from the previous sections to the build
with thumbnail cancellation and the neighbor conversion check. Run
Release `--quality` with the generated `folder-switch` fixture, 96 PNGs
per directory. Open the root and switch 20 times, alternating early
departure with a complete drain. Check path and red channel for every
delivered image. Both runs had zero live retired drawables at all 21
checkpoints and no final leases. First thumbnail P50 / P95 / maximum
across switches was 35.1 / 52.2 / 53.2 → 32.5 / 46.4 / 52.1 ms.
One pair checks correctness under churn. The measured endpoint is
arrival at the grid. No screen latency improvement is assumed.

## Losing space while converting a neighbor

After the read passes admission, a selected fitted preview can take
space while the native decoder is running or RGB tiles are being
converted. Reuse the existing per-tile cancellation check to ask whether
the complete BGRA result can still be retained. Stop before allocating
the next tile if it cannot. A smaller candidate can still fit. Keep
the separate admission rule for distant JPEGs and the final check on
publication. Handing the source to the new selection takes precedence.

A temporary Release driver compared the previous conversion loop and
the new loop in one binary. Decode each original to RGB and prepare a
fresh copy outside the timer. Begin with exactly enough room for the
BGRA result. Subtract 1 MiB from the reported free space after tile one.
This deliberately forces the race. Timings in µs include releasing the
source and, on cancellation, the partial frames. Pairs ran AB, BA, AB.

| JPEG | Tile count | Original µs | Early exit µs |
| --- | ---: | --- | --- |
| Nikon Z50, 5568 × 3712 | 24 → 1 | 12384, 11571, 11963 | 704, 371, 709 |
| DSC_0293, 8256 × 5504 | 54 → 1 | 26203, 25921, 26032 | 669, 377, 673 |

For both images the candidate stopped before any output allocation if
space was already gone at tile zero. The original built all tiles.
With space unchanged both versions built all
82,673,664 and 181,764,096 bytes. The new loop then took
11811/12554/11843 and 26127/25725/29614 µs against
11761/11844/12255 and 25514/26213/26482 µs. The regression inserts an
actual fitted frame into a scaled budget at the second checkpoint and
checks the next, smaller candidate. No estimate of natural frequency
or process memory savings follows from this forced timing.

Replay the [three real JPEGs](2026-12-29-grid-work.md#distant-jpeg-working-set)
with the same two combined builds as the directory check. At 500 ms all
three pairs hit both neighbors. Last response was 25/27/28 → 29/24/25 ms
and focus and viewport were 51/52/52 → 51/52/51 ms. At 80 ms both
builds missed both neighbors. Last response across five pairs was
28/26/28/28/28 → 28/31/28/28/28 ms. Focus was
135/125/150/133/133 → 151/141/140/124/114 ms. The first two increases
did not repeat in the following three pairs. All 16 offscreen sessions
returned both lease counts to zero. No zoom speedup is claimed.

## A short folder switch check

Set `OXY_GPUI_JUMP=switch` and run
[`--perf-scroll --offscreen`](../PERF_E2E.md) with the generated
`folder-switch` root. Share the entire switch loop and the existing
per-condition deadline with `--quality`. Open the root, visit directories
1 through 20, drain even visits, verify pixels and paths, check retired
images and wait for both lease counts to return to zero.

With the same Release binary, the short path took 12.26 s, then
`--quality` with the fixture took 14.20 s, then another short path took
9.78 s. CPU user time was 3.97, 7.76 and 3.70 s respectively.
All three logged 21 checkpoints, zero retired drawables and the
expected 96 images on drained visits. The short path starts in a clean
headless viewer and skips the rest of the workspace, GPU calibration
and HIF comparison. Compare equivalent setups for latency. For daily
changes start with `pnpm test:gpui:browse`, which took 2.22 s with
compiled tests, 176 passes and 9 ignored cases.

## A single reader during explicit RAW zoom

At `c46013a2` try the one-reader JPEG refill rule only during explicit
RAW zoom before detail is ready. Leave active reads and the selected
thumbnail alone. A window run did not receive a first frame on the locked
console. Stop that process and record the run as incomplete. The results
below are all from separate `--perf-zoom --offscreen` processes with
fresh state and the OS cache left in place.

For the first five local RAWs (two CR2, three NEF) with the usual
0/50/150/500/0 ms input schedule, all five thumbnail jobs still started
before the first merged tile. In three pairs the first response was
93/94/89 → 85/100/55 ms and focus was 298/294/291 → 308/291/333 ms.
The second focus was 330/330/336 → 320/331/329 ms. Both leases drained
in all six runs.

Extend to the first 12 RAWs, adding a NEF, five CR2s and a NEF. In
two pairs first-tile thumbnail starts fell from 12/12 to 6/7. First
focus was 366/305 → 256/338 ms and second focus was 316/317 → 312/300
ms. The final image was ready at the delayed input in all four sessions.
One control exited with a UI lease still active. Stop the comparison
there. The first focus improvement did not repeat and the five-photo
case did not reduce work. Remove the refill change and investigate the
unexpected lease with the original scheduler.

## Rejected RAW Full handoffs

The original 12-photo control at `c46013a2` returned a successful
second neighbor of selection seven 270 µs after cancellation. No
consumer accepted the resource. At exit the registry counted one UI
lease and zero reads. With `OXY_PREVIEW_TRACE=1` and
`OXY_PREVIEW_LEASE_TRACE=1`, the second of two additional controls
reproduced the failure. Serial 26 was registered 72 µs after
cancellation, unpinned, then persisted (4,547,963 bytes). No read,
renewal or release followed. The count includes five seconds of
publication grace. This demonstrates an unnecessary reservation at
shutdown without establishing a permanent leak.

For an embedded RAW Full that is pending persistence or already
persisted, check cancellation again after writing projection facts
and before publishing the in-memory ID. If Core rejects the ID,
end its initial grace under the registry lock only while the
original handoff still owns it. An active publisher hit or projection
restoration refreshes the deadline. A UI renewal also replaces it.
Never shorten those deadlines on behalf of the rejected producer.
Output skipped under backpressure may pass directly to another
waiter, so it is excluded. Read pins and background persistence
remain independent.

Same original refill rule, same 12 RAWs and isolated GPUI Release
offscreen setup. The six sessions completed all 72 selections with
zero UI leases, read leases and dropped events. Three hit the race.
Times in µs below use the same monotonic trace within each process.

| Run | Cancellation | Registered | Media returned | Initial grace ended |
| --- | ---: | ---: | ---: | ---: |
| Control with lease trace, 2 | 2243145 | 2243217 | 2243365 | missing |
| Fixed 2 | 2235076 | 2235135 | 2235277 | 2235278 |
| Fixed 3 | 2169083 | 2168905 | 2169052 | 2169265 |
| Fixed 4 | 2192659 | 2192756 | 2192900 | 2192901 |

Run 3 cancelled after media returned. The other two cancelled before
registration. All three still finished the same cache write. The first
focus proxy across the six sessions was 350/310/295/327/285/307 ms.
This is a lifecycle check. The console remained locked for these runs.

After the console unlocked, run the same 12 photos in two fresh
Release windows at `40efec94` with both trace flags. All 24 operations
completed. There were no dropped trace events or outstanding leases.
Neither session hit the rejection race. The first input had no base.
Response was 162.09/176.25 ms and focus and viewport were
526.85/426.26 ms. The final 500 ms input had Full ready in both runs.
Response, focus and viewport were 16.62/16.64 ms. These two sessions
verify shutdown separately from the offscreen race evidence.

The isolated registry regression also covers an active reader, renewed
and republished deadlines, unrelated formats, lower levels and skipped
output. The actual active-hit test checks that the second consumer
keeps its handoff. Reuse `pnpm test:zoom:rust` for the non-window
checks, 120 passes and 12 ignored in 2.32 s with compiled tests.

## JPEG Fit scratch buffers

The goal was to reduce temporary RGB storage during a cold fitted preview.
Use the same M1 Mac, SSD and 60 Hz window as above. Compare `f99877dc` with
the resize change alone. Both use the workspace Release binary with
`quality-check`. Keep OS file caches. Keep the CPU limit, full sampling,
triangle filter, camera orientation, color handling, first-frame path and
native tiles unchanged.

Previously each half required a destination of its own. Both outputs
were still live when concatenating them into a third allocation.
Writing disjoint halves directly into the final RGB image removed
32 MiB of cumulative allocations per 4096 × 2731 preview, but the
filter's own buffers were live earlier and still set the peak.

Split the long axis into four 1024-pixel strips. The existing two
workers each keep a resizer for two strips. The center strips need
samples on both sides, so process them first to avoid enlarging the
scratch buffer in the second pass. The samples still come from the
whole source. A busy helper or a failed thread launch uses a serial
resize. Test both axes, odd sizes, cross-strip pixels and bytes just
outside a borrowed destination with `cargo test --locked -p oxy-media
--lib -- jpeg_fit --include-ignored`. The ignored case needs local photos.

For the isolated measurement, link a temporary Release caller of
`oxy_media::preview_pixels` with the same dependency features. Start
after reading the JPEG. Count successful Rust allocation sizes, track live
bytes net of releases and count a resize at its new size. Measure through
return of the fitted RGBA, including that result. Exclude the caller's
original JPEG and any native allocations outside Rust's global allocator.
Do not add these numbers to RSS. Use `/usr/bin/time -l` on each child for
the separate process peak. Alternate AB and BA in three fresh pairs per
file, reversing the starting order on alternate files. Compare the SHA-256
of every returned RGBA byte and the dimensions on the first pair. All six
matched. The small square image is a control.

| JPEG | Peak live Rust MiB | Total requested MiB | Process peak MiB | Fit ms |
| --- | ---: | ---: | ---: | ---: |
| Nikon Z 50 | 135.2 → 113.5 | 210.8 → 157.6 | 183.1 → 129.5 | 163 → 156 |
| Nikon Z 8 | 227.2 → 195.0 | 303.0 → 239.4 | 294.8 → 262.8 | 259 → 259 |
| Sony α7R V | 279.3 → 242.2 | 355.3 → 286.8 | 365.6 → 328.7 | 465 → 465 |
| Canon EOS R6 | 132.4 → 111.1 | 207.8 → 155.0 | 176.9 → 123.7 | 132 → 131 |
| DSCF0075 | 24.6 → 24.6 | 24.8 → 24.8 | 31.8 → 31.9 | 11 → 11 |
| Nikon Z 6III | 149.6 → 126.1 | 225.3 → 170.2 | 205.1 → 149.5 | 214 → 213 |

These are medians. The Sony times were 462/465/467 → 465/463/468 ms.
Only the isolated caller counted allocations. The following real windows
used the earlier four-strip implementation with the library's column
splitter and one temporary profile per launch. For the measurements above
and the final implementation each row is split before starting the helper,
so neither worker needs a mutable view of the other worker's columns.

```sh
d=tests/fixtures/cameras
OXY_PREVIEW_TRACE=1 OXY_PREVIEW_LEASE_TRACE=1 target/release/oxyviewer-gpui --perf-zoom \
  "$d/nikon_z50.JPG" "$d/nikon_z8.JPG" "$d/sony_a7r_v.JPG" \
  "$d/canon_eos_r6.JPG" "$d/nikon_z6_iii.JPG" "$d/canon_eos_r6_mark_ii.JPG" \
  "$d/nikon_z5.JPG" "$d/sony_a7r_iii.JPG" "$d/nikon_z9.JPG" "$d/canon_eos_90d.JPG"
```

In three AB/BA/AB pairs, process peak RSS was 1503/1430/1432 →
1325/1330/1360 MiB. Process CPU seconds were 7.69/7.88/7.88 →
7.71/7.95/8.15. The first zoom had no base. Response was 163/155/135 →
138/134/161 ms and focus was 430/347/368 → 366/560/378 ms. The 560 ms
run took 516 ms to merge Fit and 52 ms for the concurrent Full cache
hit. The other 27 inputs on each build already had a base. Nearest-rank
P95 response was 16.6 ms on both. Focus and viewport P95 were both
917 ms, maxima 933 → 967 ms. Three inputs per build had Full ready.
A fifth-photo predecode hit once on the control, delivering Full before
Fit. All 60 zooms reached focus and viewport, with zero leases at shutdown.

A separate three-pair run with just the first five files did not reproduce
the 560 ms wait. First focus was 351/319/395 → 323/327/369 ms. Sony
focus medians were 917 ms on both. Peak RSS went the other way, from
1214/1157/1305 to 1363/1366/1366 MiB. Neighbor decodes returning after
a selection change varied from two to four per control and four on every
candidate. No fifth-photo hits. The measured saving is in Fit storage.
Whole-window memory and the latency tail remain open.

With the console locked, repeat the ten-file sequence with the final row
splitter and `--offscreen` in two AB/BA pairs. Peak RSS was 1477/1478 →
1387/1375 MiB. All 40 zooms completed. The 18 inputs with a base on
each build had response maxima of 25.3 → 25.9 ms. Focus maxima were
995 → 1031 ms. The simulated callback cannot verify window presentation.

After unlock, run two five-photo window pairs with the final row
splitter. First focus took 358/331 → 345/331 ms. Sony focus took 933/933
→ 950/917 ms. Peak RSS varied with predecode hits. The last photo took
50/50 → 483/50 ms. In the 483 ms run the previous selection's 233 ms
neighbor conversion returned after the selection changed, with zero
output bytes. See the [follow-up comparison](#switching-during-jpeg-tile-conversion).

Two other layouts were discarded. With eight narrower strips Sony
focus medians increased from 917 to 967 ms in the five-file run.
Processing four strips from the outside of the first half required a
larger live filter allocation on all five big photos. In three ten-file
pairs the final Canon focus took 700/683/683 → 733/733/717 ms.

## Zoom during a cold RAW preview

On a folder selection with no thumbnail at entry, a thumbnail can arrive
while GPUI is still fitting the camera JPEG. The first explicit zoom can
start Full after drawing that thumbnail. Recheck zoom, view, selection,
fitted generation and free space first. Keep the old start time for an
ordinary selection. A ready predecode has its own existing path.

The camera preview must be stable, native, uncropped and unprocessed.
It must cover the reference, with both extents within 1% of the camera
dimensions. This tolerance allows small camera margins for scheduling.
Full still resolves the actual detail and checks the file revision.
Budget two four-byte surfaces at native size, one 4096-edge fitted frame
and three compressed input buffers against the free portion of 256 MiB.
The estimate does not bound process RSS or decoder scratch.

Use the same setup as the JPEG window run, with that four-strip change
in both builds. Run three fresh pairs in AB/BA/AB order for each sequence
with `--perf-zoom`. Only the first input lacked a drawable base. The first
trial estimated the native surfaces from the camera dimensions alone.
The first sequence was 1332, 1382, 1575 and the second 1382, 1332, 2428,
all CR2. Times are from input in ms.

| Sequence | First response | First focus and viewport | Second focus median | Peak RSS median MiB |
| --- | --- | --- | ---: | ---: |
| 1332 first | 191/202/170 → 167/169/185 | 341/335/303 → 284/269/302 | 283 → 300 | 558 → 598 |
| 1382 first | 179/162/151 → 179/169/137 | 429/378/385 → 329/319/337 | 183 → 183 | 567 → 562 |

All 36 selections completed Fit, focus and viewport. Neither initial
response nor memory improved consistently. Core now uses the larger
camera or reference extent on each axis. The screen was locked for the
following comparisons, so use simulated callbacks only.

Append `--offscreen` after `--perf-zoom` and pass CR2 files 1332, 1382,
1575, 1599, 1623, 1624, 1625, 2062, 2428, then NEF files 1531, 1532,
1533. Three pairs gave first focus and viewport of 392/331/311 →
207/248/266 ms. Each build had nine Full hits at input. Among the 33
inputs with a base, response P95 was 33.1 → 33.5 ms and focus P50/P95
was 151/314 → 184/298 ms. Peak RSS medians were 981 → 982 MiB and CPU
seconds 5.51 → 5.65. Three control and four candidate selections reached
Full without recording a stable Fit before advancing. No missing focus
or viewport callbacks.

Repeat two pairs after guarding against a neighbor arriving between draw
and callback, and rejecting an interim result from a replacement source
before waiting for its upgrade. First focus was 309/355 → 263/252 ms.
The 22 inputs with a base had focus medians of 151 ms on both versions
and response maxima of 33.4 → 33.5 ms. All sessions closed with no
outstanding leases. The evidence supports the earlier first focus on
these two CR2 inputs. A wider window comparison is still needed.

Run `cargo test --locked --workspace --features oxy-core/contracts --lib
--bin oxyviewer-gpui -- raw_zoom_ --include-ignored` with the two Canon
fixtures to cover cache invalidation, all 6000 × 4000 Full pixels, a late
neighbor, a same-path replacement in temporary storage and lease release.

After unlock, repeat the first three-photo CR2 sequence twice per build
in real windows. With the final budget and source checks, first response
took 209/174 → 171/128 ms, first focus 342/324 → 271/261 ms, and second
focus 300/300 → 267/283 ms. Peak RSS was 578/549 → 571/578 MiB. The four
inputs with a base per build responded within 16.7 ms. All twelve zooms
completed, including their fitted frames.

## Switching during JPEG tile conversion

Even after the native decode has finished, a change of selection can
discard a nearly complete set of BGRA tiles. A Nikon Z 6III JPEG with
16,845,870 compressed bytes then needs another Full decode. On a miss
with four recent fitted images, the spare 134,201,344 bytes cannot
accommodate both Fit and Full plus the encoded input for an early start.

For the nearest JPEG alone, expose the pending conversion to the next
loupe selection. Only the exact path can let it continue. Check each tile
and the final publication against the budget and generation. A grid
selection, another switch or cache reset cancels the conversion. The
producer still hashes outside the lock. A scheduling hint permits one
recheck on the first frame. Full never waits for these tiles. It still
validates the current projection, lease, byte digest and geometry before
consuming complete pixels. A running native decode has a separate
[single-consumer handoff](2026-12-29-grid-work.md#selecting-a-jpeg-during-neighbor-decode).

Use the five-photo JPEG window command above, comparing the combined
build through `bbef45f9` with the addition of the conversion change.
Use the same M1, isolated state, 60 Hz and AB/BA/AB alternation. All
three candidate conversions finished after the fourth selection ended,
returning 97,542,144 bytes apiece. All three had an explicit predecode
hit on selection five. The control hit once. Focus and viewport on
that last photo took 483/467/50 → 50/50/50 ms. The fitted callback was
absent on those four hits because the zoom ended after Full. The 12
inputs with a base on each version responded within 16.7 ms.

Process CPU seconds were 4.60/4.49/3.73 → 4.14/3.75/4.06. RSS medians
were 1350 → 1357 MiB. First focus was 373/329/341 → 316/305/330 ms.
Sony focus was 933/950/933 → 1100/950/933 ms. The outlier took 515 ms
to Fit, compared to 356–380 ms for the other five. In this sequence the
Sony precedes the conversion under test. No claim of a shorter overall
tail follows from the improvement on the fifth photo.

After adding the check for Full arriving ahead of the cache and reserving
space during Fit insertion, repeat three pairs with all ten files. The
same control used the final four-strip resize. Each side had 30 zooms
including three already at Full and three without a base. Times from
input in ms use nearest rank.

| Metric | Control | Finish the selected conversion |
| --- | ---: | ---: |
| Response P50 / P95, 27 with a base | 16.6 / 16.6 | 16.6 / 16.6 |
| First response, no base | 192 / 131 / 131 | 132 / 131 / 126 |
| First focus | 425 / 347 / 348 | 365 / 348 / 332 |
| Third focus, Sony | 950 / 917 / 967 | 933 / 917 / 950 |
| Fifth focus, Nikon | 483 / 483 / 516 | 50 / 50 / 50 |
| Last focus | 700 / 700 / 733 | 683 / 700 / 700 |
| All focus P50 / P95 / max | 425.2 / 950.0 / 966.6 | 316.6 / 933.4 / 950.0 |
| All viewport P50 / P95 / max | 425.9 / 950.0 / 966.7 | 316.7 / 933.4 / 950.1 |
| Process peak RSS MiB | 1358 / 1354 / 1330 | 1353 / 1365 / 1362 |
| Process CPU seconds | 8.28 / 8.15 / 8.07 | 7.65 / 7.67 / 7.69 |

The fifth photo had zero hits on the control and three on the candidate,
two from conversions ending after the switch. Only the three hits lacked
a separate fitted callback. All 60 reached focus, viewport and Full.
There were no dropped trace events, outstanding leases or reads. The
first control spent 411 ms reaching Fit. The other five took 257–272 ms.
This sequence supports keeping the handoff for the selected JPEG. It
does not establish lower peak process memory or a general hit rate.

## Focused checks for the camera changes

Use `tests/cameras/check.py --full --enforce-budgets --pinned` with the
first five JPEGs, 1332.CR2, 1382.CR2, DSC01419.HIF, DSC03385.HIF and
DSC04673.HIF. Before the final neighbor change all ten passed, with
no missing samples. ExifTool warned about CanonCustom2 data on 1382.CR2.
First metadata, thumbnail, preview and Full service maxima were 7.16,
135.46, 527.23 and 715.21 ms. The separate GPUI quality run included
the standalone Z 50 and reported no tile or scaling mismatches. Camera
service timings exclude user interaction.

The workspace run at this milestone passed 1,368 tests with 89 ignored.
The final neighbor change passed the full GPUI binary's 186 default
tests, the explicit Canon replacement check and the JPEG selection
checks. The two [focused Rust commands](../PERF_E2E.md#网格与胶片栏快速检查)
reuse the compiled workspace. The GPUI command covered all 109 default
GPUI tests selected by the two separate browse and zoom Rust filters.
The five WebView files covered HEIF canvas and progress, media leases,
RAW preview and Full predecode. All 54 tests passed in 1.62 seconds.

## Metal allocation at frame boundaries

With `OXY_GPUI_ATLAS=1`, sample the single Metal device after opening
the headless renderer. A frame records `currentAllocatedSize` alongside
the GPUI atlas lookup without creating textures. Multiple devices
leave the device sample absent. Production builds have no sampler.

M1, Release with quality checks, one fresh profile per row, simulated
60 Hz, zoom without pan, macOS `/usr/bin/time -l`. Alternate
nikon_z50.JPG and sony_a7r_v.JPG twice. For HIF use DSC00449.HIF then
DSC04673.HIF with `OXY_GPUI_HIF_SHARPEN` set to 0 or 1. These are
diagnostic observations. All three runs drained leases and reads.

| Sequence | Samples | Logical peak | Atlas peak | Metal peak | Logical at Metal peak | Atlas at Metal peak | Peak RSS | Peak footprint |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| JPEG | 113 | 337.7 | 127.1 | 128.5 | 186.9 | 127.1 | 1046.7 | 990.2 |
| HIF, sharpening off | 32 | 131.7 | 15.1 | 434.3 | 36.8 | 15.1 | 1234.2 | 1080.5 |
| HIF, sharpening on | 43 | 131.7 | 15.1 | 680.1 | 6.8 | 11.1 | 1341.7 | 1072.8 |

All sizes in MiB. Device allocation peaked on selection three for JPEG
and two for each HIF run. The atlas alone misses most of the device
allocation during HIF work. Samples cannot isolate the decoder from the
two temporary sharpening buffers, reveal device residency or bound
between-frame spikes. These views overlap on unified memory. Neither
summing them nor subtracting them from RSS gives a scratch budget.

## Another root before idle

After its last batch a background index used to hold the worker and the
migration lock while waiting for the foreground to go idle. The worker
now parks the scan with its original ID, releases the directory list
and serves runnable roots. A new root or cancellation interrupts the
foreground wait via its existing cancellation check. Final cleanup
still requires idle and rechecks registration and directory completion.
A successful migration cancels the old root and replaces the scans of
ancestors whose completion markers the transaction removed.

Use [the earlier Release driver](#starting-an-index-during-continuous-browsing)
with the same 36 real local JPEGs, split into two roots with nine photos
at the top level and nine in a child each. Register A after read 1 and B
after read 9 of 18 at 80 ms intervals. Compare Core from 8fd590ec with
deferred completion in order AB, BA, AB. No migration during timing.
Use fresh data and cache roots for every process. Times in ms from
driver start. In the idle check, register both immediately.

| Milestone | Original | Deferred cleanup |
| --- | --- | --- |
| First tree, browsing | 328, 318, 334 | 328, 330, 334 |
| Second tree, browsing | 1675, 1679, 1678 | 1012, 1019, 1018 |
| Committed assets at 1440 ms | 18 + waiting, each run | 18 + 18, each run |
| Both complete, browsing | 1679, 1685, 1684 | 1671, 1679, 1680 |
| Both complete, idle | 4, 5, 5 | 5, 5, 5 |
| Foreground reads P50 / P95 / max, 54 each | 8.07 / 14.36 / 16.86 | 7.20 / 11.71 / 14.03 |

Both completions reported 18 photos. No outstanding leases, shutdown
under 1 ms. This isolates progress after the last batch. It does not
bound waits behind a partially written directory or a slow device.
The focused scheduling and migration checks also exercise late file
arrival, explicit refresh, a missing completion marker, a migrated
child with two parked roots and single publication of each new result.

## Compressed input and RGB during neighbor conversion

The [earlier per-tile check](#losing-space-while-converting-a-neighbor)
caught a shortfall for the BGRA result. While the compressed input and
RGB source are still alive, a second JPEG neighbor also needs room for
those buffers. Repeat Core admission using the oriented dimensions and
encoded capacity before each conversion. The nearest neighbor keeps
its retained-pixel rule. A handoff directly to Full bypasses this step.

A temporary Release driver used the production tile loop and one copy
of each original decoded to RGB outside the timer. Start with room for
seven bytes per pixel plus the compressed capacity. Reduce available
space by 1 MiB after tile one. This leaves enough for all BGRA tiles.
Use the nearest rule to exercise the old four-byte check, then the
distant rule. Alternate AB, BA, AB. The timer includes dropping the
source and discarded partial work. Count completed tiles first.

| Input | Retained-only tiles | Distant tiles | Retained-only µs | Distant µs |
| --- | ---: | ---: | --- | --- |
| nikon_z50.JPG, 5568 × 3712 | 24 | 1 | 22279, 22307, 24828 | 1065, 705, 1084 |
| canon_eos_r6.JPG, 5472 × 3648 | 24 | 1 | 30428, 21541, 17029 | 763, 2052, 816 |

The regression uses a second thread to cache an opaque Fit during a
rotated conversion, then checks a smaller distant candidate and a
generation change. The driver deliberately creates this budget loss.
Its timings included concurrent build activity. It establishes avoided
conversions, without estimating how often the race happens in a window.

In a separate Release window check using [the three JPEGs](2026-12-29-grid-work.md#distant-jpeg-working-set),
both neighbors hit at 500 ms and neither hit at 80 ms. The last image
responded in 16.41 and 66.57 ms respectively, with focus and viewport
at 49.77 and 183.23 ms. Both windows drained leases and reads.

## A completed thumbnail before selection

When a new selection needs a fifth slot, check the four bounded reply
channels for one queued reply before asking Core to displace a live
read. Retire at most one completed request through the usual retry,
selection and hidden-file checks. The detached callback must still own
that channel to finish. No polling, duplicate notification or extra
slot. The regression starts with four pending requests and two replies.
Selecting an existing request leaves both intact. Reversing to the
missing item can now start it synchronously instead of cancelling the
farthest request and waiting for its callback. Three slots remain live.

A separate M1 Release check used 12 consecutive local JPEGs at 80 ms
and zoomed the last. Compare 8fd590ec and the combined diagnostic
build. Final focus in ms was 417/417/417/467/417/417 versus
450/450/500/450/450/417. In both builds the final thumbnail arrived
within 0.4 ms of zoom input and response was 16.5 ms. Time to fitted
pixels ranged over 288–335 versus 299–387 ms. Six additional runs with
the decision instrumented and alternated in one binary saw **zero**
eligible replies on this forward path. Focus was 416.5 ms in all six.
Every run made 12 thumbnail requests and drained leases and reads.
The between-build difference remains unexplained. Only the controlled
reversal test demonstrates the saved cancellation.

## Distant thumbnails before the first JPEG tile

Protect the interval between a drawable base and the first zoom tile
by withholding the speculative prefix. Selection, visible and nearby
requests can still run. Active calls keep their slots. The filter,
retry and directory cursors resume after the first tile or on leaving
zoom. Use the real loaded prefix for snapshot gaps. Leave a missing
base and other formats on the previous path, including
[the rejected HIF case](2026-12-29-heif-delivery.md#holding-distant-thumbnails-during-zoom).

On the local M1 SSD use GPUI Release without quality checks. Compare
one binary with the hold disabled and enabled, alternating AB, BA, AB,
one fresh profile per window. No OS cache flush. Replay `--perf-zoom`
at 0/50/150/500 ms in the following order, with preview and lease
tracing. Count starts first, then check response and focus independently.

```sh
c=tests/fixtures/cameras
OXY_PREVIEW_TRACE=1 OXY_PREVIEW_LEASE_TRACE=1 target/release/oxyviewer-gpui --perf-zoom \
  "$c/L0104435.JPG" "$c/DSCF0187.JPG" "$c/DSCF1025.JPG" "$c/DSC_0019.JPG" \
  "$c/DSC_0293.JPG" "$c/P1013828.JPG" "$c/canon_eos_1d_x_mark_iii.JPG" \
  "$c/canon_eos_2000d.JPG" "$c/canon_eos_200d.JPG" "$c/canon_eos_250d.JPG"
```

All three pairs moved all four Preload starts past the first
FirstTileMerged. Every run had ten thumbnail starts, nine bases at
input and one Full ready. All 60 operations finished. The first
selection always lacked a base. The hold can only start *after* its
first image arrives. Times in ms, nearest rank for percentiles.

| Metric | Original | Hold |
| --- | --- | --- |
| First response by run | 473, 397, 448 | 498, 415, 400 |
| First focus by run | 1107, 1014, 1081 | 1098, 1031, 1015 |
| Last focus by run | 317, 317, 300 | 317, 300, 300 |
| Response with base P50 / P95 / max | 16.6 / 16.6 / 16.6 | 16.6 / 16.6 / 16.6 |
| Focus with base P50 / P95 / max | 283.3 / 699.8 / 716.4 | 283.3 / 699.7 / 716.4 |
| All focus P50 / P95 / max | 300.0 / 1081.0 / 1106.8 | 283.3 / 1031.3 / 1098.3 |
| All viewport P50 / P95 / max | 300.0 / 1081.1 / 1106.8 | 283.4 / 1031.8 / 1098.3 |
| CPU seconds by run | 7.459, 7.115, 7.442 | 7.252, 7.358, 7.347 |

The result supports moving work, with no reduction in total starts.
Initial response and focus have too few observations to claim a gain.
With the trial switch removed the same order still started zero distant
reads before detail, then four. First response was 415 ms and focus
1065 ms. Last response was 16.62 ms and focus 299.94 ms. The three
[rapid checks](#a-completed-thumbnail-before-selection) on this final
build all reached focus in 416.5 ms. Zoom and rapid checks drained all
leases. No dropped events.

One separate 36-photo window reached all three cold viewports in
482/166/398 ms and finished warming in 1232 ms. Hot scroll P50/P95/max
was 16.67/16.69/16.70 ms, with zero repeat requests, errors or intervals
over 50 ms. The six-camera service check passed for the first three
JPEGs, Canon R6, Nikon Z50 and DSC01419.HIF. First and repeat preview
P95 were 408.46 and 5.30 ms, under the 800 and 150 ms service limits.
They exclude presentation. The GPUI quality run also passed.

## Memory pressure during a photo comparison

Apple M1, macOS, 60 Hz, local SSD. Each window opened an isolated profile.
A temporary quality Release replay sent warning on selection 2, critical
on 3 and normal on 6, before starting each selection. Controls used the
same executable without those signals. The OS cache was uncontrolled.
No system memory was exhausted. A separate dispatch test delivered all
three levels through an application-defined source. Another checked
cancellation of the real system subscription.

The first trial disabled even the nearest neighbor and restored normal on
5. After Nikon Z50, Canon R6, Z50, R6, the Nikon D3500 lost a 96,000,000
byte predecode. Its focus took 266.06 ms against 49.76 ms. Discarded.
Capping the nearest candidate at 128 MiB restored three out of three
hits. Keeping only the selected Fit could still discard the other
member of a comparison. The final policy keeps an existing pair if the
selected photo is one of the two most recent and the pair fits in half
of the 256 MiB pool. New Fits remain disabled under critical pressure.

Three pairs in alternating order used the same five photos followed by
Nikon Z6 III, Canon 250D and Canon 200D. The figures below come from
window callbacks. The response column excludes the first photo without
a base. Each session had two Full images ready before zoom.

| Session | First focus ms | Third focus ms | D3500 focus ms | Last focus ms | Response P95 ms |
|---|---:|---:|---:|---:|---:|
| Control 1 | 436.75 | 16.61 | 49.74 | 16.57 | 16.63 |
| Pressure 1 | 314.36 | 149.98 | 49.67 | 16.66 | 16.66 |
| Pressure 2 | 338.20 | 16.59 | 49.79 | 16.53 | 16.64 |
| Control 2 | 345.21 | 16.57 | 49.68 | 16.58 | 16.66 |
| Control 3 | 332.29 | 16.62 | 49.80 | 16.59 | 16.63 |
| Pressure 3 | 347.51 | 16.61 | 49.77 | 16.61 | 16.63 |

All six D3500 selections hit. Before selection 6, the recent cache held
67,117,056 bytes in each control and zero in each pressure run. In these
sessions only the first Fit was present at selection 3. All six reused
that image. One reuse still took 149.98 ms to reach focus. Starting
with the R6 in two additional pairs gave one D3500 miss per side
(366.39 ms control, 266.38 ms pressure). Both misses followed unfinished
neighbor work. The pressure run without any cached Fit on selection 3
needed 116.64 ms to focus there. These tails preclude a general latency
claim.

For a separate test of two populated Fits, use Fujifilm Instax Mini
LiPlay Plus, Canon PowerShot Zoom, the same two again, D3500 and Z6 III.
The first two images are below 4096 px. Two pairs in opposite orders
reused 4/4 returning Fits on each side. Both sides had the same
50,745,600 bytes of fitted copies and 96,000,000 bytes of neighbor pixels
when selecting D3500. All four hit. By selection 6 the pressure runs
had released both fitted copies. Both controls retained them. The
slowest response with a base was 16.64 ms in controls and 23.02 ms
at selection 2 under warning. Neither run delayed a comparison beyond
16.66 ms.

In a separate Z50, R6, DSC01419.HIF, 7M405992.HIF run both HIFs
delivered Apple ImageIO tiles. The first HIF removed 33,558,528 bytes
of recent JPEG pixels before the next selection. The event handler
itself never walked the cache. All runs drained UI and read leases.
The trial switches were removed. These are retained CPU byte counts.
The test cannot establish process memory savings or system recovery
latency. It leaves visible images, GPU textures and folder thumbnails
alone. A candidate above the critical cap can still miss.

A final ordinary Release check against `e49fb3bf` with no replay signals
used the eight JPEG order above. Both runs had 2/8 ready and hit on D3500
(49.83 and 49.84 ms to focus). With a base the response P95 was 16.62
and 16.67 ms. First focus was 440.42 and 359.23 ms. Last focus was 16.59
and 16.56 ms. Both stopped with zero UI and read leases.

## Directional predecode with real zoom input

The [earlier comparison](2026-12-28-browse-zoom.md#directional-predecode-experiments)
measured service delivery. Here each session ran the GPUI Release window
on the same M1, local SSD, 60 Hz display and a fresh profile. The OS
cache was uncontrolled. A single temporary build from `59d5fccc` ran
control/A/AB/ABC, then reverse order, then AB/control/ABC/A. The default
two positions, 256 MiB pool, thumbnail policy and foreground Full path
were unchanged. The tests issued Actual and Fit in the window. Times
below are application frame callbacks in ms.

A restricted new work after a successful Full to one forward position.
It withdrew unfinished speculation on Actual and skipped reversals.
JPEG uses the existing direct path because there is no independent
inexpensive Fit here. HEIF kept its matching artifact requirement.
AB protected the next foreground request with the existing Full
priority. From a second consecutive Actual it could continue one
neighbor. The recent cache already protects the last pair. C applied
only to an expensive HEIF miss while rapidly advancing without zoom.
It has no branch on JPEG, so the two columns using B also give a
repeatability check. Neither arm used a known last selection.

**JPEG zoom.** Each round opened Z50, R6, D3500, Z6 III, 250D, 200D,
D7500, D780, D6 and Z5 in that order. Requested input delays cycled
through 0, 50, 150 and 500 ms. Each arm had 30 zooms, 27 with a base.
Each triplet below is P50, P95 and maximum over its stated population.

| Arm | Full ready | Response with base | Focus | Viewport | Late conversions / handed off |
|---|---:|---:|---:|---:|---:|
| Control | 4/30 | 16.62 / 16.65 / 16.65 | 166.62 / 483.26 / 499.97 | 166.62 / 483.26 / 499.97 | 11 / 7 |
| A | 6/30 | 16.61 / 16.64 / 16.65 | 266.59 / 483.30 / 499.84 | 266.59 / 499.92 / 516.51 | 2 / 0 |
| AB | 5/30 | 16.62 / 16.67 / 16.67 | 199.97 / 433.31 / 499.95 | 216.63 / 433.31 / 499.95 | 9 / 6 |
| ABC | 3/30 | 16.61 / 16.64 / 16.64 | 249.99 / 483.25 / 499.99 | 249.99 / 483.25 / 499.99 | 10 / 3 |

| Arm | First response without a base | First focus | Last focus |
|---|---|---|---|
| Control | 142, 116, 129 | 342, 305, 363 | 417, 433, 417 |
| A | 134, 114, 141 | 340, 321, 341 | 400, 417, 417 |
| AB | 177, 131, 115 | 377, 347, 305 | 417, 400, 433 |
| ABC | 131, 134, 126 | 365, 318, 326 | 417, 417, 417 |

A cut superseded decode and conversion time from 1415 to 313 ms, but the
fifth focus went from 133/166/166 to 466/366/366 ms. AB and its repeat
had 1564 and 1395 ms of superseded work. They did not reliably cut
waste or maintain focus. Keep the original JPEG scheduling.

**Two-photo comparison.** Each arm repeated Z50, R6, Z50, R6 in three
separate sessions. All four arms reused 6/6 fitted previews on return.
None used a predecoded Full or joined an in-flight conversion on those
returns. All 150 ms returns had Full pending and all 500 ms returns
were ready. Returning focus ranged from 16.40 to 16.63 ms. At the ends
of this two-photo list the forward direction has no further candidate.

**Rapid HIF.** Each session selected the following ten HIF stems at a
requested 80 ms interval and zoomed the last one. The order was
`20240525_162308_IMG_0009`, `20241120-214155-cam0-000-000004-0`,
`7M405992`, `AJKL0637`, `AJKL0638`, `DSC01419`, `DSC03385`,
`DSC04673`, `DSCF7629`, `DSCF9627`. Only C could delay an uncached
native Full, after validation and before enqueue. Three consecutive
adjacent moves in the same direction, each under 120 ms, and no zoom
in those steps made it eligible. The deadline was selection time plus
80 ms. The worker could wake for a selection change or Actual without
holding any queue lock. The governor did not see the replay length.
A and AB do not otherwise change this path because no neighbor can
start on the skipped photos.

| Arm | Native attempts | CPU seconds | Last focus after immediate zoom | Last viewport |
|---|---|---|---|---|
| Control | 8, 5, 8 | 3.96, 4.79, 3.95 | 250, 233, 183 | 250, 233, 183 |
| A | 9, 9, 8 | 2.09, 1.95, 3.71 | 150, 183, 200 | 150, 183, 200 |
| AB | 5, 8, 8 | 4.85, 1.92, 3.69 | 283, 133, 183 | 283, 150, 183 |
| ABC | 4, 4, 5 | 1.49, 3.23, 1.51 | 150, 133, 150 | 150, 133, 150 |

All twelve sessions had a base, Full pending and response within 16.59 ms.
In the three C runs, 13 of 15 waits saw a superseding selection. The last
Actual always reached the viewer before that selection could wait. This
alone cannot test the cost of stopping on an image before zooming.

To test that case the replay issued the final Actual at 50 and 150 ms
in AB/ABC, ABC/AB, AB/ABC order. These are all observations, in ms.
The viewport and focus coincided. Every response was within 16.64 ms.

| Requested | Arm | Actual input | Full ready | Last focus | Native attempts |
|---:|---|---|---:|---|---|
| 50 | AB | 50, 67, 50 | 0/3 | 117, 183, 133 | 8, 5, 8 |
| 50 | ABC | 50, 67, 67 | 0/3 | 150, 150, 133 | 3, 3, 4 |
| 150 | AB | 167, 167, 150 | 1/3 | 117, 17, 17 | 10, 9, 8 |
| 150 | ABC | 150, 167, 150 | 0/3 | 83, 67, 83 | 3, 4, 4 |

At 50 ms, Actual woke all three waits after 49–66 ms. At 150 ms the
timed waits actually lasted 89–90 ms, beyond the requested deadline.
The last focus lost three to four frames in two pairs. Reject C even
though it cut native starts. All 48 windows stopped with zero UI and
read leases. No failures, missing final frames or dropped trace rows.
The policy and timer were removed. These comparisons settle the
tested JPEG and HEIF variants only. They did not introduce a separate
RAW camera preview producer or validate a different host.

## Grid loading and folder retirement

Use the [scroll replay](../PERF_E2E.md#复算滚动速度与折返) with both
`OXY_GPUI_SCROLL_TRACE=1` and `OXY_GPUI_JUMP=1` in a real window.
The same callbacks that drive the jumps now record loading through
the callback that starts the warm sweep. The first timestamp includes
startup. It supplies no interval by itself. Times for accepted thumbnail
replies include retention, scheduling and notification or summary wakeup
on the UI thread. They exclude the wait for the receiver, unrelated
callbacks, drawing and GPU work. Capturing stops at warmup. The report
prints after the existing 100 hot intervals.

Release on the M1 at 60 Hz, local SSD, fresh profiles and uncontrolled
OS cache. One run per folder. The PNG folder was directory 2 in the
generated folder-switch fixture.

| Population | First callback ms | Loading gaps ms | Warm at ms | Hot P50 / P95 / max ms |
|---|---:|---|---:|---|
| 36 camera JPEGs | 157.63 | 65 gaps, P50 16.666, P95 16.686, max 23.587 | 1240.88 | 16.67 / 16.68 / 16.69 |
| 96 PNGs | 133.85 | 16.726, 16.587, 23.681, 9.645 | 200.49 | 16.67 / 16.69 / 16.74 |

All 36 and 96 replies were observed. JPEG had at most three replies in
a bucket, 28 µs for one reply and 44 µs cumulative. PNG had 35 replies
and 256 µs cumulative before the first callback, with a longest single
reply of 49 µs across the run. The longest intervals had one reply
taking 24 µs and ten totaling 46 µs respectively. Neither run had a
gap above two frames, duplicate requests on the warm sweep, errors or
final leases. There is no evidence here for delaying ordinary replies.
The short PNG run tests a burst of results. It does not demonstrate a
full directory of disk cache hits.

The [short switch replay](#a-short-folder-switch-check) used the same
build. Capture weak references immediately before the successful
directory replacement. Start timing only after capture. Across 20
switches, 1,117 old thumbnails were present when opening started.
Four switches received another eight in total before replacement.
All 1,125 were checked. Synchronous clear P50/P95/max was 38/104/123 µs,
and first thumbnail time was 26.95/41.07/42.65 ms. The peak count of
old drawables with a strong reference after clearing was zero, as was
the count at each checkpoint. Pixel and path checks passed. UI and read
leases drained. The switch timings are offscreen and do not measure
display latency or physical GPU releases.

### Disk hits after a fresh process

A separate temporary Release build reused a new isolated profile for four
successive processes on the same 36 real JPEGs. Each process opened a new
window. A worker count of results with backend `cached artifact` verified
disk reuse independently of the per-window retained images. The first
process saw 0/36 hits, the next three each saw 36/36. OS cache state was
uncontrolled. This compares cache conditions with identical code.

| Process | First callback ms | Warm ms | Loading callback intervals ms | Max replies / bucket | Max single / total reply work µs | Hot P95 / max ms |
|---|---:|---:|---|---:|---:|---:|
| Empty | 134.40 | 1184.38 | 63 intervals, P50 16.668, P95 16.714, max 20.490 | 3 | 38 / 56 | 16.69 / 16.70 |
| Disk 1 | 146.95 | 213.57 | 16.526, 16.692, 23.347, 10.058 | 22 | 85 / 250 | 16.69 / 16.71 |
| Disk 2 | 142.60 | 209.27 | 16.742, 16.594, 25.296, 8.030 | 24 | 48 / 145 | 16.69 / 16.96 |
| Disk 3 | 148.49 | 215.02 | 16.509, 23.733, 9.611, 16.672 | 23 | 59 / 179 | 16.69 / 21.43 |

The longest loading interval in each disk run contained zero thumbnail
replies. All four sweeps made zero repeat requests, retained 36 images
and finished without errors or outstanding leases. The checks for keeping
the selected texture and viewport on deletion and restoring one photo
without undoing other deletions or filters also passed. The profile override
and backend counter were removed. The released scroll probe still uses a
fresh temporary profile every time.

### Main thread CPU between callbacks

Repeat with three independent profile pairs. Launch the empty profile
first and reopen it in a second process. The same backend counts were
0/36 and 36/36 in each pair. A temporary macOS probe sampled
`clock_gettime_nsec_np(CLOCK_THREAD_CPUTIME_ID)` at construction and on
the existing scroll callbacks. Verify that every sample used the initial
thread. The table lists ms from those callbacks. CPU includes all work
on that thread in the interval. Startup ends at the first callback.
Each warm sweep covers exactly 100 intervals.

| Profile | Startup wall / CPU | Loading intervals | Longest loading gap / CPU in that gap | Max CPU while loading | Max CPU on hot sweep |
|---|---:|---:|---:|---:|---:|
| 1 empty | 156.83 / 85.31 | 66 | 26.13 / 2.61 | 3.73 | 4.93 |
| 1 disk | 163.21 / 87.98 | 4 | 24.18 / 3.20 | 5.11 | 5.35 |
| 2 empty | 145.69 / 74.77 | 64 | 25.15 / 2.43 | 3.38 | 6.64 |
| 2 disk | 146.52 / 79.77 | 6 | 25.85 / 4.24 | 4.24 | 6.10 |
| 3 empty | 163.69 / 82.01 | 63 | 26.00 / 2.57 | 3.88 | 5.41 |
| 3 disk | 148.30 / 76.57 | 4 | 23.69 / 3.96 | 4.83 | 4.79 |

The longest hot interval took 19.40 ms with 2.22 ms of main thread CPU.
All six windows retained 36 images, made no repeat requests, reported
zero errors and stopped with no leases. Callback spacing alone cannot
attribute time spent waiting to GPU, other threads or the window system.
These totals do not identify the duration of an individual framework
task. No thread clock or persistent profile override remains in the app.

## Holding distant thumbnails during RAW zoom

The [single reader trial](#a-single-reader-during-explicit-raw-zoom)
changed concurrency. These two separate trials withheld only the
directory warm cursor, keeping all four slots, visible requests,
nearby requests and running jobs. Keep the original RAW policy after
both trials.

Use M1 Release offscreen with local APFS, warm OS cache, a fresh
profile per process, both preview traces, atlas sampling and the
0/50/150/500 ms cycle. Each trial toggled one decision inside one
temporary quality build based on `16f382b9` with the pending
[cache retirement fix](2026-12-29-gpui-pressure.md#releasing-hidden-photos-after-successful-removal).
No files were removed during these runs. The first set uses the
[ten RAWs starting at 2043.ARW](2026-12-29-gpui-fit-input.md#centered-detail-during-a-raw-upgrade).
The second starts at 1332.CR2 and continues with 1382.CR2, 1531.NEF
through 1534.NEF, then 1575, 1599, 1623 and 1624.CR2.

A is unchanged. B waits for a visible zoom tile after any drawable
base in trial 1, or only after a fitted photo in trial 2. Use AB, BA,
AB for the first set in trial 1 and BA, AB, BA for the second set.
Reverse both orders in trial 2. Repeat the second set with reversed
order after its slow ninth photo. All 30 processes drained their
leases and reads with no trace drops. A disk space guard stopped the
driver between pairs in trial 2. Resume from the next unused pair.

| Trial and first file | A / B response P95 with base, ms | A viewport P50 / P95 / max, ms | B viewport P50 / P95 / max, ms | Ready per arm |
| --- | ---: | ---: | ---: | ---: |
| 1, ARW | 32.46 / 31.54 | 211.45 / 1203.68 / 1210.47 | 210.69 / 1162.85 / 1176.36 | 3/30 |
| 1, CR2 | 26.47 / 25.71 | 139.75 / 318.70 / 338.27 | 165.71 / 339.38 / 352.83 | 6/30 |
| 2, ARW | 33.64 / 24.56 | 290.06 / 1171.89 / 1214.95 | 220.05 / 1158.85 / 1194.09 | 3/30 |
| 2, CR2 | 24.09 / 25.67 | 137.96 / 320.48 / 323.89 | 150.55 / 336.70 / 340.57 | 6/30 |
| 2, CR2 repeat | 25.81 / 25.01 | 135.38 / 338.35 / 350.40 | 149.01 / 339.22 / 353.57 | 6/30 |

Both trials moved all four distant starts past the first detail on
2043.ARW. They still finished before leaving. In trial 1 the first
viewport took 1204, 1210, 1185 ms in A and 1176, 1163, 1157 ms in B.
With 1332.CR2 instead, some held calls continued into the second
selection in all three B runs. The overall viewport median rose 26 ms.

In trial 2 the first ARW viewport took 1215, 1172, 1162 ms in A and
1159, 1194, 1157 ms in B. A had a 238.63 ms response on photo nine.
In all twelve CR2 sessions all four distant requests were already
submitted before Fit arrived. The viewport median was still higher in
both B groups. These records cannot attribute that difference to the
hold. The trial reduced overlap for the first ARW with no consistent
latency benefit across the sets. Remove the trial code.
