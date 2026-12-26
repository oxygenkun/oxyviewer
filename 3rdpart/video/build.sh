#!/usr/bin/env bash
# Build only the shared playback libraries. The separate photo tools and
# static libheif prefix must never enter this dependency graph.
set -euo pipefail
host=$1
work=$2
if command -v cygpath >/dev/null; then work=$(cygpath -u "$work"); fi
cd "$work"
(cd mpv && patch -p1 < "$3")
prefix="$work/prefix"
jobs=${OXY_VIDEO_JOBS:-4}
ff=(--enable-shared --disable-static --disable-doc --disable-debug --disable-programs
    --disable-autodetect --disable-network --disable-gpl --disable-nonfree --disable-version3
    --disable-avdevice --disable-encoders --disable-muxers --disable-indevs --disable-outdevs
    --disable-protocols --enable-protocol=file,pipe --enable-libdav1d --enable-zlib)
mpv=(-Dgpl=false -Dcplayer=false -Dlibmpv=true -Dauto_features=disabled
     -Dlua=disabled -Dzlib=enabled -Dvector=enabled -Dbuild-date=false)
case "$host" in
  *-apple-darwin)
    ff+=(--enable-videotoolbox --enable-audiotoolbox)
    mpv+=(-Dcocoa=enabled -Dgl-cocoa=enabled -Dvideotoolbox-gl=enabled
          -Dswift-build=enabled -Dcoreaudio=enabled -Davfoundation=enabled -Diconv=enabled)
    ;;
  *-unknown-linux-gnu)
    ff+=(--enable-vaapi --enable-libdrm --enable-ffnvcodec --enable-nvdec)
    mpv+=(-Dcuda-hwaccel=enabled -Dcuda-interop=enabled -Dplain-gl=enabled -Degl=enabled -Dalsa=enabled -Dpulse=enabled -Diconv=enabled
          -Ddrm=enabled -Dvaapi=enabled -Dvaapi-drm=enabled)
    ;;
  x86_64-pc-windows-msvc)
    ff+=(--target-os=mingw32 --arch=x86_64 --cc=gcc --cxx=g++ --enable-d3d11va --enable-dxva2)
    mpv+=(-Dwin32-threads=enabled -Dgl=disabled -Dwasapi=enabled -Dd3d11=enabled -Dd3d-hwaccel=enabled
          -Dshaderc=enabled -Dspirv-cross=enabled)
    ;;
  *) echo "Unsupported video target: $host" >&2; exit 1 ;;
esac
(
  cd ffmpeg
  bash ./configure --prefix="$prefix" "${ff[@]}" | tee configure-summary.txt
  grep -q '^License: LGPL version 2.1 or later$' configure-summary.txt
  make -j "$jobs" install
)
# mpv renders with its GL or D3D11 backend. Only libplacebo's core and
# color routines are required. Use the pinned Python template sources.
export PYTHONPATH="$work/libplacebo/3rdparty/jinja/src:$work/libplacebo/3rdparty/markupsafe/src"
meson setup placebo-build libplacebo --prefix="$prefix" --libdir=lib --buildtype=release \
  --wrap-mode=nodownload --default-library=shared -Dauto_features=disabled -Ddemos=false -Ddovi=enabled
meson compile -C placebo-build -j "$jobs"
meson install -C placebo-build
export PKG_CONFIG_PATH="$prefix/lib/pkgconfig"
# Do not let a system FFmpeg satisfy any one of mpv's six dependencies.
for lib in libplacebo libavcodec libavformat libavfilter libavutil libswscale libswresample; do
  dir=$(pkg-config --variable=prefix "$lib")
  if command -v cygpath >/dev/null; then dir=$(cygpath -u "$dir"); fi
  test "$dir" = "$prefix"
done
meson setup mpv-build mpv --prefix="$prefix" --libdir=lib --buildtype=release \
  --wrap-mode=nodownload --default-library=shared "${mpv[@]}"
grep -q '^#define HAVE_GPL 0$' mpv-build/config.h
meson compile -C mpv-build -j "$jobs"
meson install -C mpv-build
