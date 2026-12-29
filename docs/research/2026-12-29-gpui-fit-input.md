# GPUI zoom before the first photo and cancellation during a switch

Local Apple Silicon Mac, 29 December 2026. Starting revision `dfbf3e14`.
Release builds use the same native inputs and the existing worker limits.
The lock and filter checks isolate single stages. The GPUI replays below
measure application callbacks on the local SSD with a warm OS cache.

## Waiting for the same source

While another request owns a source, start one waiting worker, observe its
first cancellation check and release the source after a short hold. Time
from immediately before release to acquisition with a monotonic clock.
The old code slept for 25 ms after an unsuccessful try. The scheduler can
resume a sleeping thread later than requested.

Three pairs of fresh Release test processes ran in AB, BA, AB order.
Values are individual waits in microseconds. A uses the previous loop.
B waits on the mutex with the existing cancellation interval as a timeout.

| Requested hold | A | B |
| --- | --- | --- |
| 1 ms | 33,697 / 33,525 / 33,503 | 7 / 7 / 5 |
| 5 ms | 18,150 / 21,033 / 27,492 | 11 / 10 / 5 |
| 10 ms | 20,005 / 18,149 / 19,999 | 9 / 8 / 6 |

A separate deterministic test changes the selection between the waiter's
first check and acquisition. A returned a live guard. B drops it and
returns cancellation. The same source remains available after a panic.
The empty RAW control and the private copy of `2043.ARW` still skip a
cancelled extraction and let the next reader proceed. The handoff probe
measures no I/O, decoding or time inside a native call.

```sh
cargo test --locked --release -p oxy-media --lib -- source_lock_handoff \
  waiting_for_source_lock file_lock_ cancelled_embedded_lookup \
  --include-ignored --nocapture --test-threads=1
```
