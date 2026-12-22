# Third-Party Native Components

This directory records the pinned source or packaging definition for native
components shipped with OxyViewer. Source acquisition is kept reproducible, but
each component retains the upstream build system appropriate to its artifact.

| Component | Pinned source | Integration |
| --- | --- | --- |
| drag 2.1.1 + GTK 0.19 support | [Upstream commit 27a96eb](https://github.com/crabnebula-dev/drag-rs/commit/27a96ebe53cc60e1717c0e5f1e4c8f73133f30c9) pinned in the desktop Cargo.toml and Cargo.lock | AppKit and GTK file drag. Tauri 2.13 requires the same GTK 0.19 bindings. Windows uses the application's OLE adapter. |
| LibRaw 0.22.3 | `3rdpart/libraw` Git submodule | Static library linked into OxyViewer |
| libjpeg-turbo 3.2.2 | `3rdpart/libjpeg-turbo` Git submodule | Static JPEG library. On MSVC, `WITH_CRT_DLL` follows the Rust target's C runtime selection so the library and its wrappers use the same CRT. |
| libheif 1.23.7 | URL and SHA-256 in `3rdpart/libheif/source.json`, built with the pinned FFmpeg decoder on macOS/Linux; the vcpkg curated registry at revision `b7231dbf6f3963041f39f89a6fe3765528c5e3b3` (libde265 1.1.3 decoder) on Windows | Static native library linked through `libheif-rs` |
| [libmpv 0.42.0](video/README.md) | SHA-256 in `video/source.json`, built with GPL disabled and a private shared build of the pinned FFmpeg source | Client API 2.6 loaded in process from the package. See `licenses/video/runtime.json` |
| [libplacebo 7.387.0](video/placebo.json) | Pinned archive and fast_float 8.0.2 headers, built privately for libmpv | Shared library with notices under `licenses/video/libplacebo` |
| FFmpeg 9.1 | URL and SHA-256 in `3rdpart/ffmpeg/source.json` | Standalone `oxy-ffmpeg` and `oxy-ffprobe` sidecars, plus the static prefix that libheif links on macOS/Linux |
| sqlite-vec 0.1.9 | Exact Cargo version in `Cargo.toml` and checksum in `Cargo.lock` | Statically compiled C SQLite extension used by the rebuildable person feature cache |
| ORT DirectML 1.24.4 + DirectML 1.15.4 | Official NuGet URLs, package and DLL SHA-256 in `crates/oxy-people/src/environment/ort.rs` | Explicit optional Windows runtime download; atomic version directory with licenses/notices; no WinML dependency in the main flow |

Build prerequisites and commands belong in [CONTRIBUTING.md](../CONTRIBUTING.md).
For FFmpeg-specific packaging, verification, and redistribution requirements,
see [the FFmpeg packaging guide](../docs/FFMPEG_PACKAGING.md).

macOS and Linux build both components from the pinned sources through
`pnpm native:prepare`: FFmpeg installs a static prefix under `target/native/ffmpeg`
and libheif links that prefix with `WITH_FFMPEG_DECODER=ON`, so HEVC decoding does
not depend on a host codec. Windows keeps the earlier arrangement: libheif comes
from the vcpkg revision that `.github/workflows/ci.yml` checks out, decodes HEVC
through libde265, and is not linked against FFmpeg. CI and local Windows setup
read the same revision from `libheif/vcpkg.json`. The build guard checks the
installed package versions and the selected decoder before invoking Cargo.

Native components must be pinned by version or immutable source revision, built
for every supported target, and recorded in `THIRD_PARTY_NOTICES.md`. They must
not be silently sourced from an untracked developer system installation.
