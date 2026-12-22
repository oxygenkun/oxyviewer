# Third-Party Notices

This repository is structured to preserve the option of proprietary
distribution. Before shipping installers, record the exact versions and
licenses of every bundled dependency here.

Native runtime components:

Pixel preparation also uses the pinned Rust crate `fast_image_resize` 5.2.2
(MIT OR Apache-2.0), with default features disabled and no Rayon thread pool.
Its source and checksum are resolved through Cargo.lock. Retain its chosen
license and copyright notice in binary distributions.

| Component | Purpose | Intended integration |
| --- | --- | --- |
| [libloading 0.8.9](https://github.com/nagisa/rust_libloading) | Loads the private libmpv client API | ISC |
| [mpv 0.42.0](https://github.com/mpv-player/mpv/blob/v0.42.0/Copyright) | In-process playback and posters | Shared libmpv built with `-Dgpl=false` (LGPL-2.1-or-later configuration). See `licenses/video/mpv` for upstream terms and configuration. The matching source is attached to the release. The macOS build includes [upstream Swift fixes](3rdpart/video/mac-no-vulkan.patch). |
| [libplacebo 7.387.0](3rdpart/video/placebo.json) | Shared color processing library for libmpv | LGPL-2.1-or-later. See `licenses/video/libplacebo/LICENSE`. |
| [fast_float 8.0.2](https://github.com/fastfloat/fast_float/tree/v8.0.2) | Headers for libplacebo | MIT. See `licenses/video/libplacebo/fast_float-LICENSE-MIT`. |
| FFmpeg 9.1 (video) | Separate shared decoder libraries for libmpv on all three platforms | LGPL-2.1-or-later configuration, GPL, nonfree and version3 disabled. See `licenses/video/ffmpeg`, the [build recipe](3rdpart/video/README.md) and `licenses/video/runtime.json` for dependency information. |
| GPUI and gpui_platform 0.3.0 | Experimental GPUI viewer only | [Apache-2.0](https://github.com/zed-industries/gpui/blob/main/LICENSE-APACHE). Include the license and any applicable notices when distributing this binary. No example fonts or example artwork are imported. |
| [GPUI Kit](https://github.com/longbridge/gpui-kit), GPUI Base, GPUI Component and GPUI Kit Assets 1.0.0 | Controls, text editing, themes and assets for the experimental GPUI viewer | Apache-2.0. Include the license and applicable notices with the GPUI binary. |
| Lucide 1.43.0 | SVG glyphs embedded by GPUI Kit Assets | ISC and MIT. Retain the [upstream icon notices](apps/desktop-gpui/LICENSE-LUCIDE) with the GPUI binary. |
| [ICU4X](https://github.com/unicode-org/icu4x) icu_collator 2.4.1, icu_collator_data and icu_locale_core 2.4.0 | Locale-aware GPUI folder ordering | Unicode-3.0. Include the Unicode license and notices for code and data. |
| [utf16_iter](https://github.com/hsivonen/utf16_iter) 1.1.0 and [write16](https://github.com/hsivonen/write16) 1.0.0 | ICU4X string support | Apache-2.0 OR MIT |
| [Jiff](https://github.com/BurntSushi/jiff) 0.2.46 | Local timestamps in the GPUI inspector | Unlicense OR MIT |
| drag 2.1.1 + GTK 0.19 support (CrabNebula) | Native file drag from Grid/Loupe via AppKit on macOS and GTK on Linux | [Upstream commit 27a96eb](https://github.com/crabnebula-dev/drag-rs/commit/27a96ebe53cc60e1717c0e5f1e4c8f73133f30c9) pinned in Cargo.lock and distributed under its MIT option. Upstream copyright and license retained in `3rdpart/drag/LICENSE_MIT` and bundled under `licenses/drag` |
| FFmpeg 9.1 | HEIF probing, HEVC decoding and JPEG/BMP tile output; on macOS/Linux also the HEVC decoder inside libheif | Unmodified pinned source, LGPL-2.1-or-later build with GPL/nonfree/version3 disabled; standalone `oxy-ffmpeg` / `oxy-ffprobe` programs plus a static library prefix that the application links into itself on macOS and Linux. License and build recipe bundled under `licenses/ffmpeg`, corresponding source attached to each GitHub Release |
| LibRaw 0.22.3 | RAW preview extraction and decoding | Pinned upstream Git submodule, statically linked under the CDDL-1.0 option; release legal review pending |
| OxyViewer metadata parser (SiftX fork at `fcf8e3d`) | Pure-Rust EXIF/XMP/IPTC/ICC/MakerNote reads | Modified image-only fork, statically linked under the MIT OR Apache-2.0 license; upstream notices retained |
| libheif 1.23.7 | HEIF/HEIC decoding | Statically linked from the pinned source with the pinned FFmpeg decoder on macOS/Linux, and from the pinned vcpkg revision with the libde265 decoder on Windows; codec licenses reviewed per platform. libheif is LGPL-3.0-only; the MIT terms in its `COPYING` cover only the sample applications and language wrappers, which are not redistributed here |
| libde265 1.1.3 | Windows HEVC decoding in libheif | Statically linked through the pinned vcpkg libde265 feature. See the [upstream license](https://github.com/strukturag/libde265/blob/v1.1.3/COPYING) and the vcpkg port copyright file |
| libjpeg-turbo 3.2.2 | JPEG thumbnail decoding and tile coefficient stitching | Pinned upstream Git submodule, statically linked with SIMD; IJG/BSD-3-Clause/zlib notices retained in `3rdpart/libjpeg-turbo/LICENSE.md` and `README.ijg` |
| sqlite-vec 0.1.9 | Local person feature distance functions | Pinned Cargo crate compiling its C source into the application; upstream MIT OR Apache-2.0 license. Include the chosen license text and copyright notice in distributed packages |
| ONNX Runtime DirectML 1.24.4 | Optional Windows person inference | Official Microsoft.ML.OnnxRuntime.DirectML NuGet package; archive and DLL SHA-256 pinned in `crates/oxy-people/src/environment/ort.rs`; explicit install retains MIT license and upstream third-party notices beside DLLs |
| DirectML 1.15.4 | GPU execution for standalone ORT | Official Microsoft.AI.DirectML NuGet dependency, pinned archive and DLL SHA-256; binary covered by Microsoft Software License Terms in upstream LICENSE.txt (not the MIT sample-code license); license and third-party notices retained beside DLLs |
| ExifTool | Optional metadata compatibility/write worker | Separate process; Artistic/GPL terms reviewed before release |

OxyViewer does not link Exiv2 because the product must retain the option of
closed-source commercial distribution.

The video runtime may include FreeType, GNU libintl and GLib through
libass. Portions of this software are copyright © 1996–2026 The FreeType
Project (https://freetype.org). All rights reserved. We use the
[FreeType License](3rdpart/video/FTL.TXT). The GNU gettext runtime library
[libintl](https://www.gnu.org/software/gettext/) and GLib use LGPL-2.1-or-later.
The gettext package's GPL notice also covers tools outside this runtime.
See `licenses/video/runtime.json` for the packaged files and
`licenses/video` for license texts and recorded dependency versions.

This software uses FFmpeg under the GNU Lesser General Public License version
2.1 or later. Build instructions and the pinned source manifest accompany the
application in its `licenses/ffmpeg` resources. The exact corresponding FFmpeg
source archive is a separate asset on the matching GitHub Release. See
[`docs/FFMPEG_PACKAGING.md`](docs/FFMPEG_PACKAGING.md) for the pinned source and
distribution procedure. For photo processing on Windows, FFmpeg is linked only into the standalone
`oxy-ffmpeg` / `oxy-ffprobe` programs. On macOS and Linux the pinned libheif
FFmpeg decoder links the same LGPL-2.1-or-later libraries into the OxyViewer
application, so those packages must keep the FFmpeg relink material and
corresponding source available for the application as well.

libheif is distributed under the GNU Lesser General Public License version 3.
Its upstream license text and build recipe accompany the application in its
`licenses/libheif` resources, and `3rdpart/libheif/source.json` pins the exact
corresponding source for the linked version. Keep those materials and the
relink material available for every package that links libheif statically.

This software is based in part on the work of the Independent JPEG Group.
libjpeg-turbo copyright and license texts are retained in
[`LICENSE.md`](3rdpart/libjpeg-turbo/LICENSE.md) and
[`README.ijg`](3rdpart/libjpeg-turbo/README.ijg); include these notices when
distributing binaries that contain the static JPEG backend.
