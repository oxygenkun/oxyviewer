#include <CoreFoundation/CoreFoundation.h>
#include <CoreGraphics/CoreGraphics.h>
#include <ImageIO/ImageIO.h>
#include <Accelerate/Accelerate.h>
#include <dispatch/dispatch.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <limits.h>

extern CGImageSourceRef oxy_image_source(const uint8_t *bytes, size_t length,
                                          const uint8_t *extension, size_t extension_len);

int32_t oxy_apple_image_io_can_decode(const uint8_t *bytes, size_t bytes_len) {
  CGImageSourceRef source = oxy_image_source(bytes, bytes_len, NULL, 0);
  if (source == NULL) {
    return 0;
  }
  int32_t result =
      CGImageSourceGetCount(source) > 0 && CGImageSourceGetType(source) != NULL;
  CFRelease(source);
  return result;
}

// ColorSync's HLG/PQ draw is expensive even after ImageIO downsampling.
// Split only the draw. The image is already decoded, the integer crops share
// its storage, and every context writes disjoint rows of the final bitmap.
enum { OXY_HDR_BANDS = 4 };
typedef struct {
  CGImageRef image;
  CGColorSpaceRef space;
  uint8_t *data;
  size_t width, top, rows;
  bool complete[OXY_HDR_BANDS];
} OxyHdrDraw;

static bool oxy_draw_srgb(CGImageRef image, CGColorSpaceRef space,
                          uint8_t *data, size_t width, size_t height) {
  CGContextRef context = CGBitmapContextCreate(
      data, width, height, 8, width * 4, space,
      kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big);
  if (context == NULL) return false;
  CGContextSetBlendMode(context, kCGBlendModeCopy);
  CGContextDrawImage(context, CGRectMake(0, 0, width, height), image);
  CGContextRelease(context);
  return true;
}

// The caller has a leased JPEG with applied orientation and sRGB output.
// Keep the compressed copy and defer the full raster until the size is known.
int32_t oxy_apple_cached_jpeg(const uint8_t *bytes, size_t length,
                              uint32_t width, uint32_t height,
                              const void *context, bool (*cancelled)(const void *),
                              void *output, uint8_t *(*allocate)(void *, size_t)) {
  if (!length || length > LONG_MAX || !width || !height ||
      width > 16384 || height > 16384 ||
      (uint64_t)width * height > 64 * 1024 * 1024) {
    return 1;
  }
  CFDataRef data = CFDataCreate(NULL, bytes, (CFIndex)length);
  if (!data) return 1;
  CGImageSourceRef source = CGImageSourceCreateWithData(data, NULL);
  CFRelease(data);
  if (!source) return 1;
  if (cancelled(context)) {
    CFRelease(source);
    return 7;
  }
  CFStringRef type = CGImageSourceGetType(source);
  CGImageRef image = type && CFEqual(type, CFSTR("public.jpeg"))
      ? CGImageSourceCreateImageAtIndex(source, 0, NULL) : NULL;
  CFRelease(source);
  if (!image) return 1;
  int32_t status = 1;
  if (cancelled(context)) {
    status = 7;
  } else if (CGImageGetWidth(image) == width && CGImageGetHeight(image) == height) {
    CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    if (space) {
      uint8_t *pixels = allocate(output, (size_t)width * height * 4);
      if (cancelled(context)) {
        status = 7;
      } else if (pixels && oxy_draw_srgb(image, space, pixels, width, height)) {
        status = 0;
      }
      CGColorSpaceRelease(space);
    }
  }
  CGImageRelease(image);
  return status;
}

static bool oxy_hdr_draw_rows(OxyHdrDraw *draw, size_t y, size_t rows) {
  CGImageRef crop = CGImageCreateWithImageInRect(
      draw->image, CGRectMake(0, y, draw->width, rows));
  if (crop == NULL) return false;
  bool ok = CGImageGetWidth(crop) == draw->width &&
            CGImageGetHeight(crop) == rows &&
            oxy_draw_srgb(crop, draw->space, draw->data + y * draw->width * 4,
                          draw->width, rows);
  CGImageRelease(crop);
  return ok;
}

static void oxy_hdr_draw_band(void *context, size_t index) {
  OxyHdrDraw *draw = context;
  size_t y = draw->rows * index / OXY_HDR_BANDS;
  size_t rows = draw->rows * (index + 1) / OXY_HDR_BANDS - y;
  draw->complete[index] = oxy_hdr_draw_rows(draw, draw->top + y, rows);
}

