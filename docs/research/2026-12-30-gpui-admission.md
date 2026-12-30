# GPUI thumbnail admission and Full priority

Local M1 Mac mini with 16 GiB of memory. The starting version was
`754484f4`. Use isolated application state throughout.

## Wheel input before a portrait has dimensions

In WebView, zoom to 1.25× around a point 160 CSS pixels below center.
Pan horizontally by 10 pixels while the photo dimensions are still
unknown. A placeholder for a landscape image used to clamp both axes.
Keep the input offset until a usable layout arrives. Once the bounds
are known, clamp immediately so reversing a drag at an edge still
moves the photo.

Run the actual Loupe component in a nonpersistent WKWebView with
isolated delivery. Fix the stage at 888 × 656 and its content at
800 × 600, then supply 4000 × 6000 metadata after both wheel events.
The two Vite builds used the same controlled layout and metadata,
with queries held and the filmstrip and person overlays stubbed.
Both resolved to 500 × 750. The applied translation changed from
(0, −5.333333) to **(0, −40)**, preserving the vertical anchor. This
is a layout check without a Tauri process or an image decode.

Two new component cases failed on the old code. The second lost
both early horizontal pans, 60 and 30, before layout. The updated
selection retains 90 pixels or zero after a switch. At the measured
edge, reversing 20 pixels moves 356 to 336. The three related test
files passed 84 tests in 0.95 s. TypeScript and the desktop build
passed. Vite still reports a large bundle.

## A selected Full joining after dequeue

Two ordering problems had deterministic reproductions without timing
an OS thread.

- Queue A and B at the same priority. Cancel an obsolete consumer of
  A. The queue used to give the replacement A a new sequence and start
  B first, even though no waiter matched. Check membership before
  updating the pending entry. A now starts first. Early cancellation
  still fences a later admission of the obsolete consumer. Explicit
  schedule changes and actual withdrawals retain their behavior.
- Take an 8 × 4 PNG from the Full queue, then add a Loupe consumer
  before entering media. Previously both consumers received the same
  projection but the only media call ran at the old background priority.
  The foreground gate stayed idle. The worker now samples the live
  Full waiters under the same request lock it already takes for the
  revision and token. The first call, its trace and foreground protection
  share that priority. The regression observes the foreground gate
  and the same validAt for both replies.

Sample again when delivering an interim. Compare against the original
dispatch, so a temporary promotion can expire. A withdrawal before
the first call leaves the original background producer running.
A withdrawal between calls releases the temporary foreground guard.
A join after native entry cannot change that call's priority. The
next call can use it without restarting or losing other waiters.
Ordinary Preview retains its dispatch priority.

The ten preview worker cases ran in 3.71 s, including the D850 checks
for a rejected interim and a real Full upgrade. Use the four targeted
[queue checks](../PERF_E2E.md#网格与胶片栏快速检查) for
iterations that do not change native delivery.
