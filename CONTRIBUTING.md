# Contributing to OxyViewer

Thank you for helping improve OxyViewer. This guide covers the development
workflow and the architectural constraints that contributions must preserve.

## Before You Start

For a substantial change, open an issue or discussion first so its scope and
approach can be agreed before implementation. Small fixes, focused tests, and
documentation improvements can usually go directly to a pull request.

Please keep each contribution focused. Do not include generated build output or
unrelated formatting changes.

## Development Setup

You will need:

- Node.js 26.15.0 LTS (pinned in `.nvmrc` and both package manifests)
- pnpm 10.34.5 (the version pinned in `package.json`)
- Rust 1.100.1 with `rustfmt` and `clippy` (edition 2024). Run `rustup show`
  from the repository root to install the toolchain in `rust-toolchain.toml`.
- The platform prerequisites required by Tauri 2
- On Linux, EGL and X11 development headers for the embedded video stage
  (`libegl1-mesa-dev libx11-dev` on Ubuntu)
- CMake and a C/C++ compiler for the linked native media libraries
- `pkg-config` on macOS and Linux (`brew install pkg-config` or the
  distribution package); `libheif-sys` locates the pinned libheif through it
- NASM on `PATH`, or the `NASM` environment variable pointing to it, for the
  libjpeg-turbo SIMD backend on x86/x64

Clone the repository with its submodules, then install the frontend
dependencies:

```bash
git clone --recurse-submodules <repository-url>
cd oxyviewer
nvm install  # if using nvm, reads .nvmrc and selects the pinned Node.js
pnpm install --frozen-lockfile
```

On Windows, use a dedicated vcpkg checkout at the same revision as CI.
From the repository root, run the following in PowerShell.

```powershell
$env:VCPKG_ROOT = Join-Path $PWD "build/vcpkg"
git clone https://github.com/microsoft/vcpkg.git $env:VCPKG_ROOT
$pin = Get-Content -Raw 3rdpart/libheif/vcpkg.json | ConvertFrom-Json
git -C $env:VCPKG_ROOT switch --detach $pin.revision
& "$env:VCPKG_ROOT/bootstrap-vcpkg.bat"
& "$env:VCPKG_ROOT/vcpkg.exe" install "libheif[core,libde265]:x64-windows-static-md"
```

On Windows, `pnpm tauri`, `pnpm gpui:prepare`, `pnpm gpui:dev`, `pnpm gpui:build` and
`pnpm gpui:quality` use `VCPKG_ROOT` when its revision matches the pin.
If it is unset, unavailable or at a different revision, these commands can
use the pinned checkout in `build/vcpkg` for that invocation. Package and feature checks still apply. For standalone
`pnpm deps:check` and direct Cargo commands, set `VCPKG_ROOT` to the pinned
checkout in each new shell.
After switching roots,
run `cargo clean -p libheif-sys` and `cargo clean --release -p libheif-sys`
to refresh cached native link paths. This port needs an explicit `libde265`
feature to decode HEVC with libde265 1.1.3 in libheif 1.23.7. The `hevc`
feature enables the x265 encoder and is not needed.

On macOS and Linux, build the pinned native media libraries before any Cargo
command. Cargo resolves the resulting static libheif through
`.cargo/config.toml`; without the prefix, `cargo build` and `cargo test` fail to
find libheif:

```bash
pnpm native:prepare
```

`native:prepare` builds the pinned FFmpeg (programs plus a static prefix) and
then the pinned libheif with `WITH_FFMPEG_DECODER=ON`. It is cached under
`target/` and safe to re-run. Windows skips the libheif step and uses vcpkg.

If you already cloned the repository without submodules, initialize them with:

```bash
git submodule update --init --recursive
```

The LibRaw and libjpeg-turbo sources under `3rdpart` are pinned submodules.
Cargo compiles both automatically: LibRaw through `cc`, and libjpeg-turbo
through its upstream CMake `jpeg-static` target. Do not modify or update pinned
native dependencies unless the contribution specifically requires it.

### Enforcing dependency versions

