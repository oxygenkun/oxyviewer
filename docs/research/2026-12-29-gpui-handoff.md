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

## Matching cached branches during a tag scan

The manual scan already builds a set of direct children from stored
snapshots and index rows. Remove listed children from this set in one
pass and stop at an empty set. This avoids a linear search through the
listing for every cached branch. Processing a remaining candidate still
requires the independent-root, missing-path and transaction checks.

An optimized standalone Rust driver on the same M1 timed the two loops
with 10,000 synthetic children under one root in reverse listing order.
All were present in the prebuilt candidate set. Clone it outside the
timer, use a fixed hasher and the same atomic cancellation check, then
alternate AB, BA and AB. Both paths returned zero candidates. Elapsed
times in µs were 1,538,668 → 520, 1,472,666 → 577 and 1,489,784 → 527.
This includes destroying the set. It excludes enumeration, SQLite, file
I/O, metadata work and the rest of the scan.

The two `browse::snapshots::tests::tag_scan_` tests use an isolated
database. They cover a listed child removed after enumeration, a
reappearing branch, a similarly named missing branch, nested snapshots,
an offline independent root, early exit and cancellation.
