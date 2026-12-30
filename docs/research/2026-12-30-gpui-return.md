# Returning to a RAW during development in GPUI

M1 Mac mini, 16 GiB, local APFS, 60 Hz display. Use a new application
profile for every Release window with preview and lease tracing. The OS
cache was uncontrolled. Times use GPUI callbacks. The starting point was
`b244ff77`, binary SHA-256 prefix `7e4751dcdcf71df1` (A). The combined
build `eae2f2e698a841cb` (C) includes the RAW change, direct TIFF packing
and fewer duplicate metadata notifications. There is no TIFF in the RAW
sequence.

## A foreground request returning to the same RAW

The first selection of Sony 2043.ARW displays the 1616 × 1080 camera JPEG
while Apple Core Image develops the 7952 × 5304 Full. After switching to
a JPEG and back, an earlier foreground call could still be running when
a new foreground request registered for the exact same work. The old
selection correctly returned cancellation but discarded its private JPEG.
In the first run the two sensor entries were 307.306 and 1641.089 ms on
the process clock. The first worker ended at 1640.083 ms.

Target one native development on that overlap. Keep the foreground
request's own source validation, publication and lease, plus the
[existing handoff from a neighbor](2026-12-29-native-browse.md#selecting-a-raw-during-development).
Allow a foreground producer only for terminal native detail from
the RAW sensor. The live receiver must match the entire request, root
and generation. A late return after the output has been dropped can
still need a new development. No new retention or queue delay.

Before the change the new isolated handoff and the real-camera check
both missed job 19. After it the selected token recorded that job with
no sensor entry of its own. The test requires the earlier request to
return cancellation, validates the new lease, waits for persistence and
checks the original file revision. Five release tests including ordinary
neighbor transfer, rejected waiters and HSP took 3.45 s after compilation.

## Three pairs at 100 percent

Run `gpui-perf.mjs rapid 1` with 2043.ARW three times, nikon_z50.JPG,
then 2043.ARW. The first two repeats click the current selection again,
giving the first development time to start. The final return requests
100% immediately. The first repeat took 111.8–213.2 ms. The other three
intervals took 83.0–92.9 ms. Every final input had a base and lacked
Full, focus and viewport detail. Every run had a thumbnail as its first
layer. The returning preview callback took 49.98–50.01 ms, within the
[150 ms warm budget](../PERFORMANCE.md). First visits in these runs
took 141.14–334.80 ms.

Keep the first two repeats of A separate. Both reused the fitted preview.
Run the comparisons in A/C, C/A, A/C order. All latency columns are ms
from the final zoom input, except the old worker tail which starts at
cancellation. CPU is user plus kernel seconds. RSS is peak MiB.

| Run | Fit hit | Sensor calls | Tail | Response | Focus | Viewport | CPU | Wall s | RSS |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| First A | Yes | 2 | 1158.81 | 16.54 | 2320.16 | 2320.17 | 2.24 | 3.05 | 727 |
| Repeat A | Yes | 2 | 1257.93 | 16.54 | 2433.31 | 2433.32 | 2.55 | 3.66 | 769 |
| A2 | No | 2 | 891.17 | 16.54 | 1916.61 | 1916.63 | 2.01 | 2.71 | 782 |
| C2 | No | 1 | 895.98 | 16.54 | 1133.23 | 1133.25 | 1.48 | 2.73 | 842 |
| C3 | No | 1 | 789.71 | 16.53 | 1016.56 | 1016.58 | 1.38 | 1.74 | 814 |
| A3 | No | 2 | 768.89 | 16.54 | 1683.28 | 1683.30 | 1.84 | 2.40 | 814 |
| A4 | No | 2 | 782.48 | 16.52 | 1699.93 | 1699.94 | 1.87 | 2.42 | 814 |
| C4 | Yes | 1 | 772.20 | 16.50 | 983.22 | 983.24 | 1.38 | 1.68 | 817 |

All C returns linked the second Full to the first selection's job 22
and went through one native development. The first two pairs saved
783.38 and 666.72 ms to viewport at matching Fit states. Keep the last
pair separate because only C reused Fit. C2 had higher RSS and slightly
longer process time. The earlier call continued to hold its permit
until return. This change avoids repeating that work and does not
accelerate the initial sensor decode.

All eight exit traces had zero drops, reads, leases and active conversion
reservations. Keep the handoff for the reproduced duplicate work.
One camera, two same-state pairs and one mixed-state pair are insufficient
to qualify the broader zoom latency distribution.

## Camera guard

The Metal quality run passed on build `a8aaaa1bf3a47062` with the
quality feature enabled. The three pinned Full checks covered D850,
Z6 and 2043.ARW. The RAW still failed the independent color threshold.
Its channel errors 3.06/3.11/4.95 reproduce the
[earlier result](2026-12-29-gpui-handoff.md#leases-during-a-raw-upgrade)
against a 3/255 limit. This separate fresh-profile run checks the
ordinary 48-tile sensor delivery. The timing probes do not measure
camera color.
