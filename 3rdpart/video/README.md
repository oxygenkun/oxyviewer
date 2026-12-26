# Video runtime

Both desktop hosts load the packaged libmpv client API 2.6 in process for
local playback and static posters. The [decision](../../docs/adr/0011-in-process-video.md)
describes resource ownership and failure isolation.

## Build

Run `pnpm video:prepare` for debug or `pnpm video:prepare --release` for a
release Cargo host. The Tauri and GPUI wrappers prepare the matching profile
for local playback. Missing optional tools can leave a photo-only build.
Packaging requires a successful build on the target OS and architecture.
Use the repository toolchain, C/C++ build tools, curl, tar, patch, pkg-config, make,
Meson, Ninja and NASM on x86. The [CI workflow](../../.github/workflows/ci.yml)
lists the full host setup.

- On macOS install Xcode command line tools and run
  `brew install pkg-config meson ninja libass dav1d dylibbundler`.
- On Ubuntu 24.04 install `meson ninja-build libass-dev
  libdav1d-dev libasound2-dev libpulse-dev libva-dev
  libdrm-dev libdisplay-info-dev libffmpeg-nvenc-dev zlib1g-dev
  libegl1-mesa-dev libx11-dev patchelf`. For headless checks add
  `libgl1-mesa-dri xvfb xauth`.
- On Windows x64 use the MSVC Rust host and MSYS2 UCRT64 for the shared
  libraries. Set `OXY_FFMPEG_BASH` if the MSYS2 bash path differs from
  `C:/msys64/usr/bin/bash.exe`. Both CI and GPUI development use the same
  [package list](msys2-packages.txt). It includes the Vulkan headers required
  by the libplacebo stubs even with Vulkan disabled. When a video build is
  needed, `pnpm gpui:prepare` and `pnpm gpui:dev` offer to install missing
  packages through pacman. For manual setup, run
  `pacman -S --needed - < 3rdpart/video/msys2-packages.txt` in UCRT64
  from the repository root.

[build.mjs](build.mjs) checks the archive hashes for [mpv 0.42.0](source.json),
[FFmpeg 9.1](../ffmpeg/source.json) and [libplacebo 7.387.0](placebo.json).
The last pin includes fast_float 8.0.2 and the build tools Jinja2 3.1.6
and MarkupSafe 3.0.3. [build.sh](build.sh) creates a
private prefix and verifies the six FFmpeg libraries selected by pkg-config.
FFmpeg disables GPL, nonfree, version3, network, encoders and muxers. This
build is independent of the [photo pipeline](../../docs/FFMPEG_PACKAGING.md).
mpv uses `-Dgpl=false`, no command-line player and no built-in X11 output.
Lua, JavaScript and C plugins are compiled out. This also removes built-in
scripts that could invoke a JIT in the hardened macOS process. The player
disables external references, playlists, side files and user configuration.

This build leaves Vulkan disabled. The host uses the OpenGL or D3D11
render API, and libplacebo provides color processing. Enabling Vulkan
would require additional dependencies and a separate presentation path
to benefit playback. This choice is independent of the GPL switch.
All targets apply [mpv-lut.patch](mpv-lut.patch) to the pinned sources.
It adds two private render-context parameters for uploading an optional
3D texture and checking shader failure in `gl_video`. The upload accepts
bounded, validated float samples on the render thread. This avoids loading
shader files or depending on gpu-next. The patch is included in the recipe
hash and the packaged sources under `licenses/video`. A compatible stock
libmpv can play video but cannot enable this preview.

