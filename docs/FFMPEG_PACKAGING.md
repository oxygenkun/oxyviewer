# Bundled FFmpeg

This guide covers the photo pipeline. The [video runtime](../3rdpart/video/README.md)
builds separate shared libraries on every platform from the same archive.

OxyViewer ships standalone `oxy-ffmpeg` and `oxy-ffprobe` programs built from
unmodified FFmpeg 9.1. On Windows the photo pipeline uses only these executables.
On macOS and Linux the pinned libheif FFmpeg decoder links the same
statically built libraries into the application, so the relink and
corresponding-source material below covers the application packages as well.
The source URL and SHA-256 are pinned in `3rdpart/ffmpeg/source.json`.

## Building installers

Use the repository wrapper, from the repository root:

```sh
pnpm tauri build
# Linux release targets (Tauri 2.13 also includes pacman in "all"):
pnpm tauri build --bundles deb,appimage
# macOS DMG installer:
pnpm tauri build --bundles app,dmg
# Windows multilingual NSIS EXE:
pnpm tauri build --bundles nsis
# Windows x64 native GPUI NSIS EXE:
pnpm gpui:build
```

The [GPUI build](../CONTRIBUTING.md#experimental-gpui-viewer) uses the same
FFmpeg checks, resource map and video runtime as the Windows Tauri package.
It runs the bundler on a staged copy of `oxyviewer-gpui.exe`.

`apps/desktop/scripts/tauri.mjs` prepares FFmpeg and libheif before
`build`/`bundle` and merges `tauri.bundle.json`. On macOS and Linux it also
prepares these dependencies before `dev`, because Cargo links the pinned
libheif and FFmpeg static prefixes. Only `build`/`bundle` merges the packaging
overlay. Do not bypass this wrapper with `pnpm exec tauri` for release builds.
The wrapper checks the locked Cargo graph before Tauri starts and passes
`--locked` to the build and dev runners. Run `pnpm deps:check` before direct
Cargo commands and pass `--locked` yourself.

The packaging overlay sets macOS `signingIdentity` to `-`, so Tauri signs the
embedded executables and the complete app bundle with an ad-hoc signature before
creating the DMG. This seals the resources and avoids shipping only the linker's
signature. It does not supply a Developer ID or Apple notarization; downloaded
apps can still require a user override in Privacy & Security. Future Developer
ID distribution can override the identity with `APPLE_SIGNING_IDENTITY` and use
Tauri's notarization credentials.

`pnpm ffmpeg:prepare` explicitly prepares and verifies the sidecars without
building the application; `pnpm native:prepare` additionally installs the
static prefix and the pinned libheif that links it on macOS and Linux.
Both static prefixes have local SHA-256 receipts for headers, libraries and
link metadata. Changes invalidate the cached build. libheif also records the
FFmpeg prefix digest in its build recipe and verifies the libavcodec and
libavutil archive paths selected by CMake.

On Windows x64, prepare the sidecars before building `oxy-media`. Its build
script runs the prepared executable on two synthetic 65 × 65 × 65 lattices
of full-range BT.2020 samples, PQ for Canon and HLG for Nikon. It checks the
BMP layout and embeds 823,875 RGB bytes per table from `OUT_DIR` in the viewer.
The [generator](../crates/oxy-media/src/backends/libheif/hdr/table.rs)
uses the same perceptual conversions as the preview fallbacks. No camera
files enter the build. A direct Cargo build without the executable leaves the
tables empty and uses the runtime FFmpeg route. Preparing the executable or
changing the generator triggers a rebuild.

Prerequisites: Node, Rust, curl, tar with xz support, Bash, GNU Make and a C
compiler; x86_64 builds also need NASM for SIMD. macOS uses Xcode command-line
tools. Linux uses the native compiler. Windows uses MSYS2 UCRT64 with
`make diffutils nasm mingw-w64-ucrt-x86_64-gcc`; set `OXY_FFMPEG_BASH` to its
`usr/bin/bash.exe` if MSYS2 is not installed at `C:/msys64`. Git Bash is not
a substitute. CI installs these prerequisites.

For a local Windows machine, install the same toolchain from PowerShell before
the first release build:

```powershell
winget install --id MSYS2.MSYS2 --exact --source winget --location C:\msys64 --silent --accept-package-agreements --accept-source-agreements
$env:MSYSTEM = 'UCRT64'
$env:CHERE_INVOKING = '1'
# Use separate shells: a core runtime update can terminate the first shell.
& C:\msys64\usr\bin\bash.exe --login -c 'pacman --noconfirm -Syuu'
& C:\msys64\usr\bin\bash.exe --login -c 'pacman --noconfirm -Syuu'
& C:\msys64\usr\bin\bash.exe --login -c 'pacman --noconfirm -S --needed make diffutils nasm mingw-w64-ucrt-x86_64-gcc'
pnpm tauri build
```

The two-stage update follows the [MSYS2 setup instructions](https://www.msys2.org/docs/ci/#other-systems).
The build wrapper selects UCRT64 itself, so subsequent builds work from a fresh
PowerShell without adding MSYS2 to the global PATH. `OXY_FFMPEG_DIR` only changes
runtime discovery; it does not provide the source-build prerequisites.

Supported native targets: macOS arm64/x86_64, Windows x86_64 MSVC application
(standalone FFmpeg compiled with MinGW UCRT), Linux arm64/x86_64 GNU.
Cross-compilation and macOS universal builds fail explicitly rather than
packaging a host-architecture executable. Set `OXY_FFMPEG_JOBS` to change the
default four build jobs.

The first build downloads and verifies the official source archive. Build
outputs and the archive live under `target/ffmpeg/<target>`; the pinned libheif
keeps its own download, source and build tree under `target/libheif/<target>` on
macOS and Linux, and the static prefixes that Cargo and CMake link against are
installed under `target/native/ffmpeg` and `target/native/libheif`. The staged
executables in `apps/desktop/src-tauri/binaries` have Tauri target suffixes;
installed executables are named `oxy-ffmpeg[.exe]` / `oxy-ffprobe[.exe]` beside
the application binary. Generated files are ignored by Git. Subsequent local
builds reuse those trees only when the source/recipe/target and binary checksums
match, and the capability and encode smoke checks still run when a build is
reused. CI does not cache them: every job that links the native libraries
prepares them from the pinned sources, so a release always ships binaries
compiled in the release run. Only the Rust dependency and Windows vcpkg caches
are reused there.

## Configuration and distribution materials

`3rdpart/ffmpeg/build.sh` disables external library autodetection, network
protocols, GPL, nonfree and version3 components. FFmpeg libraries are statically
linked into the two standalone LGPL programs; on macOS and Linux the same static
prefix is linked into OxyViewer by the pinned libheif FFmpeg decoder. Windows
also links compiler runtime support statically. System OS libraries remain
dynamic.
SIMD remains enabled; unrelated codecs and protocols are omitted.

The enabled features cover the existing HEIF path: MOV/HEIF demuxing, HEVC and
MJPEG decoding, JPEG/BMP encoding, file/pipe protocols, image outputs, scaling,
rotation/flips, crop, format conversion, unsharp and xstack. Rawvideo input and
split support the portable smoke test. Any new backend flags must be reflected
in the build recipe and verification.

Every package includes `licenses/ffmpeg` under its Tauri resources directory:

- The LGPL text and upstream license description.
- The source manifest and build scripts.
- Generated `config.h`, configure summary and version/build information.

The exact source archive is intentionally excluded from application and portable
installations because it is not needed at runtime. CI instead attaches one
checksum-verified `OxyViewer_<version>_FFmpeg_9.1_source.tar.xz` asset to the
matching GitHub Release. Keep the installed materials and the separate source
asset available when redistributing releases; together they allow rebuilding
the standalone FFmpeg programs. Update
`THIRD_PARTY_NOTICES.md` alongside version/configuration changes. No GPL or
nonfree third-party codec library is enabled by this recipe.

## Runtime resolution

`oxy-media` resolves the pair once. `OXY_FFMPEG_DIR` explicitly overrides the
directory for both programs (either the `oxy-` names or standard names).
Otherwise the installed `oxy-` pair is used. An incomplete installed pair fails
as a pair; it never mixes a bundled tool with an unrelated system executable.
Release builds do not use PATH/Scoop fallback. Debug builds retain system-tool
discovery when there is no bundled pair. No process is started during folder
opening solely to locate the programs.

To test a prepared pair outside a Tauri build, copy the target-suffixed files
into a temporary directory as `oxy-ffmpeg[.exe]` and `oxy-ffprobe[.exe]`, then
set `OXY_FFMPEG_DIR` to that directory. A Tauri build already places these names
beside the built application.

## Verification

Preparation checks both versions, license flags, required capabilities and
executes the composition/rotation/sharpening/scale pipeline to JPEG and BMP
with PATH cleared. CI extracts portable ZIP, DEB and AppImage packages and
checks the macOS app inside the DMG build output directly, verifying the
installed pair and license/build payload before publishing the installers.
It separately verifies the corresponding FFmpeg source archive before upload.
The Windows portable ZIP contains the application, both FFmpeg programs, and
the same license/build materials as the installers; CI expands
the finished ZIP and verifies that extracted layout before upload:

Extract the portable ZIP as a directory and launch `OxyViewer.exe` in place.
Keep `oxy-ffmpeg.exe`, `oxy-ffprobe.exe`, `video` and `licenses` beside the
application. The ZIP uses the installer resource map for the notices and
includes the [private video runtime](../3rdpart/video/README.md) separately.

```sh
node 3rdpart/ffmpeg/prepare.mjs --verify-bundle target/release/bundle/macos/OxyViewer.app
node scripts/release/verify-macos-signatures.mjs target/release/bundle/macos/OxyViewer.app target/release/bundle/dmg/*.dmg
```

The signature check verifies the main executable, both sidecars and the complete
app resource seal. It also mounts each finished DMG read-only and verifies its
embedded app, then unmounts it even if verification fails. CI requires this check
before uploading macOS artifacts; it checks signature integrity rather than
Gatekeeper approval or notarization.

The synthetic smoke test does not prove camera HEIF compatibility. Run real
HIF regression tests using the installed pair and the private fixture:

```sh
OXY_FFMPEG_DIR="$PWD/target/release/bundle/macos/OxyViewer.app/Contents/MacOS" \
  OXY_HIF_FIXTURE="$PWD/tests/fixtures/DSC00449.HIF" cargo test -p oxy-media
```

CI does not contain the private camera fixture; those tests can skip there.
The installed application should also be checked on each release platform
without a system FFmpeg installation. macOS signing/notarization must include
the external binaries via Tauri's normal signing workflow.

Dated local qualification results are retained in
[the September 2026 packaging report](research/ffmpeg-packaging-verification-2026-09.md).
