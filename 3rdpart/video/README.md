# Video runtime

For [local development](../../CONTRIBUTING.md#experimental-video-playback),
the GPUI and Tauri launch scripts prepare the matching Cargo profile and
check `oxy-video --check-runtime` before starting the host. For direct Cargo
builds, run `pnpm video:prepare` or `pnpm video:prepare --release`. The helper
must be beside the host executable. The viewer never searches the media
directory or PATH for a missing helper.

The Tauri packaging wrapper builds the locked Rust helper with the
`video-helper` feature in a separate Cargo invocation. The main executable
does not link libmpv. The [preparation script](prepare.mjs) stages a private
copy under `target/video-runtime`. It preserves the photo FFmpeg inputs.

| Platform | Build host | Package and rendering |
| --- | --- | --- |
| macOS | Native architecture, Homebrew mpv with libmpv client API 2.x, pkg-config, dylibbundler, Xcode command line tools | The app contains `Contents/MacOS/oxy-video-player` and its shared library closure in Frameworks. OpenGL renders into shared IOSurfaces. |
| Windows x64 | MSVC, Visual Studio C++ tools, curl.exe and tar.exe | The script checks the pinned [mpv development archive](https://github.com/shinchiro/mpv-winbuild-cmake/releases/tag/20261210), creates an MSVC import library from the DLL exports, and ships the DLL and its required [Vulkan loader](https://vulkan.lunarg.com/sdk/home/) beside the helper for NSIS and portable ZIP. D3D11 presents into a child HWND. |
| Linux | Ubuntu 24.04 with libmpv-dev and pkg-config | DEB declares libmpv2. Treat libmpv2 as a host prerequisite for AppImage too. Rendering uses EGL in a child X11 window, including XWayland. |

The Windows package includes reference mpv license files from mpv 0.41.0
under [mpv](mpv/). macOS copies installed formula notices and SBOMs where
available. The manifest in `licenses/video/runtime.json` records the version
and staged hashes before final signing. macOS and Linux use build-host
packages, so those dependencies are not byte-for-byte pinned. Archive the
exact sources, build configuration, licenses and notices of the actual
runtime and its dependencies for redistribution review. The reference
license files alone do not document every dependency in the Windows build.
Review the [upstream copyright file](https://github.com/mpv-player/mpv/blob/master/Copyright)
before distribution, including commercial distributions.

For ad-hoc macOS builds the video executable retains its own ad-hoc signature
because there is no Team ID for library validation. The main executable and
photo tools retain Tauri's hardened runtime. Developer ID builds should use
the same identity for the helper and its libraries. Signing with a Developer
ID and notarization require separate verification.

Run `node 3rdpart/video/verify.mjs <app-or-extracted-package>` on the target OS.
The verifier starts the packaged helper with `--check-runtime` and checks
the version and native dependencies. The CI fixture test takes the absolute
path of the packaged helper in `OXY_VIDEO_HELPER` and runs
`cargo test --locked -p oxy-media --lib video::runtime_tests -- --ignored --test-threads=1`.
It generates a local clip with a Unicode name, reads one bounded poster and,
on Windows or X11, checks the embedded video clock while the pipe carries
no pixels. Linux CI uses Xvfb. This smoke test cannot assess physical display
latency, HDR monitor output or hardware decoding on a particular GPU.
