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
