# GPUI thumbnail admission and Full priority

Local M1 Mac mini with 16 GiB of memory. The starting version was
`754484f4`. Use isolated application state throughout.

## Wheel input before a portrait has dimensions

In WebView, zoom to 1.25× around a point 160 CSS pixels below center.
Pan horizontally by 10 pixels while the photo dimensions are still
unknown. A placeholder for a landscape image used to clamp both axes.
Keep the input offset until a usable layout arrives. Once the bounds
are known, clamp immediately so reversing a drag at an edge still
moves the photo.

Run the actual Loupe component in a nonpersistent WKWebView with
isolated delivery. Fix the stage at 888 × 656 and its content at
800 × 600, then supply 4000 × 6000 metadata after both wheel events.
The two Vite builds used the same controlled layout and metadata,
with queries held and the filmstrip and person overlays stubbed.
Both resolved to 500 × 750. The applied translation changed from
(0, −5.333333) to **(0, −40)**, preserving the vertical anchor. This
is a layout check without a Tauri process or an image decode.

Two new component cases failed on the old code. The second lost
both early horizontal pans, 60 and 30, before layout. The updated
selection retains 90 pixels or zero after a switch. At the measured
edge, reversing 20 pixels moves 356 to 336. The three related test
files passed 84 tests in 0.95 s. TypeScript and the desktop build
passed. Vite still reports a large bundle.

## A selected Full joining after dequeue

Two ordering problems had deterministic reproductions without timing
an OS thread.

- Queue A and B at the same priority. Cancel an obsolete consumer of
  A. The queue used to give the replacement A a new sequence and start
  B first, even though no waiter matched. Check membership before
  updating the pending entry. A now starts first. Early cancellation
  still fences a later admission of the obsolete consumer. Explicit
  schedule changes and actual withdrawals retain their behavior.
- Take an 8 × 4 PNG from the Full queue, then add a Loupe consumer
  before entering media. Previously both consumers received the same
  projection but the only media call ran at the old background priority.
  The foreground gate stayed idle. The worker now samples the live
  Full waiters under the same request lock it already takes for the
  revision and token. The first call, its trace and foreground protection
  share that priority. The regression observes the foreground gate
  and the same validAt for both replies.

Sample again when delivering an interim. Compare against the original
dispatch, so a temporary promotion can expire. A withdrawal before
the first call leaves the original background producer running.
A withdrawal between calls releases the temporary foreground guard.
A join after native entry cannot change that call's priority. The
next call can use it without restarting or losing other waiters.
Ordinary Preview retains its dispatch priority.

