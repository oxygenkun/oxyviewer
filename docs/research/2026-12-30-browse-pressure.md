# Browsing during zoom and playback

## Replacing a WebView zoom hold

Use the sequential directory worker and fake timers in
[`BackgroundPreviewPreloader.test.tsx`](../../apps/desktop/src/components/loupe/BackgroundPreviewPreloader.test.tsx).
Hold dispatch for a zoom, let the first candidate reach dispatch, then
release and reacquire the hold in one layout. At `4b723d9f`, the worker
was still awaiting the old promise. It submitted the candidate before
the replacement released it. Replacing the folder then submitted both
the old and new candidates. All three regression cases failed.

Now hand ownership of the same promise to the new layout. Run cleanup
after the synchronous layout work and check the owner again. The first
candidate remained pending through 499 ms and ran once at 500 ms even
when ownership changed at 400 ms. Changing folders during the pause
sent only the new candidate. Existing thumbnail loads can finish.

The ten directory tests and five focused loupe checks passed. The
desktop type check, 884 frontend tests and production build passed.
This verifies dispatch with simulated timing. The earlier
[RAW window measurements](2026-12-29-grid-work.md#directory-warmup-during-webview-zoom)
did not exercise the synchronous handoff.

## Metadata behind a standalone player

Standalone playback returns from rendering before building the grid,
loupe or inspector. Deliver a rating update and a selected-photo
metadata projection on separate UI turns. The isolated GPUI test
observed two viewer notifications at `4b723d9f` while the player
covered the workspace. Suppress only the metadata redraw for this
state. The same test now observes zero notifications, the updated
rating and revision, and the dirty summary entry. Escape issues one
refresh. A gallery player still allows a metadata refresh.

Run the [six focused checks](../PERF_E2E.md#网格与胶片栏快速检查)
with `quality-check`. They passed in 0.62 s after compilation.
The separate Release Metal run passed 40 edge checks and received three
video frames. These tests measure notifications and check rendering.
They do not establish a frame-rate improvement.
