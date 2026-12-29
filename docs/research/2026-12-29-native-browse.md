# Native browsing under foreground load

These are targeted comparisons on the same Apple silicon Mac. The
baseline is `6bfd8e5b`. Each run starts a new process with its own
data and cache directories. OS caches remain warm. All times are in
milliseconds unless otherwise specified. Small sets show the individual
observations. They cannot establish the full release matrix.

## A root arriving between index commits

The [earlier idle check](2026-12-29-gpui-window.md#another-root-before-idle)
covered a root that had finished writing. A different delay occurred
while the first root still had a partially written listing. Each busy
turn committed a slice, skipped the inline discovery check and put the
same writer ahead of the new root.

Give one pending root a discovery turn after a buffered write, then
resume asset work even if discovery failed or was cancelled. Both the
inline and separate paths count runnable plans. Allow one discovery
beyond the two listing slots. Scans parked for final cleanup keep their
IDs without blocking discovery. The foreground gate, two-listing limit,
commit boundaries and idle FIFO remain in force.

Use the Release Core libraries linked for GPUI. Start 36 distinct local
JPEG Full requests 80 ms apart. Resolve, materialize and release each.
Register A after read 1. To exercise directory scale, make 1,025 names
in A using links to a private copy of one photo. B has a different
photo. After read 5, sample index progress on each read until observing
the first committed assets, then add B. Capture both directory events
and final counts. Run AB, BA, AB.

| Observation | Baseline | With discovery turn |
| --- | --- | --- |
| Assets seen in A at registration of B | 163, 161, 167 | 256, 172, 162 |
| Registration of B to its tree event | 1909, 2022, 1984 | 559, 562, 622 |
| Start to both indexes complete | 3116, 3125, 3113 | 3116, 3116, 3115 |
| Foreground read P50 / P95 / max, 108 per side | 6.85 / 18.35 / 35.47 | 6.69 / 17.30 / 32.95 |

Each run reported 1,025 and 1 assets, zero read and UI leases and
successful shutdown. This measures earlier availability of the second
tree. Total completion still depends on the last foreground read. The
driver does not upload textures or measure frame intervals.

The worker tests reproduce the old ordering, verify both admission
paths, resume the existing scan after a failed or cancelled discovery,
and check that a file added after enumeration stays out of the snapshot.

```sh
cargo test --locked --workspace --features oxy-core/contracts --lib -- \
  new_root_gets_a_turn discovery_turns_are_bounded
```

## Camera JPEGs in Adobe RGB

19 of 271 local camera JPEGs declared DCF R03. All 19 were upright.
The primary metric was live source bytes during Full tile conversion.
For an uncropped, unscaled RGB8 JPEG over 4096 on its long edge, use
three bytes per pixel through the exact generated Adobe RGB transform.
The 8256 × 5504 Z7 source saves 43.34 MiB. The last partial band and
the rightmost tile have independent bounds. Ordinary ICC, rotation,
grayscale and the fitted pipeline keep their previous behavior.

An optimized local comparison used the workspace's Little CMS and
generated profile. For all 16,777,216 possible RGB8 inputs the converted
values matched the previous RGBA path byte for byte, including opaque
alpha after expansion. The two RGBA passes including expansion took
160.8 and 146.6 ms. Packed conversion took 104.4 and 107.1 ms. The
permanent test uses a 4097 × 65 JPEG and compares the full output and
the last BGRA column against the RGBA transform.

Run `--perf-zoom` on `canon_eos_800d.JPG`, `nikon_z7.JPG`,
`sony_a7r_iiia.JPG`, `fujifilm_x_t4.JPG` and
`panasonic_lumix_dc_gx800.JPG` in order. Use production optimizations
with GPUI quality probes, preview and lease tracing, a local SSD and
the same 60 Hz display. The window results below are app frame
callbacks. Physical presentation was not measured. These five
`tests/cameras/check.py --full --pinned` cases all passed.

| Image, scheduled input delay | Baseline window focus and viewport | Packed window focus and viewport |
| --- | --- | --- |
| 800D, 0 | 711.65, 600.89, 607.35 | 551.71, 539.35, 514.89 |
| Z7, 50 | 1049.98, 1033.34, 1050.00 | 933.35, 950.00, 914.82 |
| A7R IIIA, 150 | 700.02, 716.71, 700.00 | 616.65, 583.31, 600.00 |
| X-T4, 500 | 216.59, 199.96, 199.97 | 149.97, 149.95, 149.95 |
| GX800, 0 | 216.50, 216.50, 216.51 | 183.15, 183.18, 199.61 |

Window pairs ran BA, AB, BA. Response without a base was 161.60,
134.21, 140.64 versus 135.03, 139.32, 131.55. With a base, the
slowest responses were 16.64 and 16.63. CPU seconds per process were
6.03, 5.73, 5.52 versus 5.55, 5.52, 4.95. Peak footprint in MiB was
1257.6, 1260.5, 1119.9 versus 979.0, 1018.2, 928.8. Peak RSS was
1334.6, 1337.6, 1197.0 versus 1059.2, 1095.6, 1006.1. Do not add
the two process measures or attribute their entire difference to a
single buffer.

The separate offscreen pairs ran AB, BA, AB. Median viewport proxy
by image changed from 545, 1136, 737, 248, 262 to 466, 1007, 632,
189, 206. Peak footprints in MiB were 1242, 1283, 1134 versus 989,
961, 947. First wall time increased from 3.99 to 4.60 seconds.
The next two changed from 4.09 and 3.96 to 3.52 and 3.63. All 12
processes ended with zero leases, zero reads and no dropped events.

## Overlapping HEIF thumbnail reads

Hold a GPUI grid request after Ready for `DSC00449.HIF`. The native
quick base then reads the same resource from the cached projection and
releases its UI lease. Cancel Full and publish an unrelated image. The
baseline lost the delayed grid read when the registry evicted the first
descriptor. A joined job can also deliver one descriptor to both readers.

Register only native HEIF thumbnail requests for the duration of
resolution. A reader that acquires its lease keeps the address pinned
for other readers already waiting on that path. Each still resolves
the ID on its own result. The borrowed pins expire on acquisition,
error or cancellation, outside the lock. A blocking source call must
return before cleanup. WebView retains its separate UI lease behavior.

The same delayed consumer now reads the original thumbnail. Isolated
tests also checked a different path, cancellation and replacement at
the same path. Registration, UI and read counts returned to zero.
One window pair on `DSC00449.HIF`, `DSC01419.HIF` and `7M405992.HIF`
reported focus and viewport at 377, 317, 67 versus 360, 317, 67.
Both exited normally with zero leases. The controlled interleaving
establishes the fix. The pair alone cannot measure the race frequency.

## Selecting a RAW during development

Use a 500 ms interval to let the neighbor reach Core Image before
switching to `2043.ARW`. The embedded 1616 × 1080 preview is interim.
The selection still cancels the preload and creates a new Full request.
In the old path the first system call finished but discarded its JPEG.
The foreground waiter acquired the sensor slot and developed it again.

Only a foreground app waiter on the same terminal request, source,
cache root and generation can receive the unpublished file. The running
record holds a weak reference to that waiter's slot. The old request
returns cancelled. The new one rechecks the cache, marker completeness,
dimensions, detail, generation, cancellation and source before publishing.
No address or selection transfers. Absent or departed waiters leave no
file behind. A fallback backend still needs the normal permit.

```sh
OXY_PREVIEW_TRACE=1 OXY_PREVIEW_LEASE_TRACE=1 OXY_GPUI_SLOW_TOUR=1 \
  target/release/oxyviewer-gpui --perf-rapid \
  tests/fixtures/cameras/sony_fx3.JPG tests/fixtures/cameras/2043.ARW
```

Count actual `first_decode_us=Some` entries for the two RAW jobs. In
the 60 Hz window the FX3 file gave the neighbor enough time to start
in all six runs. Input was Actual on the final image. Run AB, BA, AB.

| Metric | Baseline | Reuse |
| --- | --- | --- |
| Native RAW starts | 2, 2, 2 | 1, 1, 1 |
| Window response | 16.49, 16.55, 16.50 | 16.52, 16.55, 16.54 |
| Window focus and viewport | 1599.91, 1549.95, 1583.27 | 916.57, 916.58, 916.58 |
| CPU seconds | 1.94, 1.94, 2.00 | 1.52, 1.53, 1.54 |

The first window pair with `nikon_z50.JPG` gave 1296.30 and 1133.19.
Only one decode started in each. The old preload had yet to enter
Core Image when cancelled. With that Nikon file offscreen, all three
pairs hit the overlap. Focus was 1826, 1684, 1720 versus 1069, 1015,
1080. The first cancelled system call still occupied 847 ms after
cancellation on the baseline and 760 ms on the new path. All 14
processes reported zero final leases and reads. The timing change
comes from eliminating the second decode. It does not make the first
call preemptible.

The macOS fixture test cancels only after actual decoder entry. It
requires a cancelled old result and a satisfied 7952 × 5304 sensor
result from the same revision without a second decode. The test failed
on the old path. A separate temporary-cache test covers clear,
incompatible requests, a replaced source, departed readers and cleanup.

### Tracing reused development

With tracing on, record a process-local job number at worker start.
The media layer copies only that number alongside a transferred file.
Record reuse after the receiving request successfully publishes. A
cancelled producer still occupies its worker for the measured interval.
The consumer's wait for that file is not another decode. Confirming a
WebView frame additionally requires a matching satisfied viewport.

An offscreen Nikon Z50 to 2043.ARW run had job 19 enter the decoder
at 390492 µs, cancel at 522242 and end at 1237239. Job 27 ended at
1255138 with `first_decode_us=None reused_raw_job=19`. The report
linked job 27 to 19, with zero open pins on either of the selected
request's resources. Replaying earlier recordings without an explicit
link left the original job unknown. All three reports retained the
separate initial media and worker durations.

```sh
node --test tests/perf/{preview-work,gpui-zoom-report,zoom-smoke}.test.mjs
```

## Mixed window milestone

Compare GPUI from `6bfd8e5b` with the combined production changes
through `9097c09b`, before adding the donor trace. Use the same release
profile with quality probes, new temporary app state, a warm local SSD
and preview and lease tracing. Run `--perf-zoom` in the default 60 Hz
window, AB, BA, AB. Each run contains 30 different files. Cycle Actual
at 0, 50, 150 and 500 ms after selection. Actual input P95 was
516.64 ms in both arms. Recompute with `tests/perf/gpui-zoom-report.mjs`
using the combined output and trace per process. The counts below
exclude the separate rapid and diagnostic runs.

The registered camera list in order, with `.JPG` omitted, was

```text
canon_eos_800d sony_a7r_iiia fujifilm_x_a7 canon_eos_4000d_native
panasonic_lumix_dc_gx800 fujifilm_x_t4 canon_eos_90d nikon_z6_ii
nikon_d7500 panasonic_lumix_g100 canon_eos_r7 panasonic_lumix_lx100_ii
sony_cybershot_rx10_iv nikon_z7 canon_eos_r1 sony_rx0_ii canon_eos_6d_mark_ii
nikon_z7_ii sigma_fp2 nikon_z50 canon_eos_r6 nikon_d3500 nikon_z6_iii
canon_eos_250d canon_eos_200d sony_fx3 2043.ARW
../DSC00449.HIF DSC01419.HIF 7M405992.HIF
```

| Window observation | Baseline | Combined |
| --- | --- | --- |
| Response with a base, 87 per arm, P50 / P95 | 16.61 / 16.64 | 16.62 / 16.64 |
| First response without a base, all three runs | 162.85, 155.33, 134.24 | 151.68, 142.21, 172.61 |
| Focus P50 / P95 / max | 383.12 / 1016.66 / 1199.99 | 366.64 / 900.00 / 999.99 |
| Viewport P50 / P95 / max | 383.12 / 1016.66 / 1199.99 | 366.64 / 900.00 / 999.99 |
| Full ready at input | 9/90 | 12/90 |
| CPU seconds through exit | 23.48, 23.14, 23.04 | 22.00, 21.96, 22.03 |
| Peak footprint, MiB | 4011, 4038, 3963 | 3977, 4119, 4069 |
| Peak RSS, MiB | 2812, 3433, 3429 | 3316, 3352, 3350 |

| Scheduled delay | Count per arm | Baseline viewport P50 / P95 | Combined viewport P50 / P95 |
| --- | --- | --- | --- |
| 0 | 24 | 383.12 / 733.21 | 399.56 / 666.57 |
| 50 | 24 | 549.98 / 1016.68 | 499.98 / 900.00 |
| 150 | 21 | 466.64 / 1099.99 | 433.25 / 983.31 |
| 500 | 21 | 33.26 / 216.58 | 16.62 / 183.28 |

Only the 500 ms group had Full ready before input. The first 19
JPEGs use DCF R03. Their 57 viewport observations gave 566.54 / 1016.66
versus 499.98 / 899.99 at P50 / P95. The remaining 21 JPEG timings
gave 299.74 / 366.64 versus 299.62 / 366.64. RAW gave 1200, 1100,
1017 versus 967, 1000, 983. The three HIF files gave 17, 383, 150
then 17, 350, 167 and 17, 350, 167 versus 17, 400, 183 then
17, 350, 167 and 17, 350, 133. Two RX10 IV observations on the
baseline needed one more callback after focus. The other 178 focus
and viewport times matched. All six windows completed and stopped
with zero leases and reads. No events were dropped.

The immediate group had a one-frame higher median. The longest
first response increased by 9.76 ms. There is no consistent reduction
in mixed-process peak footprint. Keep these gaps separate from the
reduction for the five DCF JPEGs alone. The larger sample does not
establish 120 Hz, removable-drive or network-volume performance.

### Checking the two slower JPEGs

At positions 23 and 25 the Z6 III and 200D medians increased by one
frame. Repeat positions 21–26 in new sessions, keeping the delays.
The Z6 III had 267, 100, 83 versus 267, 100, 83 and the 200D about
50 in all six windows. The shorter sequence could join or hit the
predecode, unlike the long sequence.

Repeat positions 17–26 to fill more of the shared budget. The first
two complete pairs had no predecoded delivery for these two photos.
Z6 III gave 333, 317 versus 317, 333 and 200D gave 316, 316 versus
333, 316. The third baseline gave 317 and 316. The screen locked
during the third new run. The probe timed out at 35 s during image
two. The remaining isolated process was stopped and its exit checked.
That incomplete run has no shutdown lease observation. These repeats
do not resolve a one-frame difference in every cache condition.

### Image and service checks

The GPUI quality run compared 15 fixed states with the previous
baseline. All passed. The camera suite ran the 19 DCF files and
`2043.ARW`, `1531.NEF` with `--full --system-raw --pinned`.
First preview P95 was 395.85 ms and repeat P95 was 5.35 ms, within
the 800 and 150 ms budgets. All 19 JPEGs and the Nikon passed.
Sony full camera-reference MAE was 3.06, 3.11, 4.95, above the
3/255 per-channel limit. The three values matched the previous
report exactly. System-reference MAE stayed at or below 0.86 and
Metal system-reference MAE at or below 0.63. Keep the camera
comparison open. The system comparison has a different reference.

## Replaying rapid navigation

Run `node tests/perf/gpui-zoom-report.mjs --rapid` or `--tour` on existing
captures. The timer covers each input up to the last. The final selection
alone contributes to zoom latency. A leave marked `cancelled` means that
the loupe was unfinished on departure. The trace is needed to establish
what happened to its workers.

Two earlier window JSON files used the same ordered list of 100 photos.
Each gave 99 timed steps and one zoom. These are recordings from different
sessions, with no usable selection-stage trace for reconstructing first paint.

| Target interval | Dwell P50 / P95 | Unfinished on leave | Last response | Last focus and viewport |
| --- | --- | --- | --- | --- |
| 80 ms | 99.99 / 100.03 | 94 | 33.14 | 499.82 |
| 500 ms | 516.65 / 516.67 | 50 | 16.47 | 499.81 |

Also replayed three 30-photo rapid sessions each on SSD and SMB,
separately because their file sequences differed. Each yielded 29 steps
and one zoom. Three five-input offscreen logs gave four steps and one
zoom each. Neither source was pooled with the other runs.

The six two-photo RAW window logs reproduced the 1583.27 and 916.58 ms
viewport medians. The separate offscreen capture with explicit donor
tracing retained job 19 on selection 2. All six ordinary 30-photo window
reports were byte-identical before and after the parser change. The three
Node test files above ran 80 tests in 0.08 s. No new window runs were
needed for this check.

## Replacing a file under critical pressure

When comparing A and B, the worker initially knows only the selected
path. It can retain both fitted previews under critical pressure. If A
has been replaced at the same path, a lookup rejects its old pixels but
critical pressure also prevents the usual replacement on write. The
old A could therefore stay in the pair across repeated visits.

Use the selected projection's media revision to retire the old A on
lookup. The check uses the existing lock and generation. Only a change
in source revision under critical pressure qualifies. Drop the entry
outside the lock and leave B and any borrowed preview intact.

`critical_pressure_releases_only_the_replaced_source_in_a_pair` used
8 × 6 opaque pixels. The old A had two strong references after a miss,
then one with the fix. The remaining reader could still access it.
Warning pressure, a stale selection and a policy-only change all
retained A. B stayed available. This verifies cache ownership with
synthetic pressure. It does not measure process footprint or GPU memory.

## Staging before the RAW sensor permit

The existing priority test covers two jobs queued behind a running decode.
A different blockage happens when the neighbor holds the only permit
while its temporary JPEG is waiting for the shared cache file lock.
Test an isolated cache under an exclusive lock. Wait for the placeholder
in `.backend-tmp`, cancel the background request and try a single foreground
admission while the lock remains held. No native decoder touches the
empty fixture. Run the test alone because the permit is process-wide.

At `95f16f65` the foreground could not enter. With staging before permit
acquisition it entered on the first attempt. Both runs returned cancellation
after unlock with no native entry, staging file or lease marker left.
The directory creation test starts four workers together and the Unix
test rejects a symlink at the staging path.

The sole permit stays with each backend through encoding. Release it
before file validation and publication. Failed attempts must queue
again for the next backend. Backend total time includes staging and
failed attempts and excludes sensor queue time. A cache operation can
still block two jobs needing that same cache.

On this Mac, the real `2043.ARW` test missed the reuse assertion in
the sandbox. The native run passed both the lock and camera tests in
1.15 s. With the screen locked, compare two separate Release builds
with quality probes using the Nikon Z50 JPEG followed by that ARW in
`--perf-rapid --offscreen` with `OXY_GPUI_SLOW_TOUR=1`. Use preview
and lease tracing, fresh state and AB, BA order.

| Metric | Before | After |
| --- | --- | --- |
| Response in ms | 31.49, 30.80 | 30.63, 30.59 |
| Focus and viewport in ms | 1124.48, 1045.96 | 1060.84, 1045.64 |
| Native starts per run | 1, 1 | 1, 1 |

All four captures linked job 19 to the final selection. No events
were dropped, and final reads and leases were zero. These offscreen
checks cover handoff and shutdown. They establish neither a window
latency improvement nor a general bound on active neighbor interference.
Windows and Linux were not exercised.

## Color conversion during a centered zoom

The [previous window comparison](2026-12-29-gpui-fit-input.md#window-comparison-after-centered-jpeg-delivery)
placed a Z7 JPEG near the slow end of the mixed run. Test whether
shortening the selected Full decode, including color conversion,
improves time to focus and viewport on large DCF files. Baseline
`c78294f2` already converts packed RGB in place and delivers centered
tiles first. Use the same M1, warm SSD and optimized builds with
`quality-check`, fresh profiles, no injected pressure, preview and
lease tracing, and HIF sharpening disabled.

For a known centered 100% zoom on a matching upright JPEG with at
least 32 × 1024² pixels, try the JPEG helper shared with reduced
decode and preview resizing. Require four available logical CPUs.
Each half of the RGB buffer gets its own transform. Wait for both
before publishing anything. A busy helper, an unavailable thread or
a normal Full request uses the existing serial conversion. Keep the
existing predecode path when the selection joins a neighbor.

Run the [five camera files](#camera-jpegs-in-adobe-rgb) in BA, AB,
BA order in 60 Hz windows. Record focus and viewport from input in
ms. Only the Z7 and A7R IIIA meet the size threshold in this group.

| File and scheduled delay | Serial | Shared helper available |
| --- | --- | --- |
| 800D, 0 | 524.62, 496.07, 510.67 | 556.42, 493.86, 527.75 |
| Z7, 50 | 916.69, 900.04, 933.36 | 783.34, 783.31, 783.38 |
| A7R IIIA, 150 | 583.33, 583.35, 583.33 | 450.02, 433.31, 449.99 |
| X-T4, 500 | 166.66, 149.99, 149.97 | 133.33, 166.66, 166.66 |
| GX800, 0 | 183.17, 183.17, 183.21 | 183.17, 183.19, 183.19 |

Z7 decode fell from 556.9–561.8 to 420.5–428.8 ms. A7R IIIA fell
from 415.8–420.7 to 296.3–299.7 ms. Actual input varied by a frame.
The first response without a base took 141.29, 129.39, 127.35 versus
139.72, 127.16, 127.72 ms. The other twelve responses in each arm
took at most 16.75 and 16.69 ms. Neither arm had detail ready at
input. Peak RSS in MiB was 989, 1059, 1097 versus 1065, 1006, 1096.
CPU seconds were 4.99, 5.22, 5.28 versus 5.53, 4.94, 5.34.

The first [mixed window](#mixed-window-milestone) baseline stopped
after 16 viewport observations when the display locked. The driver
terminated it at 85 s. Keep that failure separate. Run the same
thirty files with `--perf-zoom --offscreen` and `OXY_GPUI_ATLAS=1`,
AB, BA, AB. Combine the complete logs per arm with
`tests/perf/gpui-zoom-report.mjs`. The simulated frames below do not
establish mixed window latency.

| Offscreen observation, 90 per arm | Serial | Shared helper available |
| --- | --- | --- |
| Response with base, 87, P50 / P95 / max | 22.70 / 29.16 / 43.05 | 22.75 / 29.50 / 61.01 |
| First response, each run | 103.46, 100.99, 104.50 | 103.39, 107.52, 106.08 |
| First detail, each run | 432.01, 427.03, 422.40 | 429.14, 425.49, 427.19 |
| Focus and viewport P50 / P95 / max | 360.58 / 907.62 / 1061.13 | 352.58 / 789.57 / 1052.33 |
| Full merge from selection, P50 / P95 / max | 578.65 / 1142.25 / 1296.11 | 575.34 / 1023.08 / 1303.27 |
| Full, focus and viewport ready at input | 12 | 11 |
| Peak RSS, MiB | 2666, 3096, 3228 | 3084, 3128, 3057 |
| CPU, s | 24.32, 24.10, 23.94 | 24.05, 23.94, 24.04 |
| Wall time, s | 19.21, 18.96, 18.66 | 18.77, 18.56, 19.36 |

| Scheduled delay, count | Serial viewport P50 / P95 / max | Candidate viewport P50 / P95 / max |
| --- | --- | --- |
| 0, 24 | 360.58 / 647.37 / 658.54 | 330.84 / 665.96 / 667.95 |
| 50, 24 | 429.61 / 907.62 / 931.16 | 432.91 / 789.57 / 798.85 |
| 150, 21 | 435.55 / 1029.73 / 1061.13 | 442.58 / 1050.62 / 1052.33 |
| 500, 21 | 21.89 / 197.68 / 221.70 | 22.55 / 201.84 / 221.84 |

Z7 detail took 931.16, 906.52, 907.03 versus 760.41, 760.84,
786.63 ms. Z7 II took 907.62, 897.35, 904.38 versus 798.85, 789.57,
734.56 ms. The A7R IIIA joined a neighbor in all six replays. Its
three waits were 421.52, 429.61, 427.63 versus 431.37, 432.91, 417.83.
The slowest viewport was always `2043.ARW`.

Position 12 lost one ready sample. Input arrived at 505.69 ms,
before the first tile at 526.13 ms. At position 16 the RX0 II took
32.03, 29.10, 29.16 versus 53.31, 29.50, 70.43 ms. Both slow frames
missed the first callback. The maximum response with a base on
each build was position 29, `DSC01419.HIF`. Its base took 53.74 ms
in the final run versus 28.15 and 28.34 in the other two candidate
runs. None of those files used the new conversion. Mixed readiness
and response still need a window check. The six complete windows
and six offscreen replays ended with no trace drops, reads or leases.

Keep the conversion limited to this case. The odd-sized RGB test
matches serial bytes and rejects cancellation on either half. The
[camera tile check](../PERF_E2E.md#网格与胶片栏快速检查) originally
expected the first tile to contain the center pixel. The Z7 focus
spans a column boundary. Check the top left of the focus, which
must arrive first in row order. All four camera sources matched
their serial output on every BGRA tile. The five cameras above
and Z7 II passed native detail and service budgets. Slowest first
and repeat previews were 408.25 and 5.00 ms. The GPUI quality
baseline passed, including all 40 tile and edge checks.

## When a selected zoom joins the JPEG decoder

The [scan replay](2026-12-29-browse-admission.md#zoom-with-an-index-and-a-tag-scan)
exposed a gap. When selected Full claims a live JPEG decode it also
supplies its centered 100% intent. Check that claim and the current
selection again immediately before DCF color conversion. The caller
already validated the identity and exact bytes. Mere speculation and
ordinary Fit requests stay serial. Continue to skip a busy helper.
Changing selection withdraws a waiting claim. Cancellation on both
halves and the single producer's final delivery check still apply.

Use Release on the M1, warm SSD, same settings as that replay. Compare
the saved serial handoff with the new one, both with indexing and tag
scanning. Run BA, AB, BA for each sequence. First use just the initial
four photos, then the complete order. All twelve runs handed off the
second photo, `sony_a7r_iiia.JPG`, from rank zero of the first.

| Sony A7R IIIA, ms in session order | Before | After |
| --- | --- | --- |
| Four photos, producer | 446.63, 445.51, 450.56 | 322.20, 342.52, 323.61 |
| Selected bytes to pixels | 361.08, 361.88, 364.69 | 239.27, 260.08, 240.69 |
| Focus and viewport from input | 408.06, 406.20, 411.16 | 278.35, 306.68, 273.87 |
| Thirty photos, producer | 495.15, 478.63, 493.11 | 354.89, 478.17, 480.38 |
| Selected bytes to pixels | 420.07, 396.81, 414.71 | 279.19, 391.00, 394.73 |
| Focus and viewport from input | 456.05, 439.94, 461.43 | 317.55, 428.93, 431.94 |

Only the short run shows a consistent large saving. In the full order
two candidate producer times were close to the old ones. The trace
confirms ownership but cannot tell whether a helper slot was available.
The four-photo runs had no simulated frame intervals above 50 ms.
Their maximum response with a base rose from 23.35 to 25.43 ms.

| Mixed offscreen, 90 per arm, ms P50 / P95 / max | Before | After |
| --- | --- | --- |
| Response with a base, 87 | 22.59 / 28.35 / 37.24 | 22.55 / 26.87 / 36.26 |
| Focus and viewport | 343.46 / 784.31 / 1057.73 | 342.80 / 779.37 / 1161.32 |
| Immediate, 24 | 329.15 / 667.40 / 673.91 | 333.50 / 651.16 / 660.46 |
| 50 ms, 24 | 461.43 / 784.31 / 788.88 | 431.94 / 779.37 / 815.26 |
| 150 ms, 21 | 428.58 / 1049.54 / 1057.73 | 426.89 / 1040.80 / 1161.32 |
| 500 ms, 21 | 21.47 / 196.74 / 214.43 | 22.82 / 177.32 / 190.62 |
| Already ready | 13 | 12 |

| Session totals or first sample | Before | After |
| --- | --- | --- |
| First response, ms | 106.27, 104.21, 105.54 | 92.99, 107.20, 108.13 |
| First detail, ms | 429.11, 425.76, 449.45 | 419.69, 428.44, 442.91 |
| Intervals over 50 ms | 3, 2, 3 | 2, 4, 3 |
| Process CPU, s | 24.44, 24.26, 24.28 | 24.60, 24.27, 24.31 |
| Peak footprint, MiB | 3910, 3913, 3890 | 3885, 3915, 3911 |
| Index finished, ms | 5, 690, 6 | 686, 6, 684 |
| Tag scan finished, ms | 1139, 1161, 1174 | 1169, 1158, 1151 |

The extra ready input was position 16 in A2. Every slowest viewport
was position 27, `2043.ARW`. B1 waited 37 µs in the Core queue and
996 ms on its Full worker, versus 874 ms in B2 and B3. The previous
scan baseline also took 980 ms there in its first run. The first
merged tile preceded focus by 53–72 ms across these six runs.
All six completed 54 registry reads of 569,886,494 bytes, with no
background drain, dropped trace events or remaining leases. These
are simulated draws. Window latency and mixed readiness remain open.

The four JPEG tile comparisons passed in 7.64 s. GPUI passed its
15 baseline scenes and 40 edge checks in 10.09 s. The first camera
readback attempt could not open Metal. With device access, the Z7
and A7R IIIA passed both native detail and service budgets. The slowest
first and repeat previews took 379.94 and 5.19 ms.

## Returning the Canon HDR slot before geometry

Canon HDR PQ thumbnails, previews and full grids, along with Nikon HLG
thumbnails and previews, now release their decode permit
when JPEG encoding consumes the last pixels. The source revision,
geometry and cache generation still apply. Check cancellation again
after the potentially blocking geometry lookup.

With AJKC0638.CR3 and a fresh cache, hold the shared mapping for the
revision check once the background grid starts decoding. A one-shot
foreground RAW acquisition must fail during decoding and succeed while
the grid waits for the mapping. It used to fail both times. Cancel
before releasing the mapping. The retry must decode a fresh
`canon-pq-grid`. This regression and the preview versus grid identity
check passed in 1.94 s after compilation. The mapping delay is injected
and does not predict how long a normal camera read will wait.

The Release Metal check with `--pinned AJKC0638.CR3 7881.CR3 --full
--enforce-budgets` passed for both embedded PQ grids. AJKC0638 also
matched the paired HIF. Times are in ms and include one run per file.

| File | Native grid | First preview | Repeat preview | Full |
| --- | --- | --- | --- | --- |
| AJKC0638.CR3 | 5472 × 3648 | 90.20 | 0.42 | 607.85 |
| 7881.CR3 | 8192 × 5464 | 91.93 | 0.39 | 1709.25 |

## Ownership at PNG encoding

Both the raster thumbnail writer and the system image writer own a
finished frame. Pass it to one encoder by value. An RGBA8 input can now
keep its allocation through PNG encoding. An RGB input still needs an
RGBA8 conversion and its source can be released before compression.
The streaming TIFF Full path stays separate.

On December 30, a local optimized Rust driver on the M1 used the
release image library and the Z 6 TIFF resized with Triangle. Compare
the old `to_rgba8` call against `into_rgba8`, with identical encoder
settings. Make the two inputs before timing, alternate AB and BA for
ten pairs at each size and discard two pairs from timing. Check the
buffer address and all output bytes in every pair.

| Input | Source bytes | Same buffer before / after | Median ms before / after | PNG bytes |
| --- | ---: | --- | ---: | ---: |
| 512 × 341 RGBA | 698,368 | no / yes | 1.405 / 1.396 | 182,345 |
| 1620 × 1078 RGB | 5,239,080 | no / no | 14.903 / 14.832 | 1,902,183 |
| 1620 × 1078 RGBA | 6,985,440 | no / yes | 14.785 / 14.577 | 1,902,183 |

All 30 pairs matched byte for byte. The measured saving is one allocation
and copy for an RGBA input. These are encoder inputs derived from the same
photo, without an ICC chunk. They do not measure GPUI frame time or RSS.
The permanent check covers RGB, non-opaque pixels including hidden color
at alpha zero and a real sRGB profile. The two Nikon camera TIFFs passed
the [four-file check](2026-12-29-browse-admission.md#tiff-and-hsp-conversion-priority).

## Rejected borrowed input for cached JPEG

The Apple cached JPEG decoder copies its compressed input into CFData.
Try the existing synchronous no-copy image source on the same M1 at
`83b881dc`. Use a read-only mapping of the 19,898,689 byte JPEG from
2043.ARW at 7952 × 5304. All 14 alternating comparisons matched every
one of the 168,709,632 output bytes. Median decode after two warmups was
230.66 / 237.42 ms. Across three fresh-process pairs, isolated peak RSS
fell from 535.27–535.30 to 516.30–516.33 MiB and footprint from
364.89–364.92 to 345.92–345.94 MiB.

A temporary selector in one Release build compared the two paths in
GPUI. Alternate AB, BA, AB, BA, AB, BA with independent profiles and a
warm OS cache. Open 2043.ARW then 2044.ARW. Zoom at 0 and 50 ms with
atlas and preview traces. Each run decoded exactly two cached JPEGs,
19,898,689 and 19,330,846 bytes. Use `/usr/bin/time -l` for each process.

| Pair | Peak RSS MiB A / B | Peak footprint MiB A / B | Second viewport proxy ms A / B |
| --- | ---: | ---: | ---: |
| 1 | 1270.19 / 1251.17 | 2786.17 / 2927.69 | 988.92 / 799.35 |
| 2 | 1280.53 / 1252.75 | 2788.47 / 2929.27 | 813.66 / 786.86 |
| 3 | 1269.48 / 1251.08 | 2807.44 / 2927.63 | 817.12 / 784.87 |
| 4 | 1278.89 / 1251.75 | 2808.75 / 2767.33 | 806.25 / 786.27 |
| 5 | 1270.22 / 1251.16 | 2808.16 / 2968.13 | 812.08 / 800.68 |
| 6 | 1269.97 / 1250.98 | 2807.94 / 2766.63 | 811.68 / 815.99 |

All runs ended without dropped events or remaining leases. Process RSS
fell in every pair, but peak footprint rose in four, by 120–160 MiB.
The GPU and retained-pixel counters did not explain the difference.
Remove the selector and the proposed change. Do not add the two memory
measures or infer a benefit for a longer session.

## Selecting an HSP during neighbor conversion

On the M1, a GPUI neighbor in ImageIO could keep the conversion budget
after the user selected the same HSP. In the [five-photo replay](2026-12-29-gpui-pressure.md#visible-tile-updates),
the canceled worker ran for another 1414 ms. The stable preview
started decoding after it returned. Full requested another 1424 ms
transcode. The thumbnail still responded in 28 ms.

With a drawable thumbnail and the same HSP registered for production,
submit the ordinary selected Full alongside Fit. Keep independent
subscriptions. On macOS a canceled background writer can offer its
finished private JPEG to a waiting foreground request with an identical
source, rendering requirements, cache root and generation. The new
consumer still probes the file, checks dimensions, rebuilds facts and
validates source and cache before publishing. Fit and Full compare
source revisions in either return order. A cache lookup alone, a reset,
another path, no thumbnail or an ordinary TIFF leaves admission alone.

Compare `7ff93e94` against just this change on December 30. Use
`--perf-zoom --offscreen`, `OXY_GPUI_PAN=1`, atlas, preview and lease
tracing, HIF sharpening off, an independent profile and warm OS cache.
Switch from `nikon_z50.JPG` to `_PAN0301.HSP` and zoom at 0 / 50 ms.
Alternate AB, BA, AB. The first two columns measure from input, the
last two from selection. Times in ms.

| Pair | Response A / B | Viewport A / B | Base ready A / B | Full read A / B |
| --- | ---: | ---: | ---: | ---: |
| 1 | 20.37 / 23.40 | 3014.38 / 1580.90 | 1508.34 / 1512.22 | 2931.12 / 1473.44 |
| 2 | 22.71 / 22.88 | 3036.95 / 1556.37 | 1512.73 / 1501.31 | 2944.72 / 1459.13 |
| 3 | 23.01 / 14.73 | 3062.18 / 1565.88 | 1527.92 / 1524.99 | 2958.80 / 1470.08 |

Each canceled call still occupied its slot for 1453–1468 ms. The
selected Full read now started 5–7 ms after that call ended.
The median viewport proxy fell from 3036.95 to 1565.88 ms. Fit was
still delayed. One five-photo replay gave 1604.14 ms for the last
viewport. All seven runs completed with no dropped events or remaining
leases. No selection had HSP Full ready on input. The display was
locked. These results cover one S5 source, without a screen timing
claim. The [existing RGB discrepancy](2026-12-29-browse-admission.md#tiff-and-hsp-conversion-priority)
remains open.

## Streaming the camera SDR preview during HSP Full

With [the handoff](#selecting-an-hsp-during-neighbor-conversion) in place
the preview for the S5 file still waited behind the native call.
The HSP parser verifies the 1620 × 1080 embedded JPEG. Exactly at that
size, no resampling is needed. Write its PNG directly to the publication
buffer in 64 KiB chunks, checking cancellation between writes. Keep the
input and 16 MiB scratch charge. Allow 18 bytes per pixel for the larger
of JPEG decode and PNG assembly, down from 24 for the whole-buffer
encoder. The conversion pool still has two slots and 256 MiB in total.
Thumbnail, pixel input and other output sizes retain their estimates.

### Allocation check

On the same M1, an optimized Rust driver using the pinned codecs counted
live Rust allocations with a wrapper around System. Include growth,
RGB to RGBA conversion and the final Arc. Exclude loading the TIFF and
native allocations. Test the Z 6 pixels resized to 1620 × 1080, the
transposed size, deterministic noise and a color ramp. No ICC payload
in these measurements. The separate regression decodes a PNG with an
sRGB profile and checks every pixel and the profile itself.

| Encoder input | Old peak bytes | Streaming peak bytes |
| --- | ---: | ---: |
| Z 6 horizontal | 16,199,978 | 12,247,200 |
| Z 6 vertical | 16,130,045 | 12,247,200 |
| Noise horizontal | 41,292,490 | 19,674,160 |
| Noise vertical | 36,868,270 | 19,667,680 |
| Ramp horizontal | 24,519,730 | 13,378,768 |
| Ramp vertical | 24,514,192 | 13,372,288 |

The previous encoder could retain compressed and fallback buffers at
once. A stream can write more bytes for noise, here 7,611,471 instead
of 7,000,078. The Z 6 horizontal sample was 1,903,327 vs 1,907,246.
These are allocation samples, with no claim about arbitrary input peaks.

### Paired GPUI replay

Use the same Z50 to S5 replay against `ac4bf4bc`, with the handoff
in both builds. Alternate AB, BA, AB and reverse for three more pairs.
One S1R check ran in BA order after the first S5 pair. Use trace
timestamps. Base is relative to selection. Response, focus and viewport
are relative to zoom input. Focus and viewport coincided within 0.01 ms.
All times below are ms.

| Pair | Base A / B | Response A / B | Viewport A / B |
| --- | ---: | ---: | ---: |
| S5 1 | 1519.96 / 61.14 | 23.23 / 16.26 | 1555.82 / 1591.40 |
| S5 2 | 1508.44 / 61.38 | 23.05 / 17.07 | 1548.19 / 1534.58 |
| S5 3 | 1500.87 / 61.41 | 22.86 / 17.39 | 1535.98 / 1590.55 |
| S5 4 | 1522.52 / 57.41 | 23.31 / 16.73 | 1547.27 / 1542.30 |
| S5 5 | 1498.72 / 61.39 | 22.81 / 17.08 | 1552.91 / 1543.81 |
| S5 6 | 1506.71 / 64.64 | 22.94 / 17.24 | 1534.18 / 1535.48 |
| S1R | 1620.97 / 1607.26 | 22.82 / 23.18 | 1678.43 / 1665.19 |

Median S5 Base improved from 1508 to 61 ms. Response improved from 23
to 17 ms. Median viewport changed from 1547.73 to 1543.05 ms. The two
slowest new samples were 35.58 and 54.57 ms slower than their controls.
The reversed pairs did not repeat that delay. Peak RSS ranged from
675.91–677.75 / 675.72–676.30 MiB and footprint 707.13–715.89 /
714.03–714.55 MiB. S1R retained the wait because the primary frame was
larger. No HSP was ready at input. All 14 runs ended with zero leases,
reads and dropped events. Keep the bounded encoder for the S5 preview
gain. Preserve the slow samples for window testing.

The S5 camera test matched the decoded SDR pixels exactly. The Release
camera checks for `_PAN0301.HSP` and `P1034889.HSP` had first previews
of 60.18 and 64.41 ms and repeated previews under 1 ms. Maximum preview
channel MAE was 0.262 and 0.248. Both checks failed the existing
[primary color gate](2026-12-24-camera-integration.md#原生-heif-与-hsp-复验).
S5 measured 4.36 on the native region and 5.07 on Full. S1R measured
6.78 on the native region. The threshold remains 3.

In the final five-photo replay, response proxies were 34.69, 23.18,
19.74, 23.89 and 25.06 ms. Viewport proxies were 190.62, 1090.54,
667.51, 364.83 and 1536.37 ms. No Full was ready at input.
One Z50 / S5 / Z50 / S5 replay had both Fulls ready on the return,
with 2.87 and 17.79 ms viewport proxies. The second visit used a later
zoom delay. These two checks exercised pan and return and left no leases,
reads or dropped events. They cannot certify hot or mixed latency.
