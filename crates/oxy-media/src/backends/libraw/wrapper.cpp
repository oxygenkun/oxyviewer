#include "libraw/libraw.h"

// LibRaw resolves DCF R03 in ExifColorSpace and Canon's camera setting in
// common.ColorSpace. Missing declarations cannot establish Adobe RGB alone.
extern "C" bool oxy_libraw_embedded_adobe_rgb(const libraw_data_t *raw, bool sony) {
  if (raw->idata.dng_version ||
      raw->idata.maker_index != (sony ? LIBRAW_CAMERAMAKER_Sony : LIBRAW_CAMERAMAKER_Canon))
    return false;

  const int exif = raw->color.ExifColorSpace;
  const int camera = raw->makernotes.common.ColorSpace;
  auto unspecified = [](int space) {
    return space == LIBRAW_COLORSPACE_NotFound ||
           space == LIBRAW_COLORSPACE_Unknown ||
           space == LIBRAW_COLORSPACE_Uncalibrated;
  };
  if (exif == LIBRAW_COLORSPACE_AdobeRGB)
    return camera == LIBRAW_COLORSPACE_AdobeRGB || unspecified(camera);
  return camera == LIBRAW_COLORSPACE_AdobeRGB && unspecified(exif);
}

// Panasonic's newer JpgFromRaw2 (IFD0 0x0127) is not enumerated by LibRaw.
// Register only a range obtained from that tagged directory, never a scan hit.
extern "C" void oxy_libraw_add_jpeg(libraw_data_t *raw,
                                   unsigned long long offset, unsigned length,
                                   unsigned width, unsigned height) {
  if (!length || !width || !height || width > 65535 || height > 65535 ||
      raw->thumbs_list.thumbcount >= LIBRAW_THUMBNAIL_MAXCOUNT) return;
  for (int i = 0; i < raw->thumbs_list.thumbcount; ++i)
    if (static_cast<unsigned long long>(raw->thumbs_list.thumblist[i].toffset) == offset)
      return;
  auto &thumbnail = raw->thumbs_list.thumblist[raw->thumbs_list.thumbcount++];
  thumbnail = {};
  thumbnail.tformat = LIBRAW_INTERNAL_THUMBNAIL_JPEG;
  thumbnail.toffset = static_cast<INT64>(offset);
  thumbnail.tlength = length;
  thumbnail.twidth = static_cast<ushort>(width);
  thumbnail.theight = static_cast<ushort>(height);
  thumbnail.tflip = 0xffff;
  thumbnail.tmisc = (3 << 5) | 8;
}

// Read only unresolved JPEG ranges. The Rust caller validates the file bounds
// and probes SOF without decoding pixels or scanning the RAW payload.
extern "C" int oxy_libraw_unknown_jpeg(libraw_data_t *raw, unsigned index,
                                       unsigned long long *offset, unsigned *length) {
  if (index >= static_cast<unsigned>(raw->thumbs_list.thumbcount)) return -1;
  const auto &thumbnail = raw->thumbs_list.thumblist[index];
  if (thumbnail.tformat != LIBRAW_INTERNAL_THUMBNAIL_JPEG ||
      (thumbnail.twidth && thumbnail.theight) || thumbnail.toffset < 0)
    return 0;
  *offset = static_cast<unsigned long long>(thumbnail.toffset);
  *length = thumbnail.tlength;
  return 1;
}

extern "C" void oxy_libraw_resolve_jpeg(libraw_data_t *raw, unsigned index,
                                       unsigned width, unsigned height) {
  if (index >= static_cast<unsigned>(raw->thumbs_list.thumbcount) ||
      width > 65535 || height > 65535 || !width || !height) return;
  auto &thumbnail = raw->thumbs_list.thumblist[index];
  if (thumbnail.tformat == LIBRAW_INTERNAL_THUMBNAIL_JPEG &&
      (!thumbnail.twidth || !thumbnail.theight)) {
    thumbnail.twidth = static_cast<ushort>(width);
    thumbnail.theight = static_cast<ushort>(height);
  }
}