// Borrowed on the ImageIO calling thread. Never pass the callback to a band.
typedef struct {
  const void *context;
  bool (*cancelled)(const void *);
  bool stopped;
} OxyHspDraw;

static bool oxy_try_hdr_draw(CGImageRef image, CGColorSpaceRef space,
                             uint8_t *data, size_t width, size_t height,
                             OxyHspDraw *hsp) {
  if (height < OXY_HDR_BANDS ||
      CGImageGetBitsPerPixel(image) != 32 ||
      CGImageGetAlphaInfo(image) != kCGImageAlphaNoneSkipFirst) return false;
  if (__builtin_available(macOS 11.0, *)) {
    CGColorSpaceRef source = CGImageGetColorSpace(image);
    if (!source || !CGColorSpaceUsesITUR_2100TF(source)) return false;
  } else {
    return false;
  }

  // Keep one parallel draw. A HEIF decode reserves the next turn even
  // during an HSP batch. While the other call owns the slot, make progress
  // on the calling thread. A second HEIF keeps its usual serial fallback.
  enum { HEIF = 1, HSP_BATCH = 2, LOCAL_ROWS = 32 };
  static atomic_uint active;
  if (!hsp && (atomic_fetch_or(&active, HEIF) & HEIF)) return false;
  OxyHdrDraw draw = {image, space, data, width, 0, 0, {false}};
  bool ok = true;
  while (ok && draw.top < height) {
    unsigned idle = 0;
    bool parallel = hsp ? atomic_compare_exchange_strong(&active, &idle, HSP_BATCH)
                        : !(atomic_load(&active) & HSP_BATCH);
    size_t limit = parallel ? (hsp ? LOCAL_ROWS * OXY_HDR_BANDS : height)
                            : LOCAL_ROWS;
    draw.rows = height - draw.top;
    if (draw.rows > limit) draw.rows = limit;
    if (parallel && draw.rows >= OXY_HDR_BANDS) {
      dispatch_apply_f(OXY_HDR_BANDS, DISPATCH_APPLY_AUTO, &draw, oxy_hdr_draw_band);
      for (size_t i = 0; i < OXY_HDR_BANDS; ++i) ok &= draw.complete[i];
    } else {
      ok = oxy_hdr_draw_rows(&draw, draw.top, draw.rows);
    }
    if (hsp && parallel) atomic_fetch_and(&active, ~HSP_BATCH);
    if (hsp && hsp->cancelled(hsp->context)) {
      hsp->stopped = true;
      return false;
    }
    draw.top += draw.rows;
  }
  if (!hsp) atomic_fetch_and(&active, ~HEIF);
  return ok;
}

