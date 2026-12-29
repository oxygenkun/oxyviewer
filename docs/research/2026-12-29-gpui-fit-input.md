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

## Changing the zoom mode before layout

With a source of 8000 × 6000 at 10% Fit, zoom by 2 around a point
(80, −60) logical pixels from the center and switch to Actual. When
the size arrived after the input, the previous implementation produced
(0, 0). The same input after layout produced (−400, 300).

Preserve the first offset in Fit units through the change of mode.
Apply the 400% limit using the source dimensions, then resolve later pan
and step deltas once. Both orders now agree for Actual and 75%, including
an intervening thumbnail, a capped step, and a source smaller than Fit.
Resetting before layout discards the pending transform. A separate
gesture test keeps a pending Space action and its 20% focus target
through zero, rounded-to-one and cancelled pinch events. Nonzero gesture
start and end deltas still apply at the configured sensitivity.

```sh
cargo test --locked --workspace --features oxy-core/contracts --lib --bin oxyviewer-gpui -- \
  switching_from_relative_to_pixel_zoom loupe::scroll::tests::
```
