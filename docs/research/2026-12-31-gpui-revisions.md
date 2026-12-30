# GPUI selection counts, mark delivery and tile release

Local macOS arm64, SSD, scale 1, 16,666,667 ns refresh interval. Start
from 6911f0bd with the same pre-existing workspace edits. Use separate
temporary profiles and leave the OS file cache in place. Times are in
ms. Real windows record preview and lease traces. Response, focus and
viewport times end at GPUI callbacks. GPU presentation and physical
memory pressure were outside this check.

## Filtered selections

An edit can change the session revision while the visible list stays
short. On the next summary or count, visit the visible indices and
check selection membership if that list is shorter. Otherwise keep
searching the sorted visible list for each selected index. The
inspector still aggregates only the intersection. This change does
not reorder targets of batch commands.

The [Release check](../PERF_E2E.md#网格与胶片栏快速检查) selects 100,000
synthetic paths and keeps every thousandth path visible. Change one
rating before each of 32 comparisons. Alternate the previous count
loop and the new status count including the cache update. Verify all
counts are 100 and all 32 queries missed the cache. This isolates the
count from filtering, tag aggregation and paint.

| Count path | First | Median | Maximum |
|---|---:|---:|---:|
| 100,000 binary searches | 0.484833 | 0.466375 | 0.493083 |
| 100 selection lookups | 0.012917 | 0.001084 | 0.012917 |

All 32 queries took less time. The one-frame filter budget still
requires a full frame measurement.
