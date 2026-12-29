# GPUI delivery and cancellation

## Returning during automatic tag warming

Two isolated Core reproductions at `b55b3b2b` failed before the fix.
With the worker between photos of A, visiting B and immediately
requesting A again left no pending work. A worker that had observed
cancellation could mark a partial pass complete. The queue regression
now checks uninterrupted repeats, replacement, return and a different
revision at the same path.

For the second case hold a real worker behind a foreground read. Give
B a single JPEG with one embedded keyword and request the previously
completed A before lifting the guard. The old worker still imported
one keyword from B. The new worker exits with zero imports and keeps
the completed revision of A. Cancellation and the completion check
use the same queue lock. Reads and commits stay outside it.

Both cases exercise Core's replacement API directly. Hosts that
explicitly stop warming between visits can avoid these interleavings.
These tests establish which work runs. They do not measure how often
the race occurred during interactive browsing.

```sh
cargo test --locked --workspace --features oxy-core/contracts --lib -- \
  returning_to_an_interrupted_warm returning_to_a_completed_warm
```

## Matching cached branches during a tag scan

The manual scan already builds a set of direct children from stored
snapshots and index rows. Remove listed children from this set in one
pass and stop at an empty set. This avoids a linear search through the
listing for every cached branch. Processing a remaining candidate still
requires the independent-root, missing-path and transaction checks.

An optimized standalone Rust driver on the same M1 timed the two loops
with 10,000 synthetic children under one root in reverse listing order.
All were present in the prebuilt candidate set. Clone it outside the
timer, use a fixed hasher and the same atomic cancellation check, then
alternate AB, BA and AB. Both paths returned zero candidates. Elapsed
times in µs were 1,538,668 → 520, 1,472,666 → 577 and 1,489,784 → 527.
This includes destroying the set. It excludes enumeration, SQLite, file
I/O, metadata work and the rest of the scan.

The two `browse::snapshots::tests::tag_scan_` tests use an isolated
database. They cover a listed child removed after enumeration, a
reappearing branch, a similarly named missing branch, nested snapshots,
an offline independent root, early exit and cancellation.

## An interim RAW neighbor

GPUI previously forgot the neighbor subscription on the first reply.
An embedded interim reply still owns a place in the Core Full queue.
The worker can continue to develop sensor detail under that ID after
the temporary resource has been released. Keep the existing ID until
the selection or its prefetch settings change. A concurrent reset must
never be undone by a late reply.

With the local 2043.ARW and a fresh profile, a cache-only lookup missed.
The ordinary GPUI neighbor lookup produced a 1616 × 1080 interim image.
A second request joined the active upgrade. Changing the grid selection
without changing the Full epoch reduced its subscriber count from two
to one. The remaining request received a satisfied 7952 × 5304 sensor
image at the original revision. The isolated debug check took 1.27 s.
The fast reset test also covers cancellation before admission and a
separate ID for the same path. Neither result proves a native call can
be interrupted or a sensor slot reused before that call returns.

```sh
cargo test --locked --workspace --features oxy-core/contracts --lib --bin oxyviewer-gpui -- \
  switching_after_raw_neighbor_interim --ignored --test-threads=1
```

## Leases during a RAW upgrade

A final mixed-format window comparison stopped on the first frame of
the baseline after the display locked. Terminated the test viewer. No
window sample was obtained. Offscreen Release replay on the same M1
and local SSD found two unclaimed UI leases at shutdown. These are
five-second publication grace periods. The test checks immediately
after Core shuts down, without waiting for expiration.

Use a fresh isolated profile per case. Compare `559f8143` with
`979ba15e` using the same quality-check build options. The first case
uses 2043.ARW. The second prepends nikon_z50.JPG. The last appends
DSC01419.HIF and 7M405992.HIF to the second. Counts are per process.

| Input | Registrations before → after | Grace refreshes | UI leases at exit | Read leases at exit |
| --- | ---: | ---: | ---: | ---: |
| ARW | 4 → 3 | 0 → 0 | 1 → 0 | 0 → 0 |
| JPEG, ARW | 8 → 7 | 3 → 1 | 2 → 0 | 0 → 0 |
| JPEG, ARW, two HIFs | 10 → 9 | 3 → 1 | 2 → 0 | 0 → 0 |

