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

## Cancelling JPEG Fit between strips

The previous four-strip resize ran to completion even after a switch.
A regression check changes selection after the caller finishes its inner
strip. The outer strip used to contain the input color. It now stays
untouched and the caller returns cancellation after joining the helper.
The helper reads a shared stop flag. The caller alone invokes the
cancellation callback, which can use thread-local state.

In an isolated Release test, decode each camera JPEG once and call the
strip resize in complete, cancel, cancel, complete, complete, cancel order.
The stop check changes on its second call. Temporary test counters recorded
each completed strip and the resizer's internal buffer capacity. The timer
includes destination allocation and the helper join. Pixel comparisons,
decoding, orientation and color expansion are outside the timer.

| Camera JPEG | Complete, ms | Cancelled, ms | Internal bytes per resizer |
| --- | --- | --- | ---: |
| Nikon Z50, 5568 × 3712 | 53.872 / 52.293 / 52.629 | 26.940 / 26.713 / 26.797 | 11,421,045 |
| Canon EOS R6, 5472 × 3648 | 52.497 / 52.075 / 55.145 | 27.338 / 26.579 / 30.797 | 11,224,413 |

All six complete runs wrote four strips and matched the serial filter
byte for byte. All six cancellations wrote two. A helper can start a
third strip before the caller observes cancellation. Buffer capacity
was unchanged within each camera. The readings exclude the shared input
and output and do not establish a process memory reduction.
Removed the counters before the ordinary Release camera checks.

```sh
cargo test --locked --release -p oxy-media --lib -- jpeg_fit --include-ignored --test-threads=1
```
