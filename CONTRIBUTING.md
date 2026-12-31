# Contributing to OxyViewer

Discuss substantial changes in an issue first. Small fixes, tests and
documentation updates can go straight to a pull request.

[Setup](#development-setup) · [Run and build](#running-oxyviewer) ·
[Verification](#tests-and-verification) · [Pull requests](#pull-requests) ·
[Releases](#releases-and-ci)

## Development Setup

Use [Node.js 26.15.0](.nvmrc) and [pnpm 10.34.5](package.json).
Run commands from the repository root after cloning.

```sh
git clone --recurse-submodules https://github.com/oxygenkun/oxyviewer.git
cd oxyviewer
nvm install  # if using nvm
pnpm install --frozen-lockfile
```

For an existing checkout missing submodules, run
`git submodule update --init --recursive`. The [browser demo](#running-oxyviewer)
needs only the frontend dependencies.

### Desktop prerequisites

Install the Tauri 2 platform prerequisites, CMake, a C/C++ compiler and NASM
on x86/x64. Run `rustup show` to install [Rust 1.100.1](rust-toolchain.toml) with Clippy
and rustfmt. See the [video build requirements](3rdpart/video/README.md#build)
for playback and packaging.

**macOS and Linux** require `pkg-config`. Linux also needs EGL and X11 headers
(`libegl1-mesa-dev libx11-dev` on Ubuntu). Run `pnpm native:prepare` before
direct Cargo commands to build the pinned FFmpeg and libheif libraries.

**Windows x64** requires MSYS2 for video and a dedicated vcpkg checkout for
libheif. Run this once in PowerShell.

```powershell
$env:VCPKG_ROOT = Join-Path $PWD "build/vcpkg"
git clone https://github.com/microsoft/vcpkg.git $env:VCPKG_ROOT
$pin = Get-Content -Raw 3rdpart/libheif/vcpkg.json | ConvertFrom-Json
git -C $env:VCPKG_ROOT switch --detach $pin.revision
& "$env:VCPKG_ROOT/bootstrap-vcpkg.bat"
& "$env:VCPKG_ROOT/vcpkg.exe" install "libheif[core,libde265]:x64-windows-static-md"
```

Set `VCPKG_ROOT` in each new shell for direct Cargo commands and `pnpm deps:check`.
The Tauri and GPUI wrappers can also find the pinned checkout in `build/vcpkg`.
After changing roots, run `cargo clean -p libheif-sys` and
`cargo clean --release -p libheif-sys` to refresh link paths.

### Enforcing dependency versions

Run `pnpm deps:check` after setup or switching branches. It checks the
toolchain, locked Cargo graph, submodule commits and native libraries.
Use `--locked` with Cargo. Keep native inputs pinned unless the change requires
an update. For intentional updates, review and commit the lockfile changes
and run `pnpm deps:test`. Reinstall with `pnpm install --frozen-lockfile` when
the pnpm lockfile changes.

### Debug builds

The dev and test profiles keep file and line information for workspace code,
omit dependency debug information and disable incremental compilation to limit
disk use. Recompiling edited crates can take longer. For a session that needs
local variables in the debugger, run `CARGO_PROFILE_DEV_DEBUG=full pnpm gpui:dev`
on macOS or Linux. Use `CARGO_INCREMENTAL=1` for faster repeated edits when
disk space permits. Changing these settings can create extra build artifacts.

### Clearing build caches

Stop builds and dev servers. Preview with `pnpm cache:clear --dry-run`, then
run `pnpm cache:clear` to remove build intermediates and frontend output.
Add `--native` to either command to include the FFmpeg, libheif and video
build caches. Rebuilding may require downloads. Both modes preserve app
data, packages, release bundles and `build/vcpkg`.

## Running OxyViewer

| Target | Develop | Build |
| --- | --- | --- |
| Browser demo with sample data | `pnpm dev` | `pnpm build` |
| Tauri desktop (release target) | `pnpm tauri dev` | `pnpm tauri build` |
| Experimental native viewer | `pnpm gpui:dev --temporary` | `pnpm gpui:build` |

Use the repository wrappers to prepare native dependencies and stage the
correct runtime. Bypassing them with `pnpm exec tauri` skips packaging steps.
See [installer targets and signing](docs/FFMPEG_PACKAGING.md) and
[repository scripts](scripts/README.md).

### Experimental GPUI viewer

```sh
pnpm gpui:prepare  # optional, prepare debug dependencies without opening a window
pnpm gpui:dev --temporary --folder /absolute/path/to/photos
pnpm gpui:dev --temporary tests/fixtures/DSC00529.ARW tests/fixtures/DSC00449.HIF
```

`gpui:dev` prepares dependencies automatically. On Windows, interactive setup
can prompt for missing MSYS2 packages. Development can continue without
playback if optional video tools are missing. See the [viewer guide](docs/GPUI.md)
for controls and shortcuts.

**Test on copies.** Temporary profiles isolate the catalog and caches.
Edits can still write adjacent XMP files and file commands can change originals.

By default GPUI shares Tauri's library, tags, Core settings and preview cache.
It stores layout, shortcuts and history separately in the local data directory
under `oxyviewer-gpui/core-v2/workspace-v1.json`. To isolate state across
restarts, set `OXY_GPUI_HOME` to a fresh absolute directory and omit
`--temporary`. Temporary runs and smoke tests always use a fresh profile.

To try panel density without changing the default interface, close the GPUI
window and set the top-level `density` field in `workspace-v1.json`. With
`OXY_GPUI_HOME`, the file is under `data/core-v2/`. Preserve the other fields.
The default `"standard"` keeps 30 px navigation rows and 44 px settings rows.
`"compact"` uses 26 and 40 px, and `"comfortable"` uses 34 and 48 px.
This GPUI-only preference also adjusts panel padding independently of text size.

`pnpm gpui:build` writes `target/release/oxyviewer-gpui` (`.exe` on Windows).
Windows x64 also builds an NSIS installer in `target/release/bundle/gpui/`.
A successful build replaces previous GPUI installers there. Archive them
elsewhere or use `--no-bundle` to build only the executable.

#### Visual checks

Restore [DSC00449.HIF and DSC00529.ARW](tests/fixtures/README.md) under
`tests/fixtures/`. Run `pnpm gpui:quality` on a Mac with Metal. It uses an
isolated profile and enables the `quality-check` feature.

For style changes, capture a baseline before editing. Repeat on the same Mac
with the same fonts, fixtures and display settings.

```bash
baseline=$(mktemp -d)
OXY_GPUI_SNAPSHOTS="$baseline" pnpm gpui:quality
# After the change, keep new captures in a separate directory.
current=$(mktemp -d)
OXY_GPUI_BASELINE="$baseline" OXY_GPUI_SNAPSHOTS="$current" pnpm gpui:quality
```

The baseline check compares 15 workspace scenes pixel for pixel, including
search, settings, navigation, large text and narrow layouts. In the 2× search
scene it skips only the exposed strips of the fading filter scrollbar.
Review other captures separately for changing paths, timings and scrollbars.
Every quality run also checks the painted sidebar height at each density and
verifies that the toolbar, canvas and status bar stay identical.

#### Smoke and performance checks

Rebuild without `quality-check` before measuring the release executable.

```sh
pnpm gpui:build --no-bundle
pnpm gpui:smoke tests/fixtures/DSC00529.ARW tests/fixtures/DSC00449.HIF
pnpm gpui:perf full 3 tests/fixtures/DSC00529.ARW tests/fixtures/DSC00449.HIF
pnpm gpui:perf heif 3 tests/fixtures/DSC00449.HIF
pnpm gpui:perf loop 15 tests/fixtures/DSC00529.ARW tests/fixtures/DSC00449.HIF
```

Smoke checks a real window, metadata, layout and shutdown. The HEIF probe
checks first-open tiles and cached JPEG reuse with sharpening on and off.
Loop mode samples process memory on macOS and Linux. Measure GPU memory
and actual presentation separately. See [zoom and rapid selection tests](docs/PERF_E2E.md#选择后立即放大).

### Experimental video playback

Open a clip in Loupe or use **File → Open video…** in GPUI for unknown
extensions. See [playback controls](docs/GPUI.md#play-a-video) and
[runtime setup and package checks](3rdpart/video/README.md).

For direct debug runs, prepare the runtime with `pnpm video:prepare`.
For the release probes below, use a moving clip longer than three seconds
with a known duration. On macOS set
`OXY_VIDEO_ALTERNATE` to a second clip to test switching. Seek timings exclude
compositor and display latency.

```sh
pnpm video:prepare --release
OXY_VIDEO_RUNTIME="$PWD/target/release/video" OXY_VIDEO_FIXTURE=/path/to/clip.mp4 \
  cargo test --locked --release -p oxy-core --features oxy-media/video-probes --test video_probe -- --include-ignored --skip native_matrix --test-threads=1 --nocapture
```

For the format matrix, use a new directory and a development FFmpeg with
libx264, libx265, libsvtav1 and prores_ks. The last command checks SDR, PQ
and HLG ramps on macOS. Keep `video-probes` out of distribution builds.

```sh
bash tests/perf/video-fixtures.sh target/video-fixtures
OXY_VIDEO_RUNTIME="$PWD/target/release/video" OXY_VIDEO_FIXTURES="$PWD/target/video-fixtures" \
  cargo test --locked --release -p oxy-core --features oxy-media/video-probes --test video_probe native_matrix -- --ignored --nocapture
OXY_VIDEO_RUNTIME="$PWD/target/release/video" OXY_VIDEO_FIXTURES="$PWD/target/video-fixtures" \
  cargo test --locked --release -p oxy-media --lib video::apple -- --ignored --test-threads=1 --nocapture
```

## Architecture and Performance Rules

- Keep React, Tauri and GPUI focused on presentation and platform integration.
  [Core](docs/ARCHITECTURE.md) owns application rules and scheduling.
  `oxy-media` owns native execution, pixels and leases. Keep
  `oxy-metadata-parser` independent.
- Follow the [data contracts](docs/architecture/05-data-and-state.md).
  Preserve user decisions during cache rebuilds and indexing. Route file
  operations through `oxy-core::files`. Use isolated `core-v2` test state.
- Read the [performance invariants](docs/PERFORMANCE_INVARIANTS.md) before
  changing browsing, queues or caches. Keep folder reads paged and
  non-recursive. Preserve cancellation and stale-result checks. Keep heavy
  work off UI and async threads.

## Tests and Verification

Add focused regression tests beside the changed logic. Exercise the scenario
with isolated state. Inspect visible changes in the running app and close
test instances afterwards.

| Change | Required checks |
| --- | --- |
| Frontend | `pnpm check`, `pnpm test`, `pnpm build` |
| Rust | After [native setup](#desktop-prerequisites), run the Rust commands below. Follow [Rust style](docs/RUST_STYLE.md). |
| Cross-boundary or IPC | Run both groups and the [contract checks](#ipc-contracts) for changed commands or types. |
| GPUI | Run the relevant [visual](#visual-checks) and [smoke checks](#smoke-and-performance-checks). |
| Browsing or media performance | Compare a release build on representative real files against the [budgets](docs/PERFORMANCE.md) using the [E2E harness](docs/PERF_E2E.md) or native probes. |
| Camera decoding, framing, metadata or GPUI delivery | Run the [camera suite](tests/cameras/README.md) on macOS with Metal. Check [native detail](tests/cameras/README.md#require-native-detail-from-the-same-file) and [latency](docs/PERFORMANCE.md#camera-service-budgets) separately. |
| Video | Run the [playback probes](#experimental-video-playback) for affected paths. |

```sh
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
```

### IPC contracts

Define camelCase wire types with their owning feature and export them via
`oxy-core::contracts`. Keep image bytes out of JSON IPC. Update
`apps/desktop/src/lib/api.ts` and the browser demo. Use `desktopInvoke.ts`
for typed calls and keep frontend-only projections in `src/types.ts`.

After changing serialized types or registered commands, regenerate
`apps/desktop/src/generated/` with the commands below. Test browser behavior
and event delivery separately.

```sh
pnpm contracts:generate
pnpm contracts:check
pnpm check
```

## Pull Requests

Update the [relevant guides](docs/README.md) with behavior or architecture
changes. Record durable design tradeoffs in an [ADR](docs/adr/README.md).

Explain the problem, solution, compatibility and performance impact. Link the
issue, list checks run and gaps, and include screenshots or a recording for UI
changes. Review the diff for secrets, local paths, build output and unrelated edits.

## Releases and CI

1. Match the versions in both `package.json` files, the Cargo workspace and
   `tauri.conf.json`. Add a nonempty [changelog](CHANGELOG.md) section for
   the version and run `pnpm release:check`.
2. Push the matching `v<major>.<minor>.<patch>` tag to run the full
   [release workflow](.github/workflows/ci.yml). After checks pass, CI publishes
   macOS DMG, Windows NSIS and portable ZIP, Linux DEB and AppImage packages
   with corresponding native sources. Release notes include the changelog
   section and [macOS instructions](docs/MACOS_INSTALLATION.md).

Use **Re-run failed jobs** to retry unchanged failures. Republishing a tag
replaces matching assets and refreshes the release notes.

For test packages, use **Actions → CI → Run workflow**. Choose `windows`
(default), `macos`, `linux` or `all`. Manual builds skip the frontend and
formatting job. Both `linux` and `all` run Clippy and workspace tests. Run
`all` on `main` to refresh shared caches after dependency changes.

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
