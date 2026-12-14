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

Set `VCPKG_ROOT` to that checkout again in new shells. After switching roots,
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
the locked Cargo graph and the clean submodule commits recorded in HEAD. It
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
Metal shaders on macOS. The existing Tauri app remains the release target.

```bash
pnpm gpui:dev
pnpm gpui:dev --temporary
pnpm gpui:dev --temporary --folder /absolute/path/to/photos
pnpm gpui:dev tests/fixtures/DSC00529.ARW tests/fixtures/DSC00449.HIF
pnpm gpui:build
pnpm gpui:smoke tests/fixtures/DSC00529.ARW tests/fixtures/DSC00449.HIF
pnpm gpui:perf full 3 tests/fixtures/DSC00529.ARW tests/fixtures/DSC00449.HIF
pnpm gpui:perf heif 3 tests/fixtures/DSC00449.HIF
```

The standalone binary is `target/release/oxyviewer-gpui` (`.exe` on Windows).
Pass paths in viewing order or choose multiple photos in the native picker.
**Add library folder** registers a root and schedules core indexing. Click a
root or tree node to replace the session with that directory. The grid opens
with up to 128 photos, then appends pages of up to 512. The arrow moves a root
up. Removing a root requires confirmation and keeps the files on disk.
Use `--folder` to browse without registering a root.

The left sidebar combines filename, minimum rating, flag, color, selected
extension and tag filters. Results fill in as background summaries arrive.
The right inspector edits the **active photo only**, even with a range selected.
Choose **+ New tag** to create a tag, then click the tag to assign or remove it.
For text fields, type or paste and press Enter to save or Escape to cancel.
**Edits can write a real adjacent XMP file even with `--temporary`.** Test on
copies. A temporary profile isolates the catalog and caches only.

Loupe starts with a preview up to 4096 px and loads full detail asynchronously.
Drag or scroll to pan, use a mouse wheel, pinch or +/- to zoom and double-click
to toggle 100%. Set `OXY_GPUI_HEIF_TILES=1` to request native HEIF tiles on a
cold cache. `OXY_GPUI_HIF_SHARPEN=1` opts into the core Sony HIF policy.
See the [P3–P6 measurements and remaining gaps](docs/research/2026-12-14-gpui-p3-p6.md).

GPUI keeps its own library, panel settings and preview cache under
`oxyviewer-gpui/core-v2` in the platform's local data and cache directories.
The Tauri profile stays separate. For a repeatable test across restarts,
set `OXY_GPUI_HOME` to a fresh absolute path. Its `data` and `cache` directories
become the two roots. The `--temporary` option and smoke runs always use a
fresh temporary profile, even when this variable is set.

Use Command on macOS and Control elsewhere for the shortcuts below.

| Shortcut | Action |
| --- | --- |
| Cmd/Ctrl + O | Open photos |
| Cmd/Ctrl + Shift + O | Add a library folder |
| Cmd/Ctrl + F | Filter the session by filename. Type or paste, then press Enter to open the first match. Escape clears the filter. |
| G / E or Enter | Grid / Loupe |
| Arrow keys | Navigate photos. Hold Shift to select a range in the grid. |
| Cmd/Ctrl + click or A | Toggle one selection or select all matches |
| 0–5 | Clear or set the active photo rating |
| P / X / U | Pick, reject or clear the flag |
| Space, Cmd/Ctrl + 0 or 1 | Toggle zoom, fit or view at 100% |
| Cmd/Ctrl + B or I | Toggle the sidebar or inspector |
| F1 / F11 | Toggle the shortcut guide / full screen |
| Cmd/Ctrl + W | Close the window |

The smoke runner accepts one or more local photos, including repeated paths.
Restore the camera fixtures first or supply your own. It opens a real window,
dispatches the 100% command, alternates between 680 and 1040 logical pixels
with successive photos, checks the panel layout, focus, previous drawable
release and selected metadata, and verifies completion and shutdown. The reported frame callback
is a timing proxy. Actual GPU presentation and memory require separate checks.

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

Public Rust types live with their feature and are exported through
`oxy-core::contracts`. After editing a serialized contract, run
`pnpm contracts:generate`, then `pnpm contracts:check`. The pinned ts-rs generator
writes `apps/desktop/src/generated/contracts.ts`; do not edit this file by hand.
The generator uses an explicit type registry and maps JSON IPC integers to
JavaScript numbers. Its `contracts` feature is optional and is not part of the
desktop release runtime. CI checks generated-file drift after preparing native
dependencies and includes the generator in Clippy.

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
FFmpeg source archive.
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
