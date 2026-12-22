# ADR 0011 — In-process playback with a private LGPL build of libmpv

## Status

Accepted.

## Context

The viewer has AGPL and commercial licensing options. System mpv packages
and prebuilt DLLs can include GPL-only components. The old helper added
framing, handle transfer, launch and shutdown work to every clip and poster.
Its process boundary also contained native crashes and allowed forced shutdown.

## Decision

Build a shared libmpv with GPL-only files excluded and a separate shared
FFmpeg decoder build from the pinned source. Pin shared libplacebo alongside
mpv 0.42.0 for a consistent color processing API. Keep the photo tools and
libheif build unchanged. Audit generated configuration, library dependencies,
license material and corresponding sources for every release. See the
[build guide](../../3rdpart/video/README.md).

Both hosts use the same Rust playback controller. Only a media worker loads
the packaged client API, opens a fresh decoder and supplies a verified,
read-only file handle. Every decoder owns its stream callback context.
Commands use bounded queues. Frames replace the latest unconsumed frame
for the active seek generation. WebView IPC carries only controls, geometry
and state. See the [presentation contract](../architecture/03-preview-pipeline.md).

- macOS uses the OpenGL render API and hands leased IOSurfaces directly to
  Core Animation.
- Linux owns an EGL context on the X11 or XWayland child. This avoids mpv's
  GPL-only X11 output. A compatible render node can provide VA-API interop.
- Windows passes a D3D11 swap chain texture to the mpv render API. A
  DirectComposition visual above the host draws the video with transparent
  areas for controls. No child video HWND or CPU frame transfer is required.
  GPUI 0.3 does not draw Windows surfaces, so the visual shares the host
  window but is outside the GPUI scene. The media worker owns a separate
  device with WARP fallback.
- Posters use the software render API with audio disabled and retain one of
  two permits until the decoder exits, even if the caller has timed out.

### macOS rendering

VideoToolbox hardware decoding works independently of the presentation API.
mpv 0.42.0's [macvk window backend](https://github.com/mpv-player/mpv/blob/v0.42.0/video/out/vulkan/context_mac.m)
creates a Vulkan surface on a Metal layer. Enabling it does not add an
`MTLTexture` target to the [libmpv render API](https://github.com/mpv-player/mpv/blob/v0.42.0/include/mpv/render.h).
GPUI 0.3's Metal surface renderer accepts full-range 8-bit bi-planar YCbCr.
The current IOSurfaces hold display-ready BGRA, so using that element would
require another conversion or a renderer change.

| Option | Benefit | Cost |
| --- | --- | --- |
| Keep OpenGL → IOSurface → Core Animation | Both hosts share the tested output. Frames can advance independently of UI refreshes. | OpenGL is deprecated. Tauri's sibling layer needs a toolbar mask and the producer waits for GPU completion in [`oxy_video_lease`](../../crates/oxy-media/src/video/apple.m). |
| Composite IOSurface in GPUI's Metal scene | GPUI controls, popovers and clipping can follow normal scene order. | Extend the renderer for BGRA or convert each frame to YCbCr. Retain leases through GPU completion and schedule frame-driven redraws. OpenGL remains in the producer and Tauri needs its own presentation path. |
| Add a private libmpv backend for native Metal rendering | VideoToolbox buffers could feed Metal directly. Both hosts could still consume IOSurfaces. | Maintain a versioned extension, handle software-decoded frames, reproduce color conversion, tone mapping and rotation, and verify synchronization. Scene integration is a separate decision. |

We retain the first option for both hosts. It has [release measurements](../research/2026-12-22-in-process-video.md)
and requires no private Metal interface or changes to GPUI. On macOS the GPUI
host embeds the Core Animation view with `NativeView`. GPUI places the view
behind its canvas and clears the corresponding area in scene order. Menus,
tooltips and controls can cover the video without per-overlay masks.
Revisit the second for effects requiring direct texture access and the third for OS compatibility
or a measured GPU bottleneck. Compare visible frame timing, power and HDR
mapping on identical footage before switching.

## Consequences

Missing libraries fail video requests without preventing photo use.
Native crashes can terminate the viewer. A blocked filesystem or driver call
can keep a worker alive after cancellation. Shutdown waits up to 350 ms on
the controller worker and leaves cleanup to the owning decoder. It must
never unload the library or free a callback, child or surface still in use.
A new selection has independent state and cannot accept the old result.

The dual license for project code is unchanged. Library build flags alone
cannot establish compliance for a complete distribution. Review the actual
dependency closure and preserve the ability to rebuild and replace the shared
libraries. Ad-hoc macOS builds require a library validation exception because
they lack a Team ID. Developer ID packages use normal validation.
