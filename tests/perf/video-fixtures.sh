#!/usr/bin/env bash
# Local, synthetic, reproducible media for the standalone playback probes.
# Use a development FFmpeg with x264, x265, SVT-AV1 and ProRes support.
set -eu
root=${1:?provide a new directory for the fixtures}
mkdir "$root"
encode() {
  local name=$1 size=$2 rate=$3
  shift 3
  ffmpeg -nostdin -loglevel error -f lavfi -i "testsrc2=size=$size:rate=$rate:duration=5" \
    -threads 4 -g "$rate" "$@" "$root/$name"
}
encode 4k60.mkv 3840x2160 60 -c:v libx264 -preset ultrafast
encode 8k.mp4 7680x4320 12 -c:v libx265 -preset ultrafast -x265-params pools=3:log-level=error -tag:v hvc1
encode main10.mp4 1920x1080 30 -pix_fmt yuv420p10le -c:v libx265 -preset ultrafast -x265-params pools=3:log-level=error -tag:v hvc1
encode av1.webm 1280x720 24 -c:v libsvtav1 -preset 11 -svtav1-params lp=3
encode prores.mov 1920x1080 24 -c:v prores_ks -pix_fmt yuv422p10le -profile:v 2
encode wide.avi 720x576 25 -vf setsar=64/45 -c:v mpeg4
encode landscape.mp4 640x360 30 -c:v libx264 -preset ultrafast
ffmpeg -nostdin -loglevel error -display_rotation:v:0 90 -i "$root/landscape.mp4" -c copy "$root/portrait.mp4"
# Synthetic flags exercise PQ / HLG detection only. Not a calibrated HDR chart.
for transfer in smpte2084 arib-std-b67; do
  ffmpeg -nostdin -loglevel error -i "$root/main10.mp4" -c copy \
    -bsf:v "hevc_metadata=colour_primaries=9:transfer_characteristics=$([ "$transfer" = smpte2084 ] && echo 16 || echo 18):matrix_coefficients=9" \
    -color_primaries bt2020 -color_trc "$transfer" -colorspace bt2020nc "$root/$transfer.mp4"
done
# One local H.264 stream with new SPS and dimensions at the two-second mark.
for size in 640x360 1280x720; do
  offset=0
  if [ "$size" = 1280x720 ]; then offset=2; fi
  ffmpeg -nostdin -loglevel error -f lavfi -i "testsrc2=size=$size:rate=24:duration=2" \
    -c:v libx264 -preset ultrafast -threads 4 -output_ts_offset "$offset" -f mpegts -
done > "$root/resize.ts"
# Identical legal-range 10-bit grey patches. A mid-grey changes when the
# renderer interprets the same code values as PQ or HLG instead of SDR.
for trc in bt709 smpte2084 arib-std-b67; do
  case "$trc" in
    bt709) transfer=1 ;;
    smpte2084) transfer=16 ;;
    arib-std-b67) transfer=18 ;;
  esac
  ffmpeg -nostdin -loglevel error -f lavfi \
    -i "nullsrc=size=576x96:rate=12:duration=2,format=yuv420p10le,geq=lum='64+floor(X/64)*109':cb=512:cr=512" \
    -c:v libx265 -preset ultrafast -x265-params pools=2:log-level=error:lossless=1 \
    -bsf:v "hevc_metadata=colour_primaries=9:transfer_characteristics=$transfer:matrix_coefficients=9" \
    -color_primaries bt2020 -color_trc "$trc" -colorspace bt2020nc -color_range tv \
    -tag:v hvc1 "$root/ramp-$trc.mp4"
done
