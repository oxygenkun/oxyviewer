# Native browsing under foreground load

These are targeted comparisons on the same Apple silicon Mac. The
baseline is `6bfd8e5b`. Each run starts a new process with its own
data and cache directories. OS caches remain warm. All times are in
milliseconds unless otherwise specified. Small sets show the individual
observations. They cannot establish the full release matrix.

## A root arriving between index commits

The [earlier idle check](2026-12-29-gpui-window.md#another-root-before-idle)
covered a root that had finished writing. A different delay occurred
while the first root still had a partially written listing. Each busy
turn committed a slice, skipped the inline discovery check and put the
same writer ahead of the new root.

Give one pending root a discovery turn after a buffered write, then
resume asset work even if discovery failed or was cancelled. Both the
inline and separate paths count runnable plans. Allow one discovery
beyond the two listing slots. Scans parked for final cleanup keep their
IDs without blocking discovery. The foreground gate, two-listing limit,
commit boundaries and idle FIFO remain in force.

Use the Release Core libraries linked for GPUI. Start 36 distinct local
JPEG Full requests 80 ms apart. Resolve, materialize and release each.
Register A after read 1. To exercise directory scale, make 1,025 names
in A using links to a private copy of one photo. B has a different
photo. After read 5, sample index progress on each read until observing
the first committed assets, then add B. Capture both directory events
and final counts. Run AB, BA, AB.

| Observation | Baseline | With discovery turn |
| --- | --- | --- |
| Assets seen in A at registration of B | 163, 161, 167 | 256, 172, 162 |
| Registration of B to its tree event | 1909, 2022, 1984 | 559, 562, 622 |
| Start to both indexes complete | 3116, 3125, 3113 | 3116, 3116, 3115 |
| Foreground read P50 / P95 / max, 108 per side | 6.85 / 18.35 / 35.47 | 6.69 / 17.30 / 32.95 |

Each run reported 1,025 and 1 assets, zero read and UI leases and
successful shutdown. This measures earlier availability of the second
tree. Total completion still depends on the last foreground read. The
driver does not upload textures or measure frame intervals.

The worker tests reproduce the old ordering, verify both admission
paths, resume the existing scan after a failed or cancelled discovery,
and check that a file added after enumeration stays out of the snapshot.

```sh
cargo test --locked --workspace --features oxy-core/contracts --lib -- \
  new_root_gets_a_turn discovery_turns_are_bounded
```