The short reproduction uses the Release binary built with
`oxyviewer-gpui/quality-check`. Check for two completed selections,
zero leases and reads, and a complete trace.

```sh
OXY_PREVIEW_TRACE=1 OXY_PREVIEW_LEASE_TRACE=1 \
  target/release/oxyviewer-gpui --perf-zoom --offscreen \
  tests/fixtures/cameras/nikon_z50.JPG tests/fixtures/cameras/2043.ARW
```

The second selection still reused the released neighbor address for a
real Preview handoff. Previously, Full admission extended it twice more
while probing an interim projection. The upgrade also registered a
second copy of an insufficient embedded JPEG without returning it.
Check Full eligibility before renewing the descriptor or registering a
file. A read pin alone cannot justify replaying the address. The RAW
planner still accepts a large enough camera JPEG and keeps the offline
preview cache. The initial change also skipped managed Preview
restoration. Its existing regression failed, so restrict the projection
change to Full. The shared-subscriber test above now checks both lease
counts and went from 2/0 to 0/0.

Also replayed DSC00529.ARW, 1332.CR2, 1382.CR2, 1531.NEF and 2043.ARW
in order. Four embedded Full deliveries and one developed Full completed.
Both the HIF-only pair and a 36-JPEG grid drained. Across six final
processes, 14 photo selections and 36 grid entries completed with zero
leases, no dropped trace rows and the original three-second shutdown
limit. Some replays overlapped compilation. Use them for delivery and
ownership only.

The GPUI quality run captured 136 images and passed its 15 fixed
baseline comparisons. For separate camera checks use `check.py --full
--system-raw --pinned 2043.ARW 1531.NEF`. Both previews met the 800/150 ms
first/repeat budgets. The 5568 × 3712 NEF passed. The ARW failed the
strict camera reference on both builds. Full channel errors were
3.06/3.11/4.95 against a maximum of 3. System Full and Metal errors
stayed below 0.86 and 0.63. Dimensions and reference errors matched
exactly. Keep this failure separate from the lease fix.

## Following a selection through Core