int32_t oxy_apple_image_io_decode_rgba8(const uint8_t *bytes, size_t bytes_len,
                                        const uint8_t *extension, size_t extension_len,
                                        uint32_t max_size, bool embedded_only,
                                        uint32_t hdr_min_pixels,
                                        const void *context, bool (*cancelled)(const void *),
                                        void *output,
                                        uint8_t *(*allocate)(void *, size_t),
                                        uint32_t *width,
                                        uint32_t *height) {
  CGImageSourceRef source = oxy_image_source(bytes, bytes_len, extension, extension_len);
  if (source == NULL) {
    return 1;
  }
  // Poll and allocate only on the caller's thread.
  if (cancelled(context)) {
    CFRelease(source);
    return 7;
  }

  CFNumberRef size = CFNumberCreate(kCFAllocatorDefault, kCFNumberSInt32Type,
                                    &max_size);
  const void *keys[] = {
      kCGImageSourceCreateThumbnailFromImageAlways,
      kCGImageSourceCreateThumbnailWithTransform,
      kCGImageSourceThumbnailMaxPixelSize,
      kCGImageSourceShouldCacheImmediately,
  };
  // With both creation flags off ImageIO may only return an existing thumbnail.
  const void *values[] = {embedded_only ? kCFBooleanFalse : kCFBooleanTrue,
                          kCFBooleanTrue, size, kCFBooleanTrue};
  CFDictionaryRef options = CFDictionaryCreate(
      kCFAllocatorDefault, keys, values, 4, &kCFTypeDictionaryKeyCallBacks,
      &kCFTypeDictionaryValueCallBacks);
  CGImageRef image = CGImageSourceCreateThumbnailAtIndex(source, 0, options);
  CFStringRef type = CGImageSourceGetType(source);
  bool hdr_candidate = hdr_min_pixels && type && CFEqual(type, CFSTR("public.heic"));
  CFRelease(options);
  CFRelease(size);
  CFRelease(source);
  if (image == NULL) {
    return 2;
  }
  // ColorSync can take longer than the HEVC decode. A superseded Full
  // should release the image before allocating or drawing its RGBA raster.
  if (cancelled(context)) {
    CGImageRelease(image);
    return 7;
  }

  size_t image_width = CGImageGetWidth(image);
  size_t image_height = CGImageGetHeight(image);
  if (!image_width || !image_height ||
      (embedded_only && (image_width > max_size || image_height > max_size)) ||
      image_width > UINT32_MAX || image_height > UINT32_MAX ||
      image_width > SIZE_MAX / 4 ||
      image_height > SIZE_MAX / (image_width * 4)) {
    CGImageRelease(image);
    return 3;
  }
  size_t row_bytes = image_width * 4;
  size_t length = row_bytes * image_height;
  // Rust owns the zeroed raster on all paths, including a failed draw.
  // All bands must finish using it before this call returns.
  uint8_t *data = allocate(output, length);
  if (data == NULL) {
    CGImageRelease(image);
    return 4;
  }

  CGColorSpaceRef color_space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
  // A failed band setup falls back to overwriting the entire destination.
  bool drawn = (hdr_candidate && image_width * image_height >= hdr_min_pixels && oxy_try_hdr_draw(
      image, color_space, data, image_width, image_height, NULL)) ||
      oxy_draw_srgb(image, color_space, data, image_width, image_height);
  CGColorSpaceRelease(color_space);
  if (!drawn) {
    CGImageRelease(image);
    return 5;
  }

  CGImageAlphaInfo alpha_info = CGImageGetAlphaInfo(image);
  CGImageRelease(image);
  if (alpha_info != kCGImageAlphaNone &&
      alpha_info != kCGImageAlphaNoneSkipFirst &&
      alpha_info != kCGImageAlphaNoneSkipLast) {
    // Core Graphics draws premultiplied RGBA; image::Rgba and PNG require
    // straight alpha. Convert in place without allocating another image.
    vImage_Buffer buffer = {
        .data = data,
        .height = image_height,
        .width = image_width,
        .rowBytes = row_bytes,
    };
    if (vImageUnpremultiplyData_RGBA8888(&buffer, &buffer, kvImageNoFlags) !=
        kvImageNoError) {
      return 6;
    }
  }
  *width = (uint32_t)image_width;
  *height = (uint32_t)image_height;
  return 0;
}

static void oxy_release_srgb(void *info, const void *data, size_t size) {
  free((void *)data);
}

// Give the encoder the final bitmap. Taking a snapshot of a context whose
// mutable data was exposed to the bands can copy the entire raster.
static CGImageRef oxy_hsp_in_srgb(CGImageRef image, CGColorSpaceRef space,
                                  CGBitmapInfo info, size_t width, size_t height,
                                  OxyHspDraw *hsp) {
  size_t length = width * height * 4;
  uint8_t *data = calloc(length, 1);
  if (!data) return NULL;
  if (!oxy_try_hdr_draw(image, space, data, width, height, hsp)) {
    free(data);
    return NULL;
  }
  CGDataProviderRef provider = CGDataProviderCreateWithData(
      NULL, data, length, oxy_release_srgb);
  if (!provider) {
    free(data);
    return NULL;
  }
  CGImageRef result = CGImageCreate(width, height, 8, 32, width * 4, space,
      info, provider, NULL, false, kCGRenderingIntentDefault);
  CGDataProviderRelease(provider);
  return result;
}

