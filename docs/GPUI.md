# Experimental GPUI viewer

[Build and launch GPUI](../CONTRIBUTING.md#experimental-gpui-viewer).
GPUI shares the Tauri library, tags, Core settings and preview cache by default.
Use **Settings → General → Language** to switch between Simplified Chinese and English.

## Browse and select

Use Command on macOS and Control elsewhere. Press F1 for the shortcut guide.

| Task | Default controls |
| --- | --- |
| Open photos / add a library folder | Cmd/Ctrl+O / Cmd/Ctrl+Shift+O |
| Search filenames and tags | Cmd/Ctrl+K or Cmd/Ctrl+F |
| Switch to Grid / Loupe | G / E or Enter |
| Move through photos / extend the Grid selection | Arrow keys / Shift+Arrow |
| Toggle one photo / select all matches | Cmd/Ctrl+click / Cmd/Ctrl+A |
| Clear or set a rating | 0–5 |
| Pick / reject / clear a flag | P / X / U |
| Fit / view at 100% | Cmd/Ctrl+0 / Cmd/Ctrl+1 |
| Toggle sidebar / inspector | Cmd/Ctrl+B / Cmd/Ctrl+I |
| Open settings / toggle full screen | Cmd/Ctrl+, / F11 |

Adding a folder registers it for indexing. Removing the registration keeps
files on disk. **Deleting the directory affects the files themselves.**
To browse without registering, launch with `--folder`. Press F5 to refresh.

Grid edits affect the visible selection. Loupe edits affect the current photo.
For photo deletion, use **Undo** in the toast within three seconds, including
in permanent deletion mode. Test file operations on copies.

## Search and edit tags

Type `#` at the start of a search or after a space. Use the arrow keys and
Enter to add a match. Choose **All** or **Any** for multiple tags. Parent
matches include descendants. With the text field empty, press Backspace twice
to remove the last tag, or Escape after the first press to keep it.

In the inspector, choose **+ Add tag**. A dash means only some selected photos
have that tag. Check it to apply the tag to all, or uncheck it to remove it
from the selection. The × on a chip affects only the current photo. Embedded
tags are read-only. To create a hierarchy, enter `Travel / Coast` and choose
**New tag** to assign the leaf.

## Inspect a photo

Scroll vertically to zoom at the pointer. Drag the photo or the navigator
viewport to pan. Double-click to toggle 100%. Space cycles through Fit, 20%
and 100%, skipping levels at or below Fit. Click the percentage for precise
zoom up to 400%. F toggles camera focus areas and Alt temporarily inverts them.

You can scroll, pinch, enter a percentage or press Space while a photo loads.
Scroll and pinch keep the point under the pointer within the photo bounds.
Space uses the first available photo dimensions to skip unreachable levels.
It applies the zoom level immediately once those dimensions are known.
If the camera focus point or matching pixels arrive later, it centers on
the focus point once. Panning or setting a new zoom cancels that adjustment.
Choosing Fit or switching photos clears pending input.

## Play a video

Double-click a video in the grid. For an unrecognized extension, choose
**File → Open video…**. Space pauses or resumes, M toggles mute, and dragging
the timeline seeks on release. Left and Right move through results. Escape
returns to the grid after closing any open menu.

Playback starts muted on first use. Volume and mute persist across sessions.
Speed resets to 1× for each clip. Adjust control visibility and opacity under
**Settings → Display**. Import a [3D LUT](FORMAT_SUPPORT.md) to preview a
color transform for the current clip, or choose **None** to clear it.
