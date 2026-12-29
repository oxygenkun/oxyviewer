# GPUI delivery and cancellation

## Returning during automatic tag warming

Two isolated Core reproductions at `b55b3b2b` failed before the fix.
With the worker between photos of A, visiting B and immediately
requesting A again left no pending work. A worker that had observed
cancellation could mark a partial pass complete. The queue regression
now checks uninterrupted repeats, replacement, return and a different
revision at the same path.

For the second case hold a real worker behind a foreground read. Give
B a single JPEG with one embedded keyword and request the previously
completed A before lifting the guard. The old worker still imported
one keyword from B. The new worker exits with zero imports and keeps
the completed revision of A. Cancellation and the completion check
use the same queue lock. Reads and commits stay outside it.

Both cases exercise Core's replacement API directly. Hosts that
explicitly stop warming between visits can avoid these interleavings.
These tests establish which work runs. They do not measure how often
the race occurred during interactive browsing.

```sh
cargo test --locked --workspace --features oxy-core/contracts --lib -- \
  returning_to_an_interrupted_warm returning_to_a_completed_warm
```