After setup or switching branches, run `pnpm deps:check`. The Tauri and GPUI
build and development commands run the same check. It verifies the Rust tools,
the locked Cargo graph and the clean submodule commits recorded in the Git index. This
includes staged version changes before commit. It
also prepares and verifies the macOS/Linux native prefixes, or checks the
Windows vcpkg checkout, installed versions, triplet and decoder feature.
The first run can download locked crates and rebuild native libraries.

pnpm requires the pinned Node.js and pnpm versions, freezes installs by
default and rejects stale dependencies before running scripts. Run
`pnpm install --frozen-lockfile` after a lockfile change. For an intentional
dependency update, use `pnpm install --no-frozen-lockfile` after editing the
manifest or `cargo update -p <crate> --precise <version>` for Rust. Review and
commit the resulting lockfile with the change. Keep Node.js pins in sync
when adopting a newer LTS patch. Run `pnpm deps:test` to test the guards.

For direct Cargo builds, run `pnpm deps:check` first and use
`cargo build --locked --release`. Plain Cargo commands bypass the repository
scripts. The pins cover application dependencies. The OS SDK, C/C++ compiler
and platform development packages still come from the build host.

### Clearing build caches

Stop active builds and development servers first. From the repository root,
preview the cleanup and choose the default or extended scope.

```bash
pnpm cache:clear --dry-run  # Preview the default cleanup
pnpm cache:clear            # Clear project build caches
pnpm cache:clear --native   # Also clear native dependency caches
```

The default removes Cargo intermediates in `target/debug` and
`target/release`, the local Node compile cache, Vite and Vitest caches,
TypeScript build state and the desktop `dist` output. It keeps application executables,
release bundles, test profiles, installed packages, `build/vcpkg` and
OxyViewer's application data. External Cargo target directories are untouched.

Add `--native` to also remove `target/ffmpeg`, `target/libheif`, `target/native`
and `target/video-runtime`. The next native build may need to download and
rebuild these dependencies. Combine either mode with `--dry-run` to list
existing targets without removing them.

## Running OxyViewer

Run the browser-only frontend during UI development:

```bash
pnpm dev
```

Outside Tauri, the frontend supplies a small demonstration folder. To run the
desktop application and exercise native commands:

```bash
pnpm tauri dev
```

On macOS and Linux, this command prepares and verifies the pinned FFmpeg and
libheif before starting Cargo. The first run may take several minutes; later
runs reuse the local native build cache. Windows still requires the vcpkg
libheif installation described above.

Build the browser frontend without packaging the desktop application:

```bash
pnpm build
```

Build release desktop packages through the repository wrapper:

```bash
pnpm tauri build
```

Release builds also download, build, cache, verify, and stage the pinned
standalone FFmpeg/ffprobe programs. Run `pnpm native:prepare` to perform the
native media steps independently (`pnpm ffmpeg:prepare` covers only FFmpeg). Do
not bypass the wrapper with `pnpm exec tauri` for a
release build; see `docs/FFMPEG_PACKAGING.md` for platform prerequisites,
bundle verification, signing, and redistribution requirements.

Run all commands in this guide from the repository root. Use `pnpm icons` only
when intentionally regenerating application icons.

### Experimental GPUI viewer

