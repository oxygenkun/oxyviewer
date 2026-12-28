# ImageIO cancellation and pixel ownership on macOS, 2026-12-28

The [earlier 30-HIF replay](2026-12-28-browse-zoom.md#failure-trace-follow-up)
caught a superseded native session still running at shutdown. The guard
after the native call saved the copy on a canceled return. It left the
expensive sRGB draw running even when selection changed during decode.

The retained build checks cancellation inside the wrapper. The later
single-buffer trial was [withdrawn](#decision) after repeated regressions
in the immediate zoom group.

## Where the time went

A local timing build of the existing Objective-C source opener and C
ImageIO wrapper measured source open through thumbnail creation, then
the remainder through the sRGB draw. At a 6000 px limit, the first,
23rd and 24th photos produced 24 MP HDR images. Times in ms were
267 + 622, 96 + 621 and 92 + 583. The sampled RGB values were nonzero.
A restricted process returned zero samples in a few ms. We excluded
those runs and ran the native checks with normal macOS image access.
The split includes lazy work charged to drawing. It cannot isolate
hardware decode from ColorSync.

`b7de6e3` checks for cancellation after opening the source and again
before allocating the raster and drawing. Both checks run synchronously
on the calling thread. Neither the image workers nor a queued callback
retain the borrow. A blocking system call can still outlast the deadline.
Full still starts immediately, occupies its slot while running and
checks the selection again on return.

## Rapid selection

Same M1, 60 Hz display, SSD and 30 different camera HIFs as the original
report. GPUI Release, fresh profile per launch, OS caches left intact.
The reference includes the earlier post-return guard and metadata wakeup.
Alternate AB and BA for six pairs per condition. Run `gpui:perf rapid 1`
with the sorted paths and `OXY_PREVIEW_TRACE=1`. Request a new selection
every 80 ms, then 100% on the last one. The observed median interval was
83.3 ms. The loaded series ran a separate process repeatedly drawing
the same three HDR photos at 6000 px throughout both builds. This is
CPU and memory contention, distinct from an indexing or analysis job.

| Condition | Checks | Native starts per run, median | Canceled sessions | Cancellation to end, ms | Last request to native start, ms | CPU seconds | Peak RSS, MiB |
| --- | --- | ---: | ---: | --- | --- | --- | --- |
| Alone | After return | 8 | 42 | 600/1888/3077 | 210/866/866 | 13.5/16.6/16.6 | 2253/2818/2818 |
| Alone | In ImageIO | 27 | 155 | 67/301/741 | 0.8/3.6/3.6 | 8.1/8.7/8.7 | 2017/2289/2289 |
| Loaded | After return | 6 | 33 | 1355/3940/4031 | 787/1357/1357 | 13.9/15.4/15.4 | 1962/2498/2498 |
| Loaded | In ImageIO | 26 | 149 | 91/296/1094 | 4.7/27/27 | 6.0/7.0/7.0 | 1316/1549/1549 |

Triplets are nearest-rank P50/P95/max. Cancellation counts exclude the
last session, which can be closed by normal teardown. Earlier exits free
slots for more intermediate starts. The median sum of overlapping tails
per session sequence fell from 5357 to 2717 ms alone and 6605 to 2800 ms
under load. The wait column measures request to session start on the same
Core clock, including dispatch. It cannot assign that entire interval to
a particular blocker. CPU is the app's user and kernel time.

| Condition | Checks | Last viewport callback after zoom, ms in run order |
| --- | --- | --- |
| Alone | After return | 617, 450, 467, 517, 1133, 1033 |
| Alone | In ImageIO | 267, 267, 267, 300, 250, 250 |
| Loaded | After return | 667, 1767, 1150, 1500, 1583, 1150 |
| Loaded | In ImageIO | 317, 383, 350, 333, 350, 350 |

All 24 runs completed with zero dropped trace rows and zero final leases
or reads. All last zoom responses rounded to 17 ms. Focus matched viewport
to the nearest ms except loaded trial 3 with checks, when focus preceded
viewport by one frame. These frame callbacks cannot establish scanout.
Six final zooms per condition are exploratory. Keep the checks for the
reduction in stale work and admission wait. Neither reference series
reproduced the earlier shutdown failure here.

## Single draw target trial

The next comparison holds the cancellation checks fixed. A uses a native
zeroed buffer and then copies into a Vec. B reserves a fallible Vec of
the checked size, initializes all bytes, and lends that allocation to
Core Graphics. All bands join before the borrow ends. Failure, cancellation
and success have a single Rust owner. Neither implementation changes
orientation, alpha handling, sRGB conversion or sharpening.

Six alternating pairs of new processes ran the release
`hdr_preview_bands_match_serial_colorsync_byte_for_byte` test with Nikon
HLG and Canon PQ, each 4096 × 2730. Every comparison of parallel and
serial output passed. This checks band equivalence in each build.
`/usr/bin/time -l` reported peak physical footprints of 316.7–317.4 MiB
with A and 274.1–274.5 MiB with B, close to one 42.66 MiB RGBA allocation.
Maximum resident set sizes were 331.1–331.8 vs 296.1–297.3 MiB.
These counters measure distinct aspects of the same process and overlap.

The window series uses the same 30 photos and repeated delays of 0, 50,
150 and 500 ms. Each row below represents five independent launches and
150 zooms with tracing off. AB and BA alternate in each series. The
second series reverses the starting order. No missing viewport, shutdown
failure, reads or leases at exit occurred.

| Series | Storage | Peak RSS per run, MiB | CPU seconds, median | Response | Focus | Viewport |
| --- | --- | --- | ---: | --- | --- | --- |
| AB first | A | 3360, 3000, 3120, 3057, 3181 | 35.2 | 16.6/16.7/995 | 233/1067/1150 | 233/1067/1150 |
| AB first | B | 2556, 2693, 2936, 2648, 2993 | 34.8 | 16.6/16.7/257 | 217/1076/1140 | 217/1076/1140 |
| BA first | A | 3167, 3329, 2929, 3060, 2889 | 34.9 | 16.6/16.7/262 | 200/1083/1233 | 200/1083/1233 |
| BA first | B | 2627, 3198, 2862, 3136, 2915 | 34.5 | 16.6/16.7/191 | 200/1057/1233 | 200/1057/1233 |

The ready column counts Full at input. The base row includes only
selections with a drawable at input. The first selection is also in
the zero delay row. Delay, focus and viewport are in ms.

| Series and storage | Delay | N | Ready | Response | Focus | Viewport |
| --- | --- | ---: | ---: | --- | --- | --- |
| Early checks | 0 | 24 | 0 | 16.5/167.1/201.2 | 216.5/1016.5/1033.2 | 216.5/1016.5/1033.2 |
| Early checks | first | 3 | 0 | 167.1/201.2/201.2 | 967.9/1006.5/1006.5 | 967.9/1006.5/1006.5 |
| Early checks | 50 | 24 | 0 | 16.6/16.7/16.7 | 200/983.3/1000 | 200/1000/1000 |
| Early checks | base | 87 | 15 | 16.6/16.7/16.7 | 183.4/983.3/1033.2 | 183.4/999.9/1033.2 |
| Early checks | 150 | 21 | 3 | 16.6/16.7/16.7 | 283.4/500.0/566.7 | 283.4/500.0/566.7 |
| Early checks | 500 | 21 | 12 | 16.6/16.7/16.7 | 16.6/316.7/416.7 | 16.6/316.7/416.7 |
| Original | 0 | 24 | 0 | 16.5/166.9/167.9 | 199.9/1033.2/1049.9 | 199.9/1033.2/1049.9 |
| Original | first | 3 | 0 | 166.9/167.9/167.9 | 957.0/967.8/967.8 | 957.0/967.8/967.8 |
| Original | 50 | 24 | 0 | 16.6/16.7/16.7 | 200/1083.4/1283.3 | 200/1083.4/1283.3 |
| Original | base | 87 | 15 | 16.6/16.7/16.7 | 183.3/1033.2/1283.3 | 183.3/1033.2/1283.3 |
| Original | 150 | 21 | 3 | 16.6/16.7/16.7 | 283.4/466.7/500.0 | 283.4/466.7/500.0 |
| Original | 500 | 21 | 12 | 16.6/16.7/16.7 | 16.6/333.3/383.4 | 16.6/333.3/383.4 |
| AB first A | 0 | 40 | 0 | 16.5/185.1/994.9 | 249.8/1099.9/1133.2 | 249.8/1099.9/1133.2 |
| AB first A | first | 5 | 0 | 185.1/994.9/994.9 | 1035.1/1106.9/1106.9 | 1035.1/1106.9/1106.9 |
| AB first A | 50 | 40 | 0 | 16.6/16.7/16.7 | 233.3/1083.3/1150.0 | 233.3/1083.3/1150.0 |
| AB first A | base | 145 | 25 | 16.6/16.7/16.7 | 216.7/1050.0/1150.0 | 216.7/1050.0/1150.0 |
| AB first A | 150 | 35 | 5 | 16.6/16.7/16.7 | 333.3/600.0/733.3 | 333.3/600.0/733.3 |
| AB first A | 500 | 35 | 20 | 16.6/16.7/16.7 | 16.6/450/500 | 16.6/450/500 |
| AB first B | 0 | 40 | 0 | 16.5/175.6/257.0 | 283.2/1083.2/1140.2 | 283.2/1083.2/1140.2 |
| AB first B | first | 5 | 0 | 175.6/257.0/257.0 | 1029.8/1140.2/1140.2 | 1029.8/1140.2/1140.2 |
| AB first B | 50 | 40 | 0 | 16.6/16.7/16.7 | 233.3/1083.3/1116.7 | 233.3/1083.3/1116.7 |
| AB first B | base | 145 | 26 | 16.6/16.7/16.8 | 216.5/1050/1116.7 | 216.5/1050/1116.7 |
| AB first B | 150 | 35 | 5 | 16.6/16.7/16.7 | 316.7/666.7/666.7 | 316.7/666.7/666.7 |
| AB first B | 500 | 35 | 21 | 16.6/16.7/16.8 | 16.7/383.4/466.7 | 16.7/383.4/466.7 |
| BA first A | 0 | 40 | 0 | 16.5/178.3/262.3 | 233.2/1083.2/1199.9 | 233.2/1083.2/1199.9 |
| BA first A | first | 5 | 0 | 178.3/262.3/262.3 | 1000.8/1139.6/1139.6 | 1000.8/1139.6/1139.6 |
| BA first A | 50 | 40 | 0 | 16.6/16.7/16.8 | 233.3/1116.6/1233.3 | 233.3/1116.6/1233.3 |
| BA first A | base | 145 | 25 | 16.6/16.7/16.8 | 200.0/1083.2/1233.3 | 200.0/1083.2/1233.3 |
| BA first A | 150 | 35 | 5 | 16.6/16.7/16.7 | 300.0/533.4/566.7 | 300.0/533.4/566.7 |
| BA first A | 500 | 35 | 20 | 16.6/16.7/16.7 | 16.6/416.7/483.4 | 16.6/433.4/483.4 |
| BA first B | 0 | 40 | 0 | 16.5/176.2/190.7 | 299.8/1066.5/1183.2 | 299.8/1066.5/1183.2 |
| BA first B | first | 5 | 0 | 176.2/190.7/190.7 | 979.2/1071.6/1071.6 | 979.2/1071.6/1071.6 |
| BA first B | 50 | 40 | 0 | 16.6/16.7/16.7 | 216.7/1100/1233.3 | 216.7/1100/1233.3 |
| BA first B | base | 145 | 27 | 16.6/16.7/16.7 | 183.3/1033.2/1233.3 | 183.3/1033.2/1233.3 |
| BA first B | 150 | 35 | 5 | 16.6/16.7/16.7 | 316.7/533.4/633.3 | 316.7/533.4/633.3 |
| BA first B | 500 | 35 | 22 | 16.6/16.7/16.7 | 16.6/333.4/350.0 | 16.6/333.4/350.0 |

The first two builds in this table isolate the cancellation change. They
ran three pairs before testing the draw target. Immediate viewport P50
for B was higher in both later series. These 40 selections cover the
same eight photos five times. For this order, the nearest-rank median falls at the upper
edge of the faster half of these photos. The paired medians of
B minus A were −0.1 and 0.0 ms. Across the ten pairs, medians by photo
in input order were 1031, 425, 116, 225, 83, 333, 1075, 200 ms with A
and 1016, 417, 116, 200, 67, 333, 1067, 200 ms with B. Photo 13 took
up to 250 ms with A and 300 ms with B. The fixed order leaves too much
weight on a single photo to accept the result without rotating the files.

### Offscreen image and service comparison

GPUI Release camera-quality binaries from the first report
(`dec3dc1a9abe`) and the single-target trial (`ae4cc1df6a53`), identified
by their build digests. This comparison includes both cancellation and
storage changes. One new temporary profile per file, alternating first
build by file index. Local SSD used 30 camera HIFs. SMB used the first
30 HIFs in filename order from the existing network fixture. OS and
server caches remained enabled. The two folders contain different files.
Every pair produced identical PNGs for all three 32 × 32 samples and
the Full Metal crop across tile boundaries. Each crop also matched its
own CPU pixels. This does not compare every pixel of every original.

| Volume | Build | Peak RSS MiB | First thumbnail | First preview | Repeat preview | CPU Full delivery |
| --- | --- | --- | --- | --- | --- | --- |
| SSD | Earlier | 884/1537/1973 | 144/195/196 | 389/479/536 | 4.6/4.9/5.2 | 360/1115/1131 |
| SSD | Trial | 770/1311/1755 | 142/156/195 | 382/531/540 | 4.6/4.9/5.0 | 350/1126/1174 |
| SMB | Earlier | 1201/1208/1209 | 10/254/265 | 420/464/464 | 4.7/5.6/6.7 | 281/287/312 |
| SMB | Trial | 1078/1087/1090 | 10/253/270 | 419/471/876 | 4.7/4.8/6.4 | 272/297/330 |

All 60 pairs had lower RSS with the trial. All 120 repeats reused the
preview. Full includes CPU assembly and validation. None of the times
above measure a visible zoom. The 876 ms first preview was retained
even though six further alternating pairs on the same SMB file gave
405, 410, 402, 409, 407, 408 vs 418, 404, 416, 403, 412, 405 ms.
On the slowest local trial preview the corresponding times were
412, 388, 382, 397, 389, 392 vs 383, 405, 393, 391, 392, 404 ms.
No cause was assigned to the isolated slow sample.

The eight orientation controls passed. The larger camera set passed
23 of 27. The four earlier color failures had the same RGB MAE to two
decimal places. These were 2713.RW2 (4.22), 4915.ARW (5.44),
_PAN0301.HSP (4.36 native and 5.07 Full) and DSC_0090.NEF (24.77).
No thresholds changed. An initial GPUI quality invocation lacked the
snapshot output directory. After creating it the suite completed with
136 snapshots and zero calibration mismatches.

### Decision

Keep the two early cancellation checks and the nonblack fixture assertion.
Remove the single-target trial from production. In four more rapid pairs,
last viewport times with A were 250, 283, 283 and 283 ms. B took 317,
317, 283 and 283 ms. In the two longer series the immediate-zoom
P50 increase repeated despite reversing the launch order. The absolute
RSS reduction and the matched-photo comparison are encouraging but
insufficient to waive a zoom condition. The planned rotation of the
ordered inputs and expansion of the rapid series stopped at the macOS
lock check. No measurements were inferred for those runs.

The A/B tables document an experiment. The retained path still copies
a successfully drawn raster into Rust after checking cancellation.
Its native raster guard releases a late result without making that copy.
The early checks can skip the draw for an obsolete request. Neither
the memory reduction from B nor a guaranteed shutdown time is claimed
for the retained build.

## Retained implementation

After withdrawing B, repeat the offscreen comparison against the same
earlier build. The retained quality binary has digest prefix
`efcc0f6eacce`. Three rounds each used the same 30 photos on each
volume, alternating first build per photo and reversing the order in
round two. All 180 pairs matched on the sampled images and the Metal
crop. All 360 second previews reused their result. The additional
rounds were triggered by the first SSD Full median difference.

| Volume | Round | Earlier Full ms | Retained Full ms | Paired change P50 ms | Earlier first preview ms | Retained first preview ms |
| --- | --- | --- | --- | ---: | --- | --- |
| SSD | 1 | 369/1120/1135 | 412/1128/1147 | +3.0 | 357/528/536 | 355/478/485 |
| SSD | 2 | 373/1154/1185 | 419/1110/1146 | +2.4 | 357/480/481 | 367/486/494 |
| SSD | 3 | 385/1158/1190 | 382/1118/1196 | +2.4 | 393/516/522 | 381/484/488 |
| SMB | 1 | 285/293/299 | 287/320/326 | +4.3 | 411/436/490 | 409/438/442 |
| SMB | 2 | 284/297/330 | 290/302/312 | +3.7 | 410/429/432 | 413/442/444 |
| SMB | 3 | 287/309/328 | 288/314/345 | +4.1 | 409/442/483 | 413/438/439 |

Full includes CPU assembly before GPU readback. Triplets give nearest-rank
P50/P95/max. The paired column takes the median after subtracting the
earlier timing for each file. The difference of the two group medians is
sensitive to files near the middle changing order. The large SSD median
difference disappeared on the third round. Paired differences remained
positive on both volumes. The SMB P95 was also higher in all three
rounds. These comparisons leave a possible small service regression
open. They do not isolate individual calls in ImageIO or establish a
change to visible zoom. The retained build's peak RSS across all photos
was 1974 MiB on SSD and 1214 MiB on SMB, within 1 MiB of the earlier
peaks on these files.

The eight orientation controls passed again. The separate 27-input
window fixture in the offscreen check retained the same four color
failures and values. For its 19 camera photos, first P95 in ms was 18.91
for metadata, 419.07 for thumbnails, 563.57 for preview and 2033.88 for
Full. Repeat P95 was 0.24, 5.35 and 6.36 ms for the first three. This
small, deliberately mixed scope does not determine the manifest budgets.

## Complete camera manifest

On the same M1 and SSD, run the [pinned camera checks](../../tests/cameras/README.md)
with `--pinned`, `--full` and `--enforce-budgets` using disjoint batches
of at most 50 files. The order was HEIF, the six large JPEGs, the
remaining large photos, the remaining JPEGs and finally the rest of
the manifest. The 1040 camera cases took 1697 seconds, including
reference generation and GPU readbacks outside the measured calls.
No concurrent build. Each invocation checked its release digest.
`latency.py --scope all --enforce` verified the complete union, including
files with color failures, against the [service limits](../PERFORMANCE.md#camera-service-budgets).
All 19 P95 limits passed. The independent HEIF, JPEG and large scopes
also passed. No preview exceeded the per-file 800/150 ms limits.

Times are milliseconds, nearest rank. The prior column uses
[the December 25 release](2026-12-24-camera-integration.md) with digest
prefix `ceb3a2fa1ed3` and the same file hashes. It provides historical
context. The two runs differed in time, order and machine load and do
not establish the effect of a specific change. The last column counts
individual observations above the P95 target.

| Service | N | Limit | Prior P95 | Retained P50/P95/max | Above |
| --- | ---: | ---: | ---: | --- | ---: |
| first.metadata | 1040 | 8 | 5.49 | 1.86/5.25/22.83 | 19 |
| first.thumbnail | 1040 | 180 | 163.26 | 18.50/152.48/556.04 | 34 |
| first.preview | 1040 | 450 | 386.07 | 163.70/363.44/747.05 | 18 |
| repeat.metadata | 1040 | 1 | 0.06 | 0.03/0.05/0.82 | 0 |
| repeat.thumbnail | 1040 | 4 | 2.64 | 1.12/2.60/5.34 | 1 |
| repeat.preview | 1040 | 10 | 5.22 | 4.52/5.18/8.48 | 0 |
| raw.first.metadata | 535 | 6 | 3.31 | 1.80/2.96/4.16 | 0 |
| raw.first.thumbnail | 535 | 65 | 54.59 | 17.62/53.59/156.91 | 1 |
| raw.first.preview | 535 | 300 | 263.26 | 133.09/256.12/433.31 | 10 |
| jpeg.first.metadata | 271 | 12 | 9.28 | 2.94/8.88/22.83 | 5 |
| jpeg.first.thumbnail | 271 | 250 | 219.54 | 49.65/218.72/556.04 | 11 |
| jpeg.first.preview | 271 | 500 | 423.02 | 204.33/427.90/747.05 | 9 |
| heif.first.metadata | 47 | 6 | 2.16 | 1.58/2.04/15.61 | 1 |
| heif.first.thumbnail | 47 | 200 | 180.14 | 136.84/173.96/198.54 | 0 |
| heif.first.preview | 47 | 600 | 618.76 | 363.44/457.17/487.21 | 0 |
| single.full | 995 | 1500 | 1204.80 | 246.72/1157.14/10827.39 | 18 |
| paged.first | 45 | 4500 | 3037.03 | 2172.25/2993.88/6287.03 | 1 |
| paged.scan | 45 | 7000 | 5547.82 | 4012.02/5485.44/9616.08 | 1 |
| paged.region | 339 | 500 | 469.36 | 257.51/449.31/601.38 | 7 |

`1865.RAF` took 10.83 s for single-surface Full. `7724.RW2` had the
slowest first page and complete scan. These CPU deliveries do not
measure the first clear viewport. The separate user-visible zoom
requirements remain open.

The strict check passed 743 photos. All 297 failures were present on
the same files in the historical report, with the same error messages.
They comprised 292 RAW and five HSP inputs. There were 295 Full color
failures and four HSP region failures, with two overlaps. Dimensions,
orientation, capture metadata, delivery path, tile counts, Full,
preview and thumbnail RGB errors agreed across the two releases.

### Native detail and camera color

The initial pass lacked system and LibRaw reference measurements for
developed photos. Run the documented `--system-raw` comparison on the
312 developed RAWs and five HSPs. Include `--libraw-reference` in the
batches with the three fallback inputs. Use the same binary and fixture
hashes. Replace complete records only in the evidence report. No times
from the second pass enter the latency table. Builds and tests ran
concurrently during part of the reference pass.

| Independent checks | Passed | Failed |
| --- | ---: | ---: |
| Strict camera and FFmpeg colors | 743 | 297 |
| Same-file region, retaining the FFmpeg HSP reference | 1036 | 4 |
| Rendering against the selected development or conversion path | 1040 | 0 |

`evidence.py` returned failure for four HSP patches, `_PAN0301.HSP`,
`_PAN0766.HSP`, `P1034889.HSP` and `P1035080.HSP`. `rendering.py`
compared 393 embedded JPEGs, ten embedded PQ grids, 271 primary JPEGs,
47 primary HEIFs, two TIFFs, 309 ColorSync RAWs, five ColorSync HSPs
and three LibRaw fallbacks. The maximum channel MAE in the rendering
comparison was 1.707 for the sampled frame and 1.911 for the region.
The camera errors, patch coordinates, Metal edge measurements and
available system and LibRaw comparison errors matched the December 25
report. No error was waived in the strict check.

A region spans up to 512 × 384 pixels. Some references share the
underlying decoder. Passing the rendering check cannot establish
pixel equality across the entire image, a match to in-camera color or
a correct transition on the display.
