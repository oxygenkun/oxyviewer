# GPUI zoom during a selection change or memory pressure

Tests on Apple silicon with isolated profiles and local camera files. The
starting tree was `36636c14`. Each check below names what it can measure.

## Cancelling a RAW neighbor during lookup

An embedded Full for the previous selection and the newly selected Preview
serialize extraction for the same file. If the background worker was waiting
for the disk index after taking the extraction lock, it could start LibRaw
even though the selection had already cancelled it.

Hold the cache file lock, wait for the worker to own the extraction lock,
cancel the neighbor, then release the cache lock. Both the empty ARW control
and a private copy of `2043.ARW` recorded a source start before the fix.
Both now return cancellation without a source start or a cache entry and
release the extraction lock. The following foreground request reads the
1616 × 1080 embedded Preview of the same camera file. The two Release cases
took 0.05 s after compilation.

```sh
cargo test --locked --release -p oxy-media --lib -- cancelled_embedded_lookup --include-ignored
```

A cache hit still goes through normal delivery. A miss rechecks cancellation
before extraction, and an already running extraction rechecks on return
before metadata work or recording a failure. This test counts avoided work.
It does not time an interruption inside a native call.

## Measuring the shared cache

Replayed existing Release logs with `tests/perf/gpui-zoom-report.mjs`.
For each offscreen frame, the recent Preview and neighbor counts come from
the same lock acquisition. The report keeps both from the frame with their
largest sum. The combined peak of all six pixel owners is a separate event.

| Replay | Selection at shared peak | Recent bytes | Neighbor bytes | Shared bytes | Sum of separate maxima |
| --- | ---: | ---: | ---: | ---: | ---: |
| Zoom, d4 | 8 | 268,394,496 | 0 | 268,394,496 | 348,241,920 |
| Slow tour, far b1 | 1 | 33,619,968 | 162,521,088 | 196,141,056 | 229,699,584 |

In the first replay the sampled shared peak left 40 KiB under the 256 MiB
limit. The largest sampled total across all six owners came at selection 27.
These observations omit allocations between samples and exclude temporary
decoder storage and GPU memory.

The window footer provides a separate registry high water mark for encoded
payload lengths. A saved window run reported 2,541,959 bytes. All six
[mixed window sessions](2026-12-29-native-browse.md#mixed-window-milestone)
reported 307,004 bytes each. Comparing those 180 selections against archived
JSON after removing only the new registry and neighbor producer fields gave
identical results. Missing registry data stays absent, distinct from a
measured zero. File-backed entries do not contribute payload bytes.
