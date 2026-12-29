# OxyViewer UI style

The frontend follows StyleKit's [macos-vibrancy design document](https://www.stylekit.top/api/design/macos-vibrancy/design.md?locale=zh)
and its Implementation Contract. Use the existing React, CSS, CSS Modules and
Radix primitives; feature styles own layout while shared tokens own appearance.
At the user's request, OxyViewer uses a bright yellow-green accent within these
macOS vibrancy materials, with a vivid auxiliary tint instead of muted olive.
Shared controls and menus also retain the original compact sizing.

## Reviewing visual hierarchy

Compare the same folder and selection before and after a change. Start with
the task a photographer is trying to complete.

- **Find the active photo.** At a glance, the image and its selection outline
  should stand out ahead of panel titles, counters and toolbar backgrounds.
  Check with both a dark frame and a bright one.
- **Scan the sidebar.** Align icons and labels at each tree depth. Keep
  counts quiet and right-aligned. Try a long folder name beside a four-digit
  count and check that the number and disclosure control stay in place.
- **Compare two exposures.** Step between photos and check that aperture,
  shutter speed, focal length and ISO stay in the same positions, even when
  one value is missing. Give the values more weight than their labels.
- **Check grouping.** Use tighter spacing within a group and a larger gap
  between groups. Before adding a card, badge or divider, identify the
  boundary or state it would clarify. Check that selection, keyboard focus
  and errors remain distinct when the pointer moves away.

## GPUI workspace