On macOS, `patch` applies the upstream [CAMetalLayer build fix](https://github.com/mpv-player/mpv/commit/f32e7ef1e8cd31378a3fb171ed1fa887f8df501f)
and [opacity correction](https://github.com/mpv-player/mpv/commit/7f505de186ddcaeff6dabf48db79c9b8f8adc309)
to the Swift view.

Set `OXY_VIDEO_JOBS` to adjust build parallelism (default 4). The cache
under `target/video-runtime/runtime` verifies the host, recipe and staged
file hashes. Remove this generated directory to rebuild after changing
system dependencies. The local host uses `video/` next to the executable.
Production builds never look up libmpv in PATH, a user's media folder or
a test environment variable.

## Packages and replacement

Use `pnpm tauri build` or [`pnpm gpui:build` on Windows x64](../../CONTRIBUTING.md#experimental-gpui-viewer)
to stage the libraries and notices in the installer.

| Host | Library location and presentation |
| --- | --- |
| macOS | `Contents/Frameworks/libmpv.2.dylib` and its private dependencies using `@loader_path`. OpenGL, IOSurface and VideoToolbox. |
| Windows x64 | `video/libmpv-2.dll` beside the application directory's other resources, including its UCRT64 import closure. D3D11 textures, DirectComposition and WASAPI. |
| Ubuntu 24.04 | `usr/lib/oxyviewer/video/libmpv.so.2` with private FFmpeg and libplacebo libraries and an `$ORIGIN` search path. System libass, dav1d, EGL, audio and driver libraries are required, including for extracted AppImages. X11 or XWayland only. |

To replace a library, rebuild from matching sources with the same client
ABI and LGPL configuration, close the app and install the replacement and
its dependencies at the paths above. Re-sign modified macOS bundles and
their libraries. Ad-hoc signing uses `video-adhoc.plist` to allow libraries
without a Team ID while retaining hardened runtime. This exception also
applies to the ad-hoc signed photo tools in the bundle. With
`APPLE_SIGNING_IDENTITY` set to a Developer ID, sign the app and libraries
with the same team. Verify notarization separately.

The package includes the recipe, generated configuration, upstream license
files and a manifest of staged hashes and dependency versions under
`licenses/video`. Final macOS signing changes binary hashes. CI attaches
matching mpv, FFmpeg, libplacebo and fast_float sources to releases.
For bundled FreeType we include the [FTL text](FTL.TXT) from
[FreeType 2.14.3](https://github.com/freetype/freetype/blob/VER-2-14-3/docs/FTL.TXT).
The staging step also supplies LGPL 2.1 texts for libintl and GLib when
the package manager omits them. Host packages can vary between builds.
Review the [upstream terms](mpv/Copyright),
the actual transitive libraries, their notices and corresponding source
requirements before distributing each build, including commercial builds.

## Verification

Run `node 3rdpart/video/verify.mjs <app-or-extracted-package>` on the target
OS. The verifier checks the manifest, configuration, licenses and package
layout. It rejects unlisted libraries in the video library directory and
runs the packaged host with `--check-video-runtime` without opening UI or a
database. On macOS also run `node scripts/release/verify-macos-signatures.mjs
<app-or-dmg>`. For a DMG this checks the signature and runs the video
verifier directly on the read-only mounted application.

For a local smoke test with generated Y4M files, run the following after
preparing the release profile. On Linux prefix Cargo with `xvfb-run -a` for
a headless session.

```sh
OXY_VIDEO_RUNTIME="$PWD/target/release/video" \
  cargo test --locked -p oxy-media --lib video:: -- --include-ignored --skip video::apple --test-threads=1
```

CI runs `pnpm perf:e2e --scenario video-playback --app <executable>`
against the macOS application, extracted Windows portable ZIP and extracted
Linux deb. The [WebView harness](../../docs/PERF_E2E.md) opens a generated
clip in the gallery and checks native session progress, pause, seek, resume
and release. On headless Linux set `GDK_BACKEND=x11` and use `xvfb-run -a`.

Use [the release probes](../../CONTRIBUTING.md#experimental-video-playback)
for real footage, HDR ramps, high resolutions and seek measurements. Only
unit tests and integration builds with `oxy-media/video-probes` accept
`OXY_VIDEO_RUNTIME`. Never enable that feature for distribution.
