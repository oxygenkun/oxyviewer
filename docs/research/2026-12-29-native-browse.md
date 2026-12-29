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
