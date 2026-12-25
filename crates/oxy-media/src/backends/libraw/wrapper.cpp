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

// Match formats::raw::preview::Thumbnail. Keep LibRaw indices intact.
struct OxyThumbnail {
  unsigned width, height;
  bool jpeg, jpeg_xl;
};

extern "C" unsigned oxy_libraw_thumbnails(const libraw_data_t *raw,
                                          OxyThumbnail *out, unsigned capacity,
                                          unsigned *sigma_width, unsigned *sigma_height) {
  if (raw->idata.dng_version && raw->idata.maker_index == LIBRAW_CAMERAMAKER_Sigma) {
    const auto &crop = raw->sizes.raw_inset_crops[0];
    *sigma_width = crop.cwidth;
    *sigma_height = crop.cheight;
  }
  const int count = raw->thumbs_list.thumbcount;
  if (count <= 0 || count > LIBRAW_THUMBNAIL_MAXCOUNT ||
      static_cast<unsigned>(count) > capacity)
    return 0;
  for (int i = 0; i < count; ++i) {
    const auto &t = raw->thumbs_list.thumblist[i];
    out[i] = {t.twidth, t.theight, t.tformat == LIBRAW_INTERNAL_THUMBNAIL_JPEG,
              t.tformat == LIBRAW_INTERNAL_THUMBNAIL_JPEGXL};
  }
  return count;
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