The ten preview worker cases ran in 3.71 s, including the D850 checks
for a rejected interim and a real Full upgrade. Use the four targeted
[queue checks](../PERF_E2E.md#网格与胶片栏快速检查) for
iterations that do not change native delivery.

## Pausing distant thumbnails under memory pressure

The existing macOS pressure handler protected the selected photo
and limited neighbor production. Folder warming could still fill all
four thumbnail slots. Target fewer distant starts under pressure.
Keep the selection, visible cells, nearby cells, in-flight reads and
retained thumbnails. Check restoration without input and guard
ordinary grid scrolling and mixed zoom.

Deliver the latest pressure level to the viewer with a one-element
channel. No polling or new OS thread. Core tests the level after
serving the foreground and nearby tiers, before advancing any match,
retry or prefix cursor. Switching folders preserves the level while
discarding the old cursors and deferred wake. A normal signal resumes
a stalled queue with capacity for one read. A completed background
read restores one more slot up to the existing four. Repeated draws
or duplicate normal signals cannot expand that capacity.

Run the isolated GPUI test loop with a fresh profile and eight
distinct camera JPEGs. Inject the levels through the same handler
as the Dispatch source. Keep grid position 0 visible with a one-photo
margin. Reset the folder state, reload the eight files and select
index 6. The earlier build submitted and retained all eight both times.
The new build reported the following after each drain.

| Event | Retained indices | Requests in this folder | BGRA bytes |
| --- | --- | ---: | ---: |
| Warning | 0, 1 | 2 | 1,746,944 |
| Critical, reset and select 6 | 0, 1, 6 | 3 | 2,445,312 |
| Normal then warning before UI delivery | 0, 1, 6 | 3 | 2,445,312 |
| Normal while idle | 0 through 7 | 8 | 6,113,280 |

The test reads actual thumbnail buffers. These are logical pixels
held by the grid. This test injected notifications without forcing
system pressure or measuring savings in physical RAM. Retaining
the completed directory remains intentional. The release check and
the two filmstrip guards took 0.79 s after compilation.

## Normal operation in a 60 Hz window

Use ordinary Release builds A (`3d03d11bea03c3f1`) and B
(`7e4751dcdcf71df1`). B combines the queue and pressure changes.
Each window uses an isolated profile and preview and lease tracing.
The OS cache is uncontrolled. The timings below use frame callbacks.

One A then B pair on the same [100 camera JPEGs](2026-12-30-browse-pressure.md#closing-a-folder-after-three-seconds)
gave first grid callbacks of 234.89 and 179.41 ms and completed
warming at 6018.32 and 4462.88 ms. Both retained 100 photos with
zero errors and zero repeat requests. Hot scroll P95 was 16.68
and 16.69 ms, both maxima 16.70 ms and no interval above 50 ms.
Peak RSS was 461.9 and 467.5 MiB. This is a scrolling guard. A
100-photo window cannot qualify the 100,000-file first page or
establish faster cold warming.

Run `gpui-perf.mjs zoom 1` with `nikon_z50.JPG`, `nikon_d850.tif`,
`2043.ARW`, `nikon_z_6.tif` and `_PAN0301.HSP` at the default delays
of 0/50/150/500/0 ms. All responses with a base were 16.04–16.69 ms.
The first JPEG had no base. Focus and viewport differed by at most
0.02 ms. Only the Z6 had Full ready on input, in every run except B1.
All time columns are in ms.

| Order | Z50 response | Z50 viewport | D850 | Sony RAW | Z6 | S5 | RSS MiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| B1 | 126.53 | 309.90 | 350.04 | 1666.72 | 16.66 | 1249.43 | 867.5 |
| A1 | 154.68 | 354.73 | 50.00 | 1333.38 | 16.68 | 399.46 | 1053.9 |
| A2 | 127.65 | 327.66 | 66.67 | 1166.70 | 16.67 | 366.10 | 1001.8 |
| B2 | 143.49 | 326.84 | 33.34 | 1100.02 | 16.67 | 366.11 | 1122.6 |
| A3 | 131.75 | 331.78 | 33.32 | 1333.38 | 16.68 | 349.40 | 1024.1 |
| B3 | 153.68 | 437.05 | 49.99 | 1133.38 | 16.68 | 382.77 | 1095.7 |
| B4 | 132.78 | 316.14 | 33.33 | 1100.03 | 16.66 | 349.46 | 1121.3 |
| A4 | 130.75 | 314.12 | 49.99 | 1100.03 | 16.66 | 432.78 | 1124.2 |

B1 was the first zoom after the grid pair. The last S5 neighbor
was cancelled before entering transcode. The selected request did
the work. The other seven runs all [reused a JPEG](2026-12-30-gpui-hlg.md#identifying-the-original-hsp-decoder).
The earlier D850 and RAW delays in B1 remain unexplained. Reversing
the order for pairs three and four did not reproduce those delays.
B3 had the slowest initial Z50. None of the selected Full requests
in these windows joined an active producer at dequeue. The queue
regressions exercise that ordering directly. Four samples per photo
are insufficient for a release percentile or a zoom speed claim.
All ten windows exited with zero remaining leases or reads and
complete traces. All zoom conversion reservations returned to zero.
