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