Follow the [GPUI Kit design guide](https://gpui-kit.com/docs/design-guides/)
and the [toolbar composition guide](https://gpui-kit.com/component/toolbar/).
Match the original Tauri workspace for typography, row heights, padding and
gaps. Use logical pixels for fixed geometry and scale text with the user's
font preference. Use [gpuicn Nova](https://github.com/karyalabs/gpuicn) for
interaction feedback, neutral dark surfaces and rounded corners through Kit's
theme. Keep the system typeface and OxyViewer's lime accent.
Use neutral selection fills in navigation, reserve strong emphasis for
the primary action, focus and selected photos, and keep camera overlays and
photo pixels independent of the component theme.

Prefer Kit controls backed by [GPUI Base](https://gpui-kit.com/base/).
When a control needs different styling or layout, compose Base primitives
and retain their keyboard, focus and pointer behavior. Only propose a custom
interaction when neither option meets a concrete OxyViewer requirement.
Describe the limitation and obtain the user's approval of the design first.

- In folder and tag trees, keep the current row marked when the pointer
  leaves. A single click focuses a folder card. Double-click or Enter opens
  it. Photos and folders use a 6% white hover fill and a 16% accent selection
  fill. The active photo has a solid border, additional selections dashed.
  Star hover previews the whole value without changing the saved rating.
- Keep tag folders in the main grid. In the inspector, wrap tag chips and
  use dashed outlines for partial assignments. Reveal the add button on
  hover or keyboard focus. Use a Kit Popover with a focused search field,
  Base checkboxes for the selection and Kit menus for sorting and tag actions.
  Keep embedded tags read-only and scope chip removal to the current photo.
- In the loupe, reserve 44 logical pixels on each
  side and 28 above and below for fit calculations, retaining the full
  viewport for panning. Guide steps advance without changing the user's view.
  Keep the 32 px zoom toolbar centered 11 px above the bottom edge. When
  auto-hide is enabled, reveal it on proximity or keyboard focus and keep it
  visible while the Kit settings popover is open. Escape dismisses the
  popover without resetting zoom. Use Base switches for auto-hide and
  navigator visibility, and four corner buttons for placement.
- Use Base Dialog for preferences and Base Sheet for file actions. Both
  contain focus. A Base Popup hosts a Kit List of search suggestions. Keep
  the Kit Input focused through IME composition and token editing.
  Use Base resize handles for panel dividers. OxyViewer owns panel width limits
  and the search query, filters and selection. Give each divider an accessible
  name, 8 px arrow steps, Home/End limits and a double-click reset.
- Use Kit context menus for folders and photos. Keep the clicked path stable
  across asynchronous changes. Keep option menus at least 168 px wide
  and file menus at least 216 px wide when space permits. Constrain both
  to the viewport with an 8 px inset and scroll long lists.
- Keep 44 px preference rows, 32 px form inputs and 26 px compact controls.
  Compose Base sliders around Kit slider state for zoom sensitivity and
  prefetch. Keep the whole 26 px track interactive around the 4 px rail.
  Use the accent for the filled portion and focus, with a neutral remainder.
  Make the entire Base switch row clickable and show keyboard focus on the
  switch track. Show invalid cache limits inline and require explicit Apply.
- Use Kit Settings above 700 logical pixels and horizontal Base Tabs at
  smaller widths. Keep a single selected page. Up/Down moves focus in the
  sidebar, Left/Right in the tab bar. Enter opens the focused page.
  RadioGroup applies language changes immediately. NumberInput accepts
  whole percentages from 80 to 175 and steps between the product presets.
- Use SidebarMenu for workspace navigation and Base Tree for folders and
  tags. Build ordered snapshots from committed data and resolve commands
  by stable row identities. Keep child actions independent of expansion.
  Navigation and tree rows are 30 logical pixels high. At 100%, use 13px
  navigation labels and 11px counts and tree labels. Keep 2px between
  navigation items and 12px below them. Indent trees by 13px per level,
  reserve 19px for disclosure even on leaves and leave 8px between icon
  and text. Use a lighter fill and medium weight for the current destination.
  Keyboard focus has its own ring. Folder icons reflect expansion.
- Use StatusBar for progress, cancellation and retries. Stack Base Toasts
  above the bottom-right corner of the status bar for photo and tag removals.
  Each has its own Kit Undo button and a fading line for the three-second
  deadline. Keep tag failures visible until dismissed. Report other file
  results once with an in-app Notification. Keep file and tag effects in
  their existing command handlers.
- Use Kit `Scrollable` for ordinary panels. Keep settings navigation and each
  page independently keyed. Bind each Kit scrollbar to its virtual list's
  scroll handle so dragging and keyboard navigation share one viewport.
  In Loupe, thumbnails start at the leading edge and use the full width of
  the filmstrip, with no previous or next buttons. The wheel scrolls the
  strip horizontally without changing the active photo. Selecting a photo
  brings its thumbnail back into view.
  Center the navigator thumbnail within 156 × 98 px in a 168 px panel.
  Place the zoom readout below it. Convert drag distance through the
  displayed thumbnail scale and share the main image's pan limits. Keep
  the navigator in the selected corner and hide it when there is no overflow.
- Define product roles in `apps/desktop-gpui/src/ui/theme.rs`. Use
  `Theme::update` so Kit components and Base receive the same changes.
  Read the active theme in views with context and pass roles into helpers.
  Derive overlays from PhotoTheme. Keep the photo matte, file labels, ratings
  and camera focus frames independent of navigation and foreground colors.
  See the [migration record](archive/plans/gpui-kit.md) for component mappings.
- Kit Root sets the rem size from the saved text preference (80–175%).
  Use the named rem sizes for labels, body, captions and headings. Keep
  layout and hit-test offsets in logical pixels, independent of device DPI.
- Use Kit buttons, tooltips, Lucide icons, keyboard hints, ratings, inputs,
  and menus. Use Base progress indicators for 6 px meters with neutral
  tracks, including at zero usage. Route clicks and shortcuts through the
  same command. Pair visual selection with the accessibility state.
- Let the center pane determine whether sort controls fit. At compact widths
  the sort menu includes reverse order. Keep the stars, colors and flags
  visible and shorten the path and count in the status bar first.
- Use the same Kit Root for the desktop and offscreen windows. Run
  `OXY_GPUI_SNAPSHOTS=$(mktemp -d) pnpm gpui:quality` to check the workspace,
  including enlarged text, keyboard navigation and menu actions.

The sidebar and inspector start at 240 and 266 logical pixels.
Dragging their dividers preserves at least 360 pixels for the center. Temporary
narrowing respects the 900 and 700 pixel breakpoints below and restores
the preferred panel widths when space returns. A persistent profile also
restores panel widths and visibility across launches. Grid and Loupe share
the same selection and inspector. The 52px toolbar centers search between
equal side slots. A separate 44px row holds rating, color, flag and sort
controls. In folder browsing, the button left of the stars cycles through
all items, tagged items and untagged items. Its icon changes from a single
tag to stacked tags to a tag with a cross. Known manual, person, sidecar
and embedded tags count. Other filters stay in effect. Tag browsing only
lists tagged items.
Both the image viewport and pointer zoom use the combined 96px header offset. The 28px status bar shows selection and thumbnail controls.
Default landscape and portrait rows are 194px and 274px tall. The Loupe
filmstrip reserves 116px when visible. Inspector edits apply to the visible
selection in Grid and to one photo in Loupe. File actions use a scrollable
sheet. Settings groups controls by category and keeps the language selector
bilingual. Camera focus rectangles follow the displayed crop and zoom.
A lime outline marks selected thumbnails. At 100% the navigator outlines
the part of the image visible in the canvas.

## Materials and controls

| Role | Value / owner |
| --- | --- |
| Window and image canvas | `#1c1c1e` |
| Photo workspace | `#2c2c2e` |
| Toolbars and raised surfaces | `#3a3a3c` |
| Sidebar and floating material | `rgba(28,28,30,0.8)` with `blur(40px)` |
| Selection and primary action | Bright yellow-green `#d6ff58`, auxiliary tint `#c6f26b`; selection fill at 16% and accent borders at 38%; dark text on filled primary actions |
| Sidebar selection | Neutral white 8% fill with normal text/icons; accent is limited to small status dots and thin markers, without colored row backgrounds |
| Separators | 1px white at 8–12% |
| Controls / cards / panels | 6px / 10px / 14px radii |
| Settings rows | 44px |
| Sidebar navigation and folder tree rows | Original compact 30px rows and folder-tree spacing |
| Context menus and dropdown options | Original 32px minimum rows, 12px text, 6px vertical and 8px horizontal padding |
| Shared buttons and fields | Original 12px body text; small controls are 26px high; button padding is 4px by 8px |
| Interaction transitions | Color, background-color and border-color only, 200ms ease-out |

`foundation.css` provides the palette, fonts, spacing and semantic aliases.
`controls.css` styles native controls, shared UI components and portalled menus.
Use the shared `Select` component for single-choice dropdowns so the trigger and
options use the same application styles as other controls and menus.
Use opaque deepest grey if backdrop filtering is unavailable or the user asks
for reduced transparency. Video controls fade out over 200ms and reappear
immediately on activity. Reduced motion disables all transitions and animations.
Do not blur individual thumbnails or add decorative gradients, glow, animated
movement or scaling. Loading keeps its existing text and busy/disabled semantics;
loading glyphs are static. The undo timer changes its indicator color, without
moving or scaling the toast. Focus outlines may exceed 1px for legibility;
surface borders and separators remain 1px.

Window/dialog titles use Georgia with New York, Chinese serif and Times fallbacks.
Settings content headings use 24px and the people library uses 32px. Controls and
body text use the system sans-serif stack at 11–17px. Paths, file formats, numerical
metadata and shortcut keys use the system monospace stack. All sizes continue to
respect the existing UI font scale setting. Photo color labels and ratings retain
their distinct semantic colors; green, orange and red status marks are small.
The inspector and rating filter use bare star icons with a round keyboard focus
outline. Hovering previews the value through that star. Moving away restores
the current rating or filter value.

## Desktop application adaptations

- Create the main window hidden and show it once on the first completed page
  load. Keep the native window, WebView and initial HTML background aligned
  with `--color-deepest` while the application stylesheet loads. Hide the
  window before tearing down the WebView or waiting for worker shutdown.
- Preserve the resizable three-column photo workspace and the existing grid,
  loupe, filmstrip, selection, file actions and persisted panel sizes. A fresh
  sidebar defaults to 240px. Do not constrain the desktop canvas to the reference
  document's 1280px web-page maximum.
- Retain the original folder-tree density: 30px rows, the existing per-level
  indentation and row padding, and 6px spacing between availability groups.
- Start the sidebar with Browse and Tags and an 8px top inset. Tauri also
  shows People when the experimental module is enabled. Omit the
  fixed application-name header and its reserved space.
- Keep the actual operating-system window controls. Do not add decorative
  traffic lights or pretend that a CSS backdrop filter provides native
  transparency through the desktop window.
- Center the search field in the 52px toolbar, with the sidebar toggle on the
  left and view controls on the right. At the 600px content breakpoint the
  search field hides the shortcut hint. Show the photo count in the status bar.
- Use compact button groups for search scope and tag matching. Keep the active
  cross-folder scope visible when the popup closes. Show index progress in the
  empty workspace until the first match arrives, then above the status bar so
  the first row of photos stays visible. Preserve partial matches on failure.
- For cross-folder results, keep the filename and show its relative folder
  alongside the existing badges. Truncate long paths from the ancestor end.
  Fit both lines inside the normal grid row at enlarged text sizes. Offer
  in-app navigation beside the file manager action in the existing menu.
- Keep independent content scrolling and the existing virtual thumbnail geometry.
- Show the current photo path on the left of the workspace status bar. Place
  Loupe preview quality and decode progress immediately after the file name.
  The Loupe image overlay shows enabled metadata badges and review notices.
- Start the inspector with Basic info and place tag-sync feedback beside its
  heading. Show the selection count in the workspace status bar.
- At the existing 900px viewport breakpoint, the inspector yields space to the
  workspace. At 700px, the sidebar uses at most 35% of the window and can still
  be collapsed. Filters and settings tabs scroll inside their own regions.
- Settings uses the existing Radix Dialog dependency for focus containment,
  Escape dismissal and focus restoration. Arrow keys, Home and End navigate its
  tabs. Existing shared dialogs and menus retain their keyboard behavior.
- The getting-started guide uses nonmodal callouts anchored to the sidebar add
  button, Grid, Loupe, and the Inspector. Settings → General → Reset tips replays
  the sequence. With an open folder, Next advances past the add-folder step.

## Acceptance

For a style change, run `pnpm check`, `pnpm test` and `pnpm build`. Inspect the
browser demo at desktop and the existing narrow breakpoints, including enlarged
UI text. Check empty content, selected photos, grid/loupe, menus, settings,
disabled/loading/error feedback, focus visibility, Escape and focus restoration,
and reduced motion/transparency fallbacks. Use only existing demo data or
isolated fixtures; do not touch the user's photo library or application state.

Browser checks do not establish native WebView compositing performance, OS window
appearance or real-file decode behavior. Report which checks actually ran and
leave those platform-specific checks explicit when they have not been performed.
