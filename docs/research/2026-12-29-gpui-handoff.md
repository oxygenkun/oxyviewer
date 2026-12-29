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

## An interim RAW neighbor

GPUI previously forgot the neighbor subscription on the first reply.
An embedded interim reply still owns a place in the Core Full queue.
The worker can continue to develop sensor detail under that ID after
the temporary resource has been released. Keep the existing ID until
the selection or its prefetch settings change. A concurrent reset must
never be undone by a late reply.

With the local 2043.ARW and a fresh profile, a cache-only lookup missed.
The ordinary GPUI neighbor lookup produced a 1616 × 1080 interim image.
A second request joined the active upgrade. Changing the grid selection
without changing the Full epoch reduced its subscriber count from two
to one. The remaining request received a satisfied 7952 × 5304 sensor
image at the original revision. The isolated debug check took 1.27 s.
The fast reset test also covers cancellation before admission and a
separate ID for the same path. Neither result proves a native call can
be interrupted or a sensor slot reused before that call returns.

```sh
cargo test --locked --workspace --features oxy-core/contracts --lib --bin oxyviewer-gpui -- \
  switching_after_raw_neighbor_interim --ignored --test-threads=1
```
