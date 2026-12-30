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