Use the pinned Rust toolchain and the same native prerequisites as above.
Run `pnpm native:prepare` on macOS and Linux first. GPUI 0.3.0 uses runtime
Metal shaders on macOS. The desktop host uses [GPUI Kit](https://github.com/longbridge/gpui-kit)
1.0.0 with components and bundled Lucide icons. Both native and offscreen
workspaces initialize Kit and wrap the viewer in its Root. Keep one matching
GPUI version in the dependency graph. The Tauri app remains the release target.

Run `pnpm gpui:prepare` to prepare the debug environment without launching
the viewer. It checks the toolchain, locked dependencies and native libraries,
then builds or reuses the [video runtime](3rdpart/video/README.md).
`pnpm gpui:dev` runs the same setup automatically. Both commands initialize
missing LibRaw and libjpeg-turbo submodules and switch clean checkouts to
the commits in the Git index. They stop for local changes or an unreferenced
commit before switching. Other commands still require matching submodules.

On Windows, install MSYS2 and set up vcpkg as described above. If the video
cache needs rebuilding, these two commands let pacman show the missing
UCRT64 packages and ask for confirmation in an interactive terminal.
CI and non-interactive runs never install packages. If the tools are missing
or you decline, `gpui:prepare` fails and `gpui:dev` can still open photos.
An actual video compilation failure stops both commands.

```bash
pnpm gpui:prepare
pnpm gpui:dev
pnpm gpui:dev --temporary
pnpm gpui:dev --temporary --folder /absolute/path/to/photos
pnpm gpui:dev tests/fixtures/DSC00529.ARW tests/fixtures/DSC00449.HIF
pnpm gpui:quality
pnpm gpui:build
pnpm gpui:build --no-bundle  # Build only the release executable
pnpm gpui:smoke tests/fixtures/DSC00529.ARW tests/fixtures/DSC00449.HIF
pnpm gpui:perf full 3 tests/fixtures/DSC00529.ARW tests/fixtures/DSC00449.HIF
pnpm gpui:perf heif 3 tests/fixtures/DSC00449.HIF
pnpm gpui:perf loop 15 tests/fixtures/DSC00529.ARW tests/fixtures/DSC00449.HIF
```

The standalone binary is `target/release/oxyviewer-gpui` (`.exe` on Windows).
On Windows x64, `pnpm gpui:build` also writes
`target/release/bundle/gpui/OxyViewer-GPUI_<version>_x64-setup.exe`.
The build uses the workspace Tauri CLI to package the native GPUI binary
with the pinned FFmpeg tools, video runtime and license files. It requires
the [Windows video prerequisites](3rdpart/video/README.md). The first run
may download NSIS. The installer uses a separate **OxyViewer GPUI** entry
and skips WebView2. Normal launches still share Core data with Tauri.

Packaging uses a disposable staging directory beside the installer.
Only after NSIS succeeds does the build replace the current package and remove
other versioned GPUI installers in that directory. Keep release archives
elsewhere. Tauri packages and shared build caches stay in place.
Use `--no-bundle` for local development without packaging. macOS and Linux
continue to produce the standalone executable only.

On Windows the regular GPUI release opens without a console window.
Debug and `quality-check` builds keep console output for diagnostics.
Windows debug and release builds embed the shared `assets/icons/icon.ico` for
the executable and GPUI window. Run `pnpm icons` to regenerate the GPUI and
Tauri application icons in `assets/icons/`.
Pass paths in viewing order or choose multiple photos in the native picker.
**Add library folder** registers a root and schedules core indexing. Click a
root or tree node to replace the session with that directory. The grid opens
with up to 128 photos and no initial selection, then appends pages of up to
512. Drop several folders to register them in order and open the first
successful one. Expand the status message to see individual results.
Enable manual ordering in the folder menu before dragging a root. Sorting by
name disables dragging. Removing a registration keeps the files on disk.
The separate directory deletion command affects files on disk.
Use `--folder` to browse without registering a root.

Cmd/Ctrl+K focuses filename and tag search. The row below it filters by minimum
rating, color and flag and controls folder sorting. The sidebar filter button
opens the format and tag filters. Results fill in as background summaries arrive.
Grid edits apply to the visible selection in display order. Loupe edits apply
to the current photo. Shift-click extends a range. Cmd/Ctrl-click toggles a
photo. Use the Tags tab to browse indexed tags across registered roots.
Type `#` after a space or at the start of a search to add tags. Use Up/Down
and Enter to choose a match, then select All or Any. In an empty search field
press Backspace twice to remove the last tag, or Escape after the first
Backspace to keep it. Parent matches include descendants. The search field
shows the first tag and the number of additional tags.

In the inspector, hover over the tags row and click **+ Add tag**. A dashed
chip or a dash in a checkbox indicates a partially assigned tag. Click the
checkbox to assign it to the whole selection. Uncheck it to remove the tag
from the selection. The × on a chip targets only the current photo. Embedded
image tags are read-only.

Enter a path such as `Travel / Coast` and click **New tag** to create the
hierarchy and assign the leaf. The settings menu remembers the sort order
and whether to show person tags. The default is tree order by name with
person tags hidden. Use the … menu on a tag to rename, move or delete it.

Restart the first-run folder guide from General settings.
For text fields, type or paste and press Enter to save or Escape to cancel.
Right-click a photo for file operations. F2 renames and F5 refreshes the
current directory. Folder deletion asks for confirmation. Delete or
Cmd+Backspace removes the selected photos from view immediately. Use **Undo**
in the bottom-right toast within three seconds to cancel, including in
permanent deletion mode. Deleting a tag subtree and removing a tag from
one photo use the same undo window. Settings (Cmd/Ctrl+,)
contains display, language, shortcuts, media, recovery and update controls.
Fresh profiles start in Simplified Chinese. Use Settings → General → Language
to switch to English. The status bar switches between landscape and portrait
thumbnails. The GPUI profile remembers the orientation for each library root.
Double-click a panel or filmstrip divider to reset it. With the divider
focused, use arrow keys for 8 px steps or Home and End for the limits.
In debug builds Ctrl+Shift+D opens the queue dashboard.
A persistent profile checks for a release once after one minute by default.
**Temporary profiles isolate the catalog and caches only.** Edits can write
adjacent XMP, and explicit file operations can change originals. Test on copies.

Loupe normally starts with a preview up to 4096 px. For HEIF, Core starts
the base image and full detail together. On macOS, GPUI and Tauri reuse the
grid thumbnail while ImageIO reads the embedded Sony HIF base (up to 1664 px).
A cold direct open starts a thumbnail as well. GPUI requests a concurrent
preview for FFmpeg tiles.
Scroll vertically to zoom at the pointer by default. Horizontal pixel
scrolling pans the photo. Drag the image or the viewport in the corner
navigator to pan. Pinch and wheel zoom use the sensitivity in Display.
Double-click toggles 100%. Space cycles Fit, 20% and 100%, skipping steps
at or below Fit. Click the percentage for precise zoom up to 400%.
F toggles camera focus areas and Alt temporarily inverts them.
All macOS profiles request native HEIF tiles on a cold cache. Core ignores the
old `nativeTiles` setting and `OXY_GPUI_HEIF_TILES` override. Sony HIF sharpening
defaults to on for new profiles and only affects pixels and cache matching.
Set `OXY_GPUI_HIF_SHARPEN=0` to disable it for full-image delivery.
For the GPU readback suite, restore DSC00449.HIF and DSC00529.ARW under
`tests/fixtures` and run `pnpm gpui:quality` on a Mac with Metal. The command
uses an isolated profile and the optional `quality-check` feature. Set
`OXY_GPUI_SNAPSHOTS` to an existing directory to keep test images. Rebuild
with `pnpm gpui:build` for normal Release measurements. See the
[quality report and comparison limits](docs/research/2026-12-14-gpui-quality.md).

The HEIF probe alternates plain and sharpened runs. Each opens one file
twice in a fresh profile. It expects tiles on the first selection and a
matching JPEG on the second. The smoke window waits two seconds between
selections for deferred persistence, outside both timing intervals.

The loop probe repeats all inputs in one window. On macOS and Linux it
samples process RSS every 100 ms into `tests/perf/.reports/gpui-loop.json`.
This is a sampled process measurement. It cannot isolate GPU allocations.

GPUI and Tauri share the library, tags, Core settings and preview cache by
default. Both use `app.oxyviewer.desktop/core-v2` under the platform's data
and cache directories and honor the same custom cache location. Changes to
the library and clearing previews affect both apps. GPUI keeps its layout,
shortcuts and browsing history in the local data directory under
`oxyviewer-gpui/core-v2/workspace-v1.json`. Earlier GPUI catalogs and preview
caches stay on disk and are not merged.

For an isolated test across restarts, set `OXY_GPUI_HOME` to a fresh absolute
path. Its `data` and `cache` directories become the two roots. The
`--temporary` option, smoke runs and grid and scroll probes always use a
fresh temporary profile, even when this variable is set.

Use Command on macOS and Control elsewhere for the shortcuts below.

| Shortcut | Action |
| --- | --- |
| Cmd/Ctrl + O | Open photos |
| Cmd/Ctrl + Shift + O | Add a library folder |
| Cmd/Ctrl + K or Cmd/Ctrl + F | Search filenames and tags. Enter accepts a highlighted tag. |
| G / E or Enter | Grid / Loupe |
| Arrow keys | Navigate photos. Hold Shift to select a range in the grid. |
| Cmd/Ctrl + click or A | Toggle one selection or select all matches |
| 0–5 | Clear or set the active photo rating |
| P / X / U | Pick, reject or clear the flag |
| Space, Cmd/Ctrl + 0 or 1 | Cycle zoom, fit or view at 100% |
| Cmd/Ctrl + B or I | Toggle the sidebar or inspector |
| F1 / F11 | Toggle the shortcut guide / full screen |
| Cmd/Ctrl + W | Close the window |

The smoke runner accepts one or more local photos, including repeated paths.
Restore the camera fixtures first or supply your own. It opens a real window,
dispatches the 100% command, alternates between 680 and 1040 logical pixels
with successive photos, checks the panel layout, focus, previous drawable
release and selected metadata, and verifies completion and shutdown. The reported frame callback
is a timing proxy. Actual GPU presentation and memory require separate checks.

### Experimental video playback

The folder grid and filmstrip mix videos and photos. Double-click a video
to play it in Loupe. The sidebar, inspector and resizable filmstrip
stay in place. Controls float over the bottom of the video. By default they
fade out when the pointer leaves the bar or stays still for five seconds,
including while paused. Move the pointer over the picture to bring them back.
Dragging a slider, using keyboard focus or opening a playback menu keeps the
controls visible.

Under **Settings → Display**, turn off **Auto-hide video controls** to keep
them visible. Drag **Video controls opacity** to adjust the whole bar from
10% to 100% (default 80%). Each desktop host remembers both preferences.

Click the picture or the center button, or press Space, to
pause, resume or replay. Drag the timeline to preview the target time in
milliseconds. Release to seek to the corresponding video frame. Raising the volume
unmutes the clip. The speaker button and M restore the last nonzero level
after muting. Playback starts muted on first use. Gallery and standalone
videos remember the last volume and mute setting across restarts. Tauri
and GPUI share these settings when using the same profile.

Click the speed beside the time to select **0.3×**, **0.5×**, **0.7×**,
**1×**, **1.5×**, **2×** or **4×**. Pausing, seeking and replaying keep
the selected speed. Each newly opened video starts at **1×**.

Open **LUT** next to the speaker to import a 3D `.cube` or select a file
by name. Import applies it to this clip. Choose **None** to clear the effect.
The library is shared and each clip revision remembers its own choice.
Escape closes the list first. See [LUT handling](docs/tasks/video-lut-design.md).

Left and Right or the buttons
beside Play step through the current results. Escape returns to the grid.
For an unregistered suffix use the Browse film button or File → Open video…
in GPUI. This opens a single local clip outside the library.

`pnpm gpui:dev`, `pnpm gpui:build`, `pnpm tauri dev` and `pnpm tauri build --no-bundle`
prepare private LGPL video libraries beside the host in the matching Cargo
profile. See the [build prerequisites](3rdpart/video/README.md). For direct
Cargo runs use `pnpm video:prepare` first (add `--release` for a release host).
Restart the viewer after installing the runtime. Photo browsing works without
libmpv. macOS uses OpenGL, Linux uses EGL with X11 or XWayland, and Windows
uses the libmpv 0.42.0 D3D11 render API and DirectComposition.
For distribution use `pnpm tauri build` or, for GPUI on Windows x64,
`pnpm gpui:build`. Both prepare the runtime and notices.
See [package prerequisites and checks](3rdpart/video/README.md)
and the [GPU measurements](docs/research/2026-12-22-in-process-video.md).

```sh
pnpm deps:check
pnpm native:prepare
pnpm video:prepare --release
cargo run --locked --release -p oxyviewer-gpui -- --temporary /path/to/clip.mkv
pnpm build
cargo run --locked --release -p oxyviewer --features tauri/custom-protocol -- --video /path/to/clip.mkv
```

For a playback regression test, choose a moving clip longer than three
seconds with a known duration. The test exercises the in-process decoder without
opening a window. On macOS it compares pixel payloads and time to first packet for both paths.
The `native_playing_seeks` probe also measures 30 individual seeks and 30
bursts during playback. It checks the final generation, position and continued
playback. These measurements exclude compositor and display latency.
On macOS, set `OXY_VIDEO_ALTERNATE` to a second moving clip to exercise
gallery switching. The `native_gallery_switch` probe alternates between the two
clips six times, checks muted startup and advancing playback, and reports time
to the first native frame per session. With one fixture it reopens that clip.

```sh
OXY_VIDEO_RUNTIME="$PWD/target/release/video" OXY_VIDEO_FIXTURE=/path/to/clip.mp4 \
  cargo test --locked --release -p oxy-core --features oxy-media/video-probes --test video_probe -- --include-ignored --skip native_matrix --test-threads=1 --nocapture
```

To generate a separate local matrix, use a development FFmpeg with libx264,
libx265, libsvtav1 and prores_ks. The script expects a new output directory.
This exercises native rasters, rotation, anamorphic pixels, a mid-stream size
change, mislabeled WebM and PQ/HLG flags. The macOS GPU test also samples
SDR, PQ and HLG ramps using test-only readback. Hardware decoding is optional.

```sh
bash tests/perf/video-fixtures.sh target/video-fixtures
OXY_VIDEO_RUNTIME="$PWD/target/release/video" OXY_VIDEO_FIXTURES="$PWD/target/video-fixtures" \
  cargo test --locked --release -p oxy-core --features oxy-media/video-probes --test video_probe native_matrix -- --ignored --nocapture
OXY_VIDEO_RUNTIME="$PWD/target/release/video" OXY_VIDEO_FIXTURES="$PWD/target/video-fixtures" \
  cargo test --locked --release -p oxy-media --lib video::apple -- --ignored --test-threads=1 --nocapture
```

## Project Structure

- `apps/desktop/src`: React frontend and browser demo behavior
- `apps/desktop/src-tauri`: thin Tauri command, state, and protocol layer
- `apps/desktop-gpui`: experimental native Rust photo workspace
- `crates/oxy-core`: application services, feature types/repositories/schema,
  filesystem safety, metadata editing, resource queues and worker lifetime
- `crates/oxy-media`: media types, native metadata reads, decode, pixels,
  artifacts, resource registry and leases
- `crates/oxy-metadata-parser`: in-process EXIF/XMP/IPTC/ICC/MakerNote parser
- `docs`: architecture, decisions, roadmap, formats, and performance budgets
- `scripts`: repository tooling, grouped into `release/` and browser
  regression probes; see [scripts/README.md](scripts/README.md)
- `tests/perf`: the E2E performance runner, its scenarios and baseline, and the
  ignored generated fixtures and reports; see [docs/PERF_E2E.md](docs/PERF_E2E.md)
- `tests/cameras`: [camera integration checks](tests/cameras/README.md),
  pinned sample catalogs, reference decoders and performance reports
- `tests/fixtures`: camera fixtures and the HIF/RAW fixture metadata; restored
  outside git, see [tests/fixtures/README.md](tests/fixtures/README.md)

Public core service entry points are assembled by `OxyApp`; feature-owned
repositories/schema stay private, and named workflows own cross-feature writes.
State uses the isolated `core-v2` namespace and schema 2. Unknown/older databases
are rejected read-only; use fresh isolated state for refactor verification.

Read `docs/ARCHITECTURE.md` before making a cross-layer change. The focused
guides under `docs/architecture` describe the main runtime and extension paths.

Use the [documentation index](docs/README.md) to choose the current contract,
focused architecture guide, active plan, or historical evidence relevant to a
substantial change.

## Architecture and Performance Rules

Opening a folder must remain immediate. Return cheap, non-recursive, paged file
summaries first, and defer indexing, metadata reads, preview generation, and
decoding.

When changing the application:

- Keep `src-tauri` thin and put reusable behavior in the appropriate Rust crate.
- Define public serialized Rust contracts beside their owning feature and
  export them through `oxy-core::contracts`, using camelCase serde names.
- Keep frontend IPC wrappers in `apps/desktop/src/lib/api.ts`. Update their
  TypeScript types and browser demo behavior when applicable.
- Never send image bytes through JSON IPC. Return paths or use the existing
  protocol and cache boundaries.
- Move blocking or CPU-heavy work off the async and UI threads.
- Preserve job priority, cancellation, and stale-result handling semantics.
- Treat generated previews and derived SQLite rows as rebuildable caches;
  preserve user-owned identities, reviews, tags and registered roots.
- Route safe file operations through `oxy-core::files`; do not add ad hoc frontend
  filesystem access.

For browsing or media-pipeline changes, review `docs/PERFORMANCE.md` and verify
that first-page rendering, virtualized scrolling, and preview latency do not
regress.

## Tests and Verification

Add focused tests near the changed logic. Rust unit tests generally live beside
their implementation. Frontend tests use Vitest and are named `*.test.ts` or
`*.test.tsx`.

For frontend-only changes, run:

```bash
pnpm check
pnpm test
pnpm build
```

For Rust-only changes, run (after `pnpm native:prepare` on macOS and Linux):

```bash
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
```

For Tauri commands, shared contracts, IPC, or other cross-boundary changes, run
both groups. Media performance changes should also run the relevant release
benchmark and compare the result with `docs/PERFORMANCE.md`.

For camera decoding, framing, metadata or GPUI photo delivery, use the
[camera suite](tests/cameras/README.md) on macOS with Metal. Its offline
tests run with `python -m unittest discover -s tests/cameras` after installing
the test requirements. Start with the public smoke set, then choose the
affected formats or directions. Check [native detail](tests/cameras/README.md#require-native-detail-from-the-same-file)
and [latency](docs/PERFORMANCE.md#camera-service-budgets) separately.
For a complete release run, compare [inspector fields](tests/cameras/README.md#inspector-and-offline-report)
and review both the rendering and camera color results. Keep
photos and generated reports in the ignored fixture directory.

Public Rust types live with their feature and are exported through
`oxy-core::contracts`. After editing a serialized contract or a registered
command, run `pnpm contracts:generate`, `pnpm contracts:check` and `pnpm check`.
Keep both files in `apps/desktop/src/generated/` generator-owned.

- The pinned ts-rs exporter writes `contracts.ts` from an explicit type registry.
  It maps JSON IPC integers to JavaScript numbers.
- The desktop example `export_commands` parses the Tauri handler list and
  command signatures into `commands.ts`. Call commands through
  `src/lib/desktopInvoke.ts` so TypeScript checks payloads and infers replies.
  Extend the exporter and its tests for new wire containers or command attributes.

Both generators are development tools. CI checks generated-file drift after
preparing native dependencies. Test browser demo behavior and event delivery
separately.

Frontend-only projections remain in `src/types.ts`: browser URLs, local tag-tree
root keys, query controls before Rust applies defaults and optional paging
diagnostics. They derive their fields from generated types rather than copying
Rust structures. Keep raw IPC output types distinct from those projections.

## Documentation

Update documentation as part of the same contribution when behavior or
architecture changes:

- Architecture or IPC boundaries: `docs/ARCHITECTURE.md` or a focused guide
- Format/backend support: `docs/FORMAT_SUPPORT.md`
- Browsing, scheduling, caching, color, or cancellation behavior:
  `docs/PERFORMANCE.md`
- A durable decision with meaningful tradeoffs: add an ADR under `docs/adr`
- Implementation status: `docs/ROADMAP.md`

ADRs should describe the context, decision, consequences, negative tradeoffs,
and alternatives considered.

## Pull Requests

In the pull request description:

- Explain the problem and the chosen solution.
- Call out user-visible, architectural, compatibility, or performance effects.
- List the checks you ran and any checks you could not run.
- Include screenshots or a short recording for meaningful UI changes.
- Link the related issue or discussion when one exists.

Before requesting review, inspect the diff for accidental generated files,
secrets, local paths, and unrelated changes.

## Releases, CI, and build costs

The release version is declared in the root and desktop `package.json` files,
the Cargo workspace package metadata, and `tauri.conf.json`. Keep all four
values identical. Run `pnpm release:check` before tagging; CI also checks that
the tag is exactly `v<version>`.

Push a semantic version tag such as `v0.1.0` to run the complete release
pipeline. After all checks and platform builds succeed, CI creates or updates
the matching GitHub Release and attaches the macOS DMG, multilingual Windows
NSIS EXE, Windows portable ZIP, Linux DEB, Linux AppImage, and the corresponding
FFmpeg, mpv, libplacebo and fast_float source archives.
The NSIS installer follows the operating-system language for English and
Simplified Chinese. Published filenames include the target platform; the Windows
installer is named `OxyViewer_<version>_Windows_x64.exe` without the bundler's
`-setup` suffix. Re-running a completed release replaces assets with the newly
verified packages, removes obsolete installer names, and refreshes the release
description from the matching version section in `CHANGELOG.md`, followed by the
[macOS installation guide](docs/MACOS_INSTALLATION.md). A missing or empty
changelog section fails the release instead of publishing incomplete notes.

The `build` tag no longer triggers CI. For a Windows test package, use
**Actions → CI → Run workflow** and select the ref to build. The `platform`
input defaults to `windows` and also accepts `macos`, `linux`, or `all`; the
`all` and `linux` selections additionally run the Clippy and workspace test job.
Manual runs skip the Linux formatting/frontend checks, so these packages have
not necessarily passed the release checks. The workflow must first exist on the
default branch to expose manual dispatch.

Pushing a `v<major>.<minor>.<patch>` tag runs formatting and frontend checks on
Linux, followed by Clippy and workspace Rust tests. Only after both jobs succeed
do Windows, macOS, and Linux package builds start. Linux packaging reuses the
workspace test result; Windows and macOS run their native media and desktop
tests. All packages undergo FFmpeg payload verification. To retry an unchanged
failed build, use **Re-run failed jobs** instead of re-running successful
platforms.

New manual runs cancel superseded manual runs of the same ref, independently
of release runs. Checks and builds
have explicit timeouts. Manual build artifacts expire after 7 days; release-tag
Actions artifacts expire after 30 days. Published GitHub Release installers
remain attached to the release.

Windows vcpkg and Rust link caches include the MSVC toolset version (falling
back to the runner image version when the toolset is not exported), the pinned
vcpkg revision, and the libde265 feature selection in their keys. The toolset
version changes only when the compiler does, so an unrelated runner image update
still reuses the cached binary packages instead of rebuilding them.

The pinned FFmpeg and libheif builds are deliberately not cached in CI. Every
job that links them (the Linux checks and all three package builds) prepares and
verifies them from the pinned sources through `prepare.mjs` before Tauri
packaging, so a release always compiles the native libraries it ships. That costs
a few minutes per platform, and `prepare.mjs` still reuses its own tree when the
source/recipe/target and binary checksums match, which only shortens repeated
local builds. `target/ffmpeg`, `target/libheif` and `target/native` are local
build directories, not CI artifacts.

Rust dependency and Windows vcpkg caches stay best-effort. Only the default
branch writes them, so a cache saved by one version tag is invisible to every
other tag and a cache saved by a branch is invisible to every release; tag and
branch runs restore them without saving. Because `ci.yml` runs only for version
tags and manual dispatch, run it on `main` with `platform=all` before tagging
after a dependency change, a change to a cache key or the pinned vcpkg revision,
or a quiet period longer than a week; any of these can leave those caches stale,
and failed default-branch jobs still save through `cache-on-failure`.

Private-repository Actions usage can incur charges after the account allowance
is exhausted. Job timeouts limit individual runs, not monthly spending. Check
the account's **Billing & licensing** usage and budgets for the actual net
charges. A payment or budget block must be resolved in account settings; a
workflow change cannot clear it.

## Contribution Licensing

Except for contributions to components that explicitly state different
license terms, by intentionally submitting a contribution for inclusion in
OxyViewer, you represent that you have the right to license it and agree that:

- the contribution may be distributed to the public as part of OxyViewer under
  AGPL-3.0-only; and
- you grant the OxyViewer repository owner and copyright holder a perpetual,
  worldwide, non-exclusive, royalty-free, irrevocable right to use, reproduce,
  modify, distribute, sublicense, and relicense the contribution as part of
  OxyViewer, including under OxyViewer commercial licenses.

If you cannot grant these rights, do not submit the contribution without first
making a separate written arrangement with the repository owner at
[oxygenkun.1@gmail.com](mailto:oxygenkun.1@gmail.com).