// The Sigma fp/fp L 640x480 DNG preview has black bars above and below
// the 3:2 frame. Prefer the camera JPEG matching the active crop instead of
// guessing the padding or stretching the small image. LibRaw rounds odd
// DNG top offsets to the next Bayer row, reducing the height by one.
static int prefer_unpadded_dng(const libraw_data_t *raw, int selected) {
  if (selected < 0 || !raw->idata.dng_version ||
      raw->idata.maker_index != LIBRAW_CAMERAMAKER_Sigma)
    return selected;
  const auto &preview = raw->thumbs_list.thumblist[selected];
  const auto &crop = raw->sizes.raw_inset_crops[0];
  if (preview.tformat != LIBRAW_INTERNAL_THUMBNAIL_JPEG ||
      preview.twidth != 640 || preview.theight != 480 ||
      crop.cwidth <= preview.twidth || crop.cheight <= preview.theight ||
      crop.cwidth * 100 < crop.cheight * 149 ||
      crop.cwidth * 100 > crop.cheight * 151)
    return selected;
  for (int i = 0; i < raw->thumbs_list.thumbcount; ++i) {
    const auto &candidate = raw->thumbs_list.thumblist[i];
    if (candidate.tformat == LIBRAW_INTERNAL_THUMBNAIL_JPEG &&
        candidate.twidth == crop.cwidth &&
        (candidate.theight == crop.cheight || candidate.theight == crop.cheight + 1))
      return i;
  }
  return selected;
}

extern "C" int oxy_libraw_unpack_sized_thumb(libraw_data_t *raw,
                                              unsigned target_size,
                                              bool jpeg_only) {
  // Prefer the cheapest preview that does not need upscaling.
  int selected = -1;
  unsigned long long selected_size = 0;
  bool selected_is_large_enough = false;

  for (int index = 0; index < raw->thumbs_list.thumbcount; ++index) {
    const libraw_thumbnail_item_t &thumbnail =
        raw->thumbs_list.thumblist[index];
    // JPEG-only requests want the largest camera rendering. A tiny EXIF
    // thumbnail must not displace a usable bitmap at the requested size.
    if (jpeg_only) {
      if (thumbnail.tformat == LIBRAW_INTERNAL_THUMBNAIL_JPEG &&
          (thumbnail.twidth >= target_size || thumbnail.theight >= target_size) &&
          (selected < 0 ||
           static_cast<unsigned long long>(thumbnail.twidth) * thumbnail.theight >
               selected_size)) {
        selected = index;
        selected_size = static_cast<unsigned long long>(thumbnail.twidth) * thumbnail.theight;
      }
      continue;
    }
    if (thumbnail.tformat == LIBRAW_INTERNAL_THUMBNAIL_JPEGXL) {
      continue;
    }

    const unsigned size =
        thumbnail.twidth > thumbnail.theight ? thumbnail.twidth
                                             : thumbnail.theight;
    if (size == 0) {
      continue;
    }

    const bool is_large_enough = size >= target_size;
    if (selected < 0 ||
        (is_large_enough && !selected_is_large_enough) ||
        (is_large_enough == selected_is_large_enough &&
         ((is_large_enough && size < selected_size) ||
          (!is_large_enough && size > selected_size)))) {
      selected = index;
      selected_size = size;
      selected_is_large_enough = is_large_enough;
    }
  }

  if (jpeg_only && selected < 0) {
    return LIBRAW_NO_THUMBNAIL;
  }
  if (!jpeg_only) selected = prefer_unpadded_dng(raw, selected);
  return selected >= 0 ? libraw_unpack_thumb_ex(raw, selected)
                       : libraw_unpack_thumb(raw);
}

static void configure_development(libraw_data_t *raw, bool half_size) {
  raw->params.half_size = half_size;
  raw->params.use_camera_wb = 1;
  raw->params.use_camera_matrix = 3;
  // output_color selects the sRGB primaries. LibRaw's independent transfer
  // curve defaults to BT.709, so set both sRGB parameters before development.
  raw->params.output_color = 1;
  raw->params.gamm[0] = 1.0 / 2.4;
  raw->params.gamm[1] = 12.92;
  raw->params.output_bps = 8;
}

extern "C" void oxy_libraw_configure_preview(libraw_data_t *raw) {
  configure_development(raw, true);
}

extern "C" void oxy_libraw_configure_full(libraw_data_t *raw) {
  configure_development(raw, false);
  raw->params.four_color_rgb = 1;
  raw->params.user_qual = 3;
  raw->params.fbdd_noiserd = 0;
}

// Allow the Rust regression test to inspect the configured processor without
// duplicating LibRaw's private struct layout at the language boundary.
extern "C" bool oxy_libraw_check_development(const libraw_data_t *raw, bool full,
                                              double power, double slope) {
  const auto &p = raw->params;
  return p.half_size == !full && p.output_color == 1 && p.output_bps == 8 &&
         p.gamm[0] == power && p.gamm[1] == slope &&
         p.use_camera_wb == 1 && p.use_camera_matrix == 3 &&
         p.no_auto_bright == 0 && p.bright == 1;
}
