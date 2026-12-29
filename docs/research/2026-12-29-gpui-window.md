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