static CGImageRef oxy_image_in_srgb(CGImageRef image, OxyHspDraw *hsp) {
  size_t width = CGImageGetWidth(image);
  size_t height = CGImageGetHeight(image);
  if (width == 0 || height == 0 || width > SIZE_MAX / 4 ||
      height > SIZE_MAX / (width * 4)) {
    return NULL;
  }
  CGColorSpaceRef color_space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
  if (!color_space) return NULL;
  CGBitmapInfo bitmap_info =
      kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big;
  if (hsp) {
    CGImageRef result = oxy_hsp_in_srgb(image, color_space, bitmap_info, width, height, hsp);
    if (result || hsp->stopped) {
      CGColorSpaceRelease(color_space);
      return result;
    }
  }
  CGContextRef context = CGBitmapContextCreate(
      NULL, width, height, 8, width * 4, color_space, bitmap_info);
  CGColorSpaceRelease(color_space);
  if (context == NULL) {
    return NULL;
  }
  CGContextDrawImage(context, CGRectMake(0, 0, width, height), image);
  CGImageRef converted = CGBitmapContextCreateImage(context);
  CGContextRelease(context);
  return converted;
}

int32_t oxy_apple_image_io_render_jpeg(
    const uint8_t *source_bytes, size_t source_bytes_len,
    const uint8_t *extension, size_t extension_len,
    const uint8_t *destination_path, size_t destination_path_len,
    uint32_t max_size, uint8_t quality,
    const void *context, bool (*hsp_cancelled)(const void *)) {
  CGImageSourceRef source = oxy_image_source(source_bytes, source_bytes_len, extension, extension_len);
  if (source == NULL || CGImageSourceGetCount(source) == 0) {
    if (source != NULL) {
      CFRelease(source);
    }
    return 1;
  }

  if (max_size == 0) {
    CFDictionaryRef properties =
        CGImageSourceCopyPropertiesAtIndex(source, 0, NULL);
    if (properties != NULL) {
      CFNumberRef width = CFDictionaryGetValue(properties,
                                               kCGImagePropertyPixelWidth);
      CFNumberRef height = CFDictionaryGetValue(properties,
                                                kCGImagePropertyPixelHeight);
      int64_t width_value = 0;
      int64_t height_value = 0;
      if (width != NULL) {
        CFNumberGetValue(width, kCFNumberSInt64Type, &width_value);
      }
      if (height != NULL) {
        CFNumberGetValue(height, kCFNumberSInt64Type, &height_value);
      }
      int64_t longest = width_value > height_value ? width_value : height_value;
      if (longest > 0 && longest <= UINT32_MAX) {
        max_size = (uint32_t)longest;
      }
      CFRelease(properties);
    }
  }
  if (max_size == 0) {
    CFRelease(source);
    return 2;
  }

  CFNumberRef size = CFNumberCreate(kCFAllocatorDefault, kCFNumberSInt32Type,
                                    &max_size);
  const void *keys[] = {
      kCGImageSourceCreateThumbnailFromImageAlways,
      kCGImageSourceCreateThumbnailWithTransform,
      kCGImageSourceThumbnailMaxPixelSize,
      kCGImageSourceShouldCacheImmediately,
  };
  const void *values[] = {kCFBooleanTrue, kCFBooleanTrue, size, kCFBooleanTrue};
  CFDictionaryRef decode_options = CFDictionaryCreate(
      kCFAllocatorDefault, keys, values, 4, &kCFTypeDictionaryKeyCallBacks,
      &kCFTypeDictionaryValueCallBacks);
  CGImageRef image =
      CGImageSourceCreateThumbnailAtIndex(source, 0, decode_options);
  CFRelease(decode_options);
  CFRelease(size);
  CFRelease(source);
  if (image == NULL) {
    return 3;
  }
  if (hsp_cancelled && hsp_cancelled(context)) {
    CGImageRelease(image);
    return 8;
  }
  OxyHspDraw hsp = {context, hsp_cancelled, false};
  CGImageRef srgb_image = oxy_image_in_srgb(image, hsp_cancelled ? &hsp : NULL);
  CGImageRelease(image);
  if (hsp.stopped || (hsp_cancelled && hsp_cancelled(context))) {
    if (srgb_image) CGImageRelease(srgb_image);
    return 8;
  }
  if (srgb_image == NULL) {
    return 4;
  }

  CFURLRef destination_url = CFURLCreateFromFileSystemRepresentation(
      kCFAllocatorDefault, destination_path, destination_path_len, false);
  if (destination_url == NULL) {
    CGImageRelease(srgb_image);
    return 5;
  }
  CGImageDestinationRef destination = CGImageDestinationCreateWithURL(
      destination_url, CFSTR("public.jpeg"), 1, NULL);
  CFRelease(destination_url);
  if (destination == NULL) {
    CGImageRelease(srgb_image);
    return 6;
  }
  float quality_value = (float)quality / 100.0f;
  CFNumberRef quality_number = CFNumberCreate(
      kCFAllocatorDefault, kCFNumberFloatType, &quality_value);
  const void *output_keys[] = {kCGImageDestinationLossyCompressionQuality};
  const void *output_values[] = {quality_number};
  CFDictionaryRef output_options = CFDictionaryCreate(
      kCFAllocatorDefault, output_keys, output_values, 1,
      &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
  CGImageDestinationAddImage(destination, srgb_image, output_options);
  bool finalized = CGImageDestinationFinalize(destination);
  CFRelease(output_options);
  CFRelease(quality_number);
  CFRelease(destination);
  CGImageRelease(srgb_image);
  return finalized ? 0 : 7;
}

int32_t oxy_apple_image_io_write_jpeg(const uint8_t *path, size_t path_len,
                                      const uint8_t *pixels, size_t pixels_len,
                                      uint32_t width, uint32_t height,
                                      uint8_t quality) {
  if (width == 0 || height == 0 || width > SIZE_MAX / 4 ||
      height > SIZE_MAX / ((size_t)width * 4) ||
      pixels_len != (size_t)width * (size_t)height * 4) {
    return 1;
  }

  CFURLRef url = CFURLCreateFromFileSystemRepresentation(
      kCFAllocatorDefault, path, path_len, false);
  if (url == NULL) {
    return 2;
  }
  CGImageDestinationRef destination =
      CGImageDestinationCreateWithURL(url, CFSTR("public.jpeg"), 1, NULL);
  CFRelease(url);
  if (destination == NULL) {
    return 3;
  }

  CGDataProviderRef provider =
      CGDataProviderCreateWithData(NULL, pixels, pixels_len, NULL);
  CGColorSpaceRef color_space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
  CGBitmapInfo bitmap_info =
      kCGImageAlphaLast | kCGBitmapByteOrder32Big;
  CGImageRef image = CGImageCreate(
      width, height, 8, 32, (size_t)width * 4, color_space, bitmap_info,
      provider, NULL, false, kCGRenderingIntentDefault);
  CGColorSpaceRelease(color_space);
  CGDataProviderRelease(provider);
  if (image == NULL) {
    CFRelease(destination);
    return 4;
  }

  float quality_value = (float)quality / 100.0f;
  CFNumberRef quality_number = CFNumberCreate(
      kCFAllocatorDefault, kCFNumberFloatType, &quality_value);
  const void *keys[] = {kCGImageDestinationLossyCompressionQuality};
  const void *values[] = {quality_number};
  CFDictionaryRef properties = CFDictionaryCreate(
      kCFAllocatorDefault, keys, values, 1, &kCFTypeDictionaryKeyCallBacks,
      &kCFTypeDictionaryValueCallBacks);
  CGImageDestinationAddImage(destination, image, properties);
  bool finalized = CGImageDestinationFinalize(destination);
  CFRelease(properties);
  CFRelease(quality_number);
  CGImageRelease(image);
  CFRelease(destination);
  return finalized ? 0 : 5;
}

int32_t oxy_apple_image_io_sharpen_rgba8(uint8_t *pixels, size_t pixels_len,
                                         uint32_t width, uint32_t height) {
  if (pixels == NULL || width == 0 || height == 0 || width > SIZE_MAX / 4 ||
      height > SIZE_MAX / ((size_t)width * 4) ||
      pixels_len != (size_t)width * (size_t)height * 4) {
    return 1;
  }

  uint8_t *output = malloc(pixels_len);
  if (output == NULL) {
    return 2;
  }
  vImage_Buffer source = {
      .data = pixels,
      .height = height,
      .width = width,
      .rowBytes = (size_t)width * 4,
  };
  vImage_Buffer destination = {
      .data = output,
      .height = height,
      .width = width,
      .rowBytes = (size_t)width * 4,
  };
  // output = source + 0.2 * (4 * source - left - right - up - down)
  const int16_t kernel[9] = {0, -1, 0, -1, 9, -1, 0, -1, 0};
  vImage_Error error = vImageConvolve_ARGB8888(
      &source, &destination, NULL, 0, 0, kernel, 3, 3, 5, NULL,
      kvImageEdgeExtend);
  if (error == kvImageNoError) {
    memcpy(pixels, output, pixels_len);
  }
  free(output);
  return error == kvImageNoError ? 0 : 3;
}
