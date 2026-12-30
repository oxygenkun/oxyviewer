# GPUI burst pages and zoom comparisons

Local macOS arm64, SSD, ordinary Release at 34db9012 with the same
pre-existing workspace edits in both builds. A precedes the burst and
input comparison changes. B includes both. Each window used a separate
temporary profile. The OS file cache remained in place. The zoom runs
used preview and lease tracing, scale 1 and a 16,666,667 ns refresh
interval. Times below are application callbacks in ms. No GPU
presentation or system pressure measurement was made.

## Updating the grid after a burst page

With grouping enabled, accepting a page containing a burst used to
filter every loaded index against the membership map. Only the open run
and the new page can change. Locate that interval in the collapsed grid
by its first and last snapshot indices. Splicing the filtered entries can
still move the unscanned tail. Creating the first collapsed list still
requires copying the visible order.

The [Release check](../PERF_E2E.md#网格与胶片栏快速检查) starts with
100,000 ordered indices and one collapsed pair. Each of 32 consecutive
64-entry pages adds another pair. Alternate the full rebuild and the
page update. Check all resulting indices for equality after each step.
Only time the index update, excluding group discovery and rendering.

| Load | First, full / page | Median, full / page | Maximum, full / page |
|---|---|---|---|
| Workspace compilation in progress | 1.133 / 0.019 | 1.783 / 0.020 | 8.579 / 0.153 |
| Same test binary after compilation | 1.142 / 0.019 | 1.390 / 0.016 | 3.344 / 0.019 |

Every update agreed and took less time on the page path. The tests also
cover sparse filtered indices, a first group after an empty page, newly
appended photos, expansion, selection and hiding a member. Keep the
change. The measurement covers one part of processing a page, so it
does not establish a frame budget for the whole interface.

For a separate scrolling check, copy the first 36 camera fixtures in
filename order ending in `.JPG` below 10 MiB each. Run B then A.
First grid callback A / B was 136.65 / 133.24, warm completion
1119.90 / 1149.91, hot scroll P95 16.69 / 16.69 and maximum
16.70 / 16.76. Both retained 36, with zero repeats, errors, intervals
above 50 ms or outstanding reads and UI leases. This small folder
does not exercise the 100k first-page budget.

## Leaving during an input comparison

After checking the identity, Full used to compare the whole neighbor
input before checking cancellation. Check first and after each matched
chunk of at most 1 MiB. Identical immutable allocations need no scan.
Keep the independent lease and recheck the selection and producer before
registering a waiter. Only a successful claim can replace Full's input.

The deterministic test uses two separate 2,097,153-byte allocations.
A switch at the first boundary skips 1,048,577 bytes on each side. Also
check cancellation before comparison and at the final boundary, a
different last byte, a shorter input and the same allocation. This
bounds stale comparison work. It does not measure disk I/O or prove a
reduction in RSS.

Run the [short D850 tour](../PERF_E2E.md#网格与胶片栏快速检查) in AB
then BA order. All four inputs preceded layout and had a thumbnail.
Focus and viewport callbacks coincided.

| Visit | Response layer size, pt | D850 path | Response | Focus and viewport | Peak RSS, bytes |
|---|---|---|---:|---:|---:|
| A1 | 574 × 480 | Foreground decode | 16.57 | 783.25 | 874725376 |
| B1 | 574 × 480 | Joined neighbor | 16.57 | 233.23 | 859914240 |
| B2 | 574 × 480 | Direct strips | 16.60 | 99.93 | 780386304 |
| A2 | 574 × 481 | Joined neighbor | 16.61 | 216.59 | 951173120 |

Both joins transferred a 71,150,465-byte input's decoded pixels from
selection 3 to 4 without another foreground decode. A1 started its own
625.995 ms decode. The second pair also differed by one point of window
height. Neither pair establishes a handoff speedup.

### Four JPEGs at 100 percent

Run `zoom 1` on Sony RX0, RX0 II, Canon 800D and GFX 50S II. Each cell
shows response / focus and viewport. Requested delays are shown below.

| Visit | Window, pt | RX0, 0 | RX0 II, 50 | 800D, 150 | GFX, 500 |
|---|---|---|---|---|---|
| A1 | 1080 × 720 | 154.68 / 304.68 | 16.68 / 266.66 | 16.69 / 350.02 | 16.66 / 366.65 |
| B1 | 1080 × 721 | 137.44 / 315.56 | 16.64 / 266.65 | 16.68 / 333.34 | 16.65 / 383.33 |
| B2 | 1080 × 720 | 164.87 / 431.55 | 11.13 / 377.81 | 16.63 / 349.97 | 16.66 / 383.36 |
| A2 | 1080 × 721 | 390.78 / 574.11 | 16.65 / 199.98 | 16.67 / 350.00 | 16.66 / 349.99 |

Both chronological pairs failed the new display check. Pair A1 with B2
and A2 with B1 by recorded size for diagnosis only. In B2 the neighbor
read was cancelled after 6,291,456 of 10,917,858 bytes, before any
comparison. RX0 II then decoded in the foreground for 346.754 ms.
A2 and B1 both joined. The neighbor worker took 258.419 and 311.858 ms,
respectively. Full waited 164.145 and 219.778 ms from bytes to pixels.
This includes waiting for the producer. There is no separate byte
comparison timer. Keep the slower B1 viewport open for matched repeats.

GFX had a separate input read in all four runs and no observed handoff.
In the 720 pt group B2's decode took 20.968 ms longer. At 721 pt B1
received input 16.62 ms earlier and started decoding 16.585 ms later.
Keep both slower viewports. The first photo also varied in both
directions. No general zoom improvement or milestone clearance follows.

All eight zoom and tour windows ended with zero UI leases, reads and
trace drops. The largest recorded preview callback was 546.42 ms.
RX0 II had no separate preview callback in the four JPEG runs. A
separate GH7 and RX0 II smoke window returned both metadata records and
preview callbacks at 166.92 and 396.66 ms, within the 800 ms cold budget.
Each file opened once and shutdown returned both lease counts to zero.

## Replaying the JPEG comparisons

The [paired report](../PERF_E2E.md#选择后立即放大) now separates an
independent Full input from validation of shared bytes even on a Core
hit. Keep the original input time, foreground decode interval, Fit
JPEG decode and bytes-to-pixels wait separate. The first new tour
exposed a `0x0` input viewport parsed as a hexadecimal number. Preserve
the literal field, accept the older numeric zero and verify both input
and response sizes before pairing. A refresh period of `unknown` cannot
establish a particular frame rate.

Reuse 22 earlier windows without relaunching the viewer. The five
[eleven-photo pairs](2026-12-30-gpui-focus.md#startup-and-a-single-executable-check)
and six [four-photo pairs](2026-12-30-gpui-foreground.md#switching-only-the-read-guard)
gave 55 and 24 paired operations, respectively. Recomputing after file
loading took 39 and 12 ms. These older files lack the new viewport
measurements. They are diagnostic evidence only.

* GH7 had three read-to-shared pairs and two read-to-read pairs.
  The three slower Fit decodes took 314.085, 308.898 and 230.197 ms.
  The first visible-priority thumbnail job started 209.840, 156.412
  and 144.926 ms into Fit decode. The other seven Fit decodes finished
  within 65.037 ms. The response preceded the foreground Full decode
  in all three slow cases. Changing Full admission cannot explain the
  initial delay. The cause remains open.
* RX0 II in the four-photo runs joined on both sides only in pairs
  3, 4 and 6. No second foreground decode duration should be inferred.
* GFX pair 4 reproduced the Fit decode of 449.693 ms. The 800D in pair
  5 used shared bytes and took 353.254 ms for foreground Full decode.
  Keep those stages separate from the cost of reading the input.

No changes to prefetch distance, Full admission, thumbnail priority or
the 24 MiB delivery queue. These checks do not qualify 120 Hz, Windows,
system pressure recovery, network storage or sustained mixed workloads.