The [offline report](../PERF_E2E.md#选择后立即放大) now follows each
selection through GPUI and Core. It uses one process clock. The output
omits paths, resource addresses and request IDs. Producer numbers
are local to the process. A hit can return a different descriptor.

Compared every existing field with the parser at `a308ab51`. Read
each file independently. The 26 complete window runs came from
the loupe notification, JPEG reservation and volume trials. The five
offscreen runs came from the final [lease checks](#leases-during-a-raw-upgrade).
The locked window, failed exits and grid runs were excluded. This checks
event attribution across several experiments. Do not pool their latency.

| Observed event | Window | Offscreen |
| --- | ---: | ---: |
| Selection, input, first merged tile, focus and Full merge | 232 | 14 |
| Ordinary Full with a final release | 220 | 10 |
| Base and Full referencing the same job | 220 | 2 |
| Full with two distinct observed resource addresses | 0 | 4 |
| HEIF session | 12 | 4 |

All pre-existing fields matched. For all 246 selections, subtracting
input from focus in the trace matched the probe's focus duration within
1 ms. Processing the 31 loaded logs took about 45 ms on the M1.
No viewer launch was needed. In the four-photo offscreen run the
second Full had releases 7,309 and 929,716 µs after its request.
It occupied the worker for 923,704 µs. The first media call returned
in 1,106 µs, before sensor development finished. Its decode timestamp
was absent. The later decoder start remains unknown for old traces.

In a fresh two-photo replay, reading the same token again at worker
exit still gave no decode timestamp. Core Image and ImageIO can render
a RAW directly to JPEG without using the ordinary pixel adapter. Mark
entry to these two native calls. After an interim, append the job's
first decode time to the existing worker end record. This uses no
extra trace rows. Ignore it if the first media call already decoded.

Replayed the JPEG and 2043.ARW in a fresh offscreen Release process.
The selected worker reported the interim at 394,560 µs and first
decode at 397,559 µs. Both reports gave a 2,999 µs interval. The
cancelled neighbor recorded no decode. The final image was 7952 × 5304,
with both lease counts zero at exit. Compilation was running during
this check. The separate 2247.ARW test fell back to LibRaw inside the
sandbox. With native Metal access it confirmed Core Image, source
before decode and 4:4:4 sampling. All 11 targeted tests passed there.

## Grid notifications

Use one instrumented Release executable on an M1 Mac at 60 Hz, local
SSD, default window, fresh app state and uncontrolled OS caches. The
control already coalesced image delivery. The other branch extended
that gate to metadata, progress and inspector summaries. Count only
calls to notify from those delivery paths, plus viewer renders. All
state updates run as before. Counters and the branch switch were removed.

Three AB, BA, AB pairs ran `--perf-scroll` with `OXY_GPUI_JUMP=1` and
`OXY_GPUI_SCROLL_TRACE=1` over the same 36 real JPEGs. Notifications
were 69/69/68 → 35/32/29. Viewer renders were 157/145/146 → 146/144/141.
Longest loading intervals in ms were 21.18/21.22/20.02 → 20.50/20.52/20.48.
Hot intervals had P50 16.67, P95 16.69 and max 16.70 ms in every window.
Every run retained 36, with no repeat requests, errors or remaining leases.
Keep the grid change for fewer redundant notifications. These runs show
no measurable frame rate gain.

### Rejected extension to the loupe

Five alternating pairs of ten real JPEGs used the same executable and
the 0/50/150/500 ms input cycle. Order was Nikon Z50, Canon R6, D3500,
Z6 III, 250D, 200D, 77D, D7500, 6D Mark II and D850. The first three
pairs had similar focus P50 and P95. A slow ninth selection and small
eighth-selection differences prompted two more pairs.

| Measure across five launches | Control | Extended gate |
| --- | --- | --- |
| Delivery notifications | 79/77/78/76/76 | 43/45/46/47/49 |
| Response with base, 45 inputs, P50 / P95 ms | 16.62 / 16.65 | 16.62 / 16.64 |
| Without base, five inputs, median / max ms | 122.37 / 143.85 | 126.29 / 126.79 |
| Focus and viewport, 50 inputs, P50 / P95 / max ms | 150.00 / 733.23 / 749.89 | 166.62 / 733.21 / 799.83 |
| Full ready at input | 4/50 | 4/50 |
| Fifth focus after immediate zoom, ms | 150/166/150/166/133 | 133/133/133/367/367 |

The fifth selection missed the in-flight JPEG handoff in both extra
candidate runs. The sixth also took 250 and 233 ms there. All 100
selections completed and all ten exits drained. The change in handoff
frequency could be timing noise. Keep the independent loupe metadata
notifications and the existing image gate. A quality-check regression
observes the selected projection and the separate management inbox
before a render, the next progress wake and the return to the loupe.

## Releasing a hidden Fit texture

The native loupe can keep a fitted image for its navigator after Full
has covered the whole photo. Under critical macOS memory pressure,
release the hidden large atlas mapping on a normal draw. Keep the CPU
image, visible tiles and their leases. Only try once per selected image.
A busy cache skips this draw. A stationary window waits for its next draw.

Use the local Nikon Z50 JPEG at Actual, wait for Fit and Full, inject
the same critical signal in both branches, then alternate Fit and
Actual on the same selection. The temporary driver switched only
texture retirement. This simulated the signal with normal system load.
The same Apple M1, macOS and fresh GPUI Release profiles were used.

| Headless Metal measurement in bytes | Control | Retire |
| --- | ---: | ---: |
| First Fit, selected preview texture | 45,613,056 | 0 |
| First Fit, all mapped images | 129,007,616 | 83,394,560 |
| First Fit, device allocation | 132,923,392 | 87,310,336 |
| Rezoom and next Fit, selected preview texture | 45,613,056 | 45,613,056 |

The 24 full tiles stayed mapped during Fit. Logical photo and tile bytes
remained 44,744,704 and 82,673,664. The navigator uploaded the large
texture once on rezoom. This releases 43.5 MiB while hidden. It does
not lower the allocation peak. An initial crop missed the photo and
was discarded. The full 2080 × 1280 readbacks matched byte for byte
at all 13 checkpoints, covering both scales and the navigator.

Time the real 60 Hz window separately with no readback, four AB/BA
pairs, nine rezooms per window. First rezoom callbacks in µs were
16,635/16,665/16,658/16,676 → 16,651/16,710/16,655/16,641.
The next eight per window spanned 16,654–16,712 → 16,628–16,714 µs.
Every window drained both lease counts. This measures callbacks on
one photo. Real low-memory latency and scanout remain unmeasured.

## Where reads and queueing occur

With both preview trace flags set, distinguish ordinary producer starts
by their source volume from actual registered file copies by their
backing volume. Use only the device or volume component of the
observation already available to the worker, grouped with a randomized
per-process key. Never carry the identifier across processes or infer
storage technology from it. Read intervals start after reservation and
end before final validation. A completed copy may still fail validation.
The offline report counts repeated uses of one read lease separately.

On the M1 SSD, the first six JPEGs from the notification check produced
12 ordinary starts with a 38 µs median and 64 µs maximum wait. Seven
mapped copies delivered 79,116,314 bytes at median 1,201 µs. Five stream
copies delivered 53,294,633 bytes at median 1,265 µs. There were no
failed or interrupted copies.

For a paired volume check, use the same three camera HIF files on SMB
and as temporary local copies. Alternate SSD/SMB, SMB/SSD with fresh
profiles, default window and `--perf-zoom`. Keep network and OS caches.
Each launch saw three ordinary queue starts and two file-backed reads
totaling 130,900 bytes. The two SMB runs correctly placed the copies on
a different volume from the original file. The HEIF decoder handles
its own input. These observed file copies cannot measure its I/O.

| Source | Maximum ordinary wait µs | Maximum registered copy µs | Response without base ms | Max with base ms | Slowest focus and viewport ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| SSD first | 270 | 61 | 134.62 | 16.61 | 501.30 |
| SMB first | 36 | 116 | 143.76 | 16.64 | 493.71 |
| SMB second | 39 | 40 | 178.42 | 16.67 | 545.09 |
| SSD second | 736 | 118 | 135.76 | 16.62 | 485.76 |

None of the 12 HIF zooms had Full ready at input. Across all five
windows, zero dropped rows, unmatched ends, pending producers at the
final snapshot or outstanding UI/read leases. Maximum overlap of
queue intervals for producers that started was one. These short
replays do not support lowering background concurrency.

A separate Release driver registered the same three files directly
on both volumes. For each file and path, make four complete copies
and four cancellations at the first MiB. Alternate the first volume
between files. All complete buffers for the same file matched.
Each table cell covers 12 complete copies totaling 151,748,608 bytes
and excludes 12 cancellations. No read pin or reservation remained.

| Source | Stream median / max µs | Mapped median / max µs |
| --- | ---: | ---: |
| SSD | 2,180 / 5,312 | 797 / 2,692 |
| SMB | 6,783 / 13,017 | 506 / 9,786 |

These are elapsed copy times under uncontrolled OS caching. They do
not establish physical drive throughput. Removable storage is untested.

## Rejected reservation before JPEG decode

The [notification trial](#rejected-extension-to-the-loupe) exposed a
missed handoff on the way to the fifth selection. Try preserving the
nearest original JPEG earlier, while native decode is still running.
Reserve the existing conversion slot before decode and let an immediate
selection of that path keep it within the existing byte limit. Selection
still requires a full byte and identity check to join a decode.

Use a single temporary quality-check Release build after `6ad96c68`,
including the volume trace. Alternate the two policies in six pairs
of fresh windows with the same ten JPEGs, view and input delays.
After the first three pairs, focus median improved but photo three
missed the handoff twice. Repeat in reversed order.

| Application proxy, ms | Control | Earlier reservation |
| --- | ---: | ---: |
| Full ready at zoom | 3/60 | 10/60 |
| Response with a base, 54, P50 / P95 | 16.61 / 16.65 | 16.61 / 16.64 |
| First response without a base, 6, median / max | 122 / 130.59 | 127.28 / 132.50 |
| Focus and viewport, 60, P50 / P95 / max | 150 / 733.22 / 749.83 | 149.76 / 749.77 / 766.30 |
| Third focus | 67/67/83/233/67/67 | 233/233/67/50/233/50 |
| Seventh focus | 167/167/167/166/167/167 | 33/33/33/50/33/167 |
| Ninth focus | 717/750/733/733/733/750 | 766/733/750/750/766/750 |

The seventh selection often consumed completed tiles. The third
selection sometimes arrived before neighbor decode had even started.
The fifth selection joined or hit in all twelve runs, so these pairs
do not establish a repair for that earlier miss. All 120 selections
finished and the windows drained. Keep the original timing of the
reservation. The trial switch and counters are absent from production.

## Cancelled file reads

With preview and lease tracing enabled, a cancelled `file_read` now
reports `copied_bytes` alongside the requested `bytes`. Both mapped and
stream paths use the existing cancellation checkpoints, including the
last short block. Cancellation before the copy begins emits no file
attempt. Completed and failed rows keep their previous format.

One additional pair repeated the [first-block pressure experiment](2026-12-29-gpui-pressure.md#pressure-during-a-neighbor-read)
with the new trace. The old guard completed a 24,226,941-byte stream
copy in 4,675 µs. With the new guard the same length was reserved, but
the read stopped after 1,048,576 bytes in 842 µs. The three completed
mapped reads totalled 29,337,335 bytes on each side. Both sessions
drained without dropped events. These are logical copies, independent
of OS page residency, read-ahead and native decoder traffic.

Run `node tests/perf/preview-work.mjs <log>` to see `storage.volumes`.
For each volume and mode, successful bytes and times exclude cancelled
attempts. The report omits `cancelledBytes` if there were no cancellations
or any cancellation omitted the field. A known zero remains zero.
The reader rejects a copied count above the requested length, duplicate
fields and unsafe integers. Replaying six window traces, six offscreen
zoom traces and six older pressure traces gave byte-identical summaries
with both the previous and current readers.

## Waking a superseded JPEG consumer

Selected Full may already be waiting for a validated neighbor when
another photo wins. Retain a weak reference to the producer, the
request ID and the selection generation. On a new selection or a clear,
withdraw the matching claim outside the cache lock. Dropping the sender
wakes the waiting Full worker. Turning off prefetch still preserves the
current consumer. A claim cannot survive a change during byte validation
or reopen a finished producer. Keep the 10 ms fallback for shutdown.

On 30 December, hold a synthetic JPEG producer alive after the real
GPUI handoff registers a waiter. Wait 1 ms and select another photo,
clear the cache or disable prefetch and then select. Time from the
selection or clear to the waiting thread returning. Use two saved debug
test binaries on the M1. Run AB, BA, AB with nine operations per action
and process. Each row is 27 observations per arm, in microseconds.

| Action | Before P50 / P95 / max | After P50 / P95 / max |
| --- | --- | --- |
| Select | 13509 / 13825 / 14143 | 8 / 51 / 103 |
| Clear | 13496 / 13529 / 13551 | 7 / 33 / 41 |
| Select after prefetch off | 13439 / 13542 / 13805 | 5 / 22 / 22 |

Scheduling can extend a timed wait. These results measure release of
the single selected worker while the producer remains blocked. They
do not time native decode or display. The permanent tests use channel
ownership and selection checks without timing thresholds. On the old
build the producer retained the waiter after a selection change. The
new tests also exercise a late cancellation with the same request ID
and a later selection generation.

## Timing the consumer of a live JPEG

The [zoom report](../PERF_E2E.md#选择后立即放大) pairs the two existing
markers within each process. In the consumer's timeline, `handedOffFrom`
records the original selection, rank and the producer's full elapsed
decode time. A missing marker leaves the field absent. Do not add that
duration to the selected worker's bytes-to-pixels interval. For example,
selection 2 of the second [loaded replay](2026-12-29-browse-admission.md#zoom-with-an-index-and-a-tag-scan)
waited 391.124 ms within selection 1's 478,611 µs decode at rank zero.

Reprocess 90 prior window zooms, 90 offscreen zooms and both arms of
the loaded replay, 90 each. The 4, 7, 4 and 7 confirmed transfers all
matched their session counts. Removing this one optional field gave
identical reports. The tests include a nonadjacent transfer, consumer
first, missing markers in separate sessions and duplicate senders.
