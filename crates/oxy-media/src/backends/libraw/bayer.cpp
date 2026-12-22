// Full four-channel Bayer development. Keep LibRaw's linear interpolation,
// borders and color pipeline. For a repeating 2x2 array of four distinct
// channels, the VNG gradient stencil reduces to four axes and four diagonals.
// Other layouts use the pinned library's normal dispatch.
#include <algorithm>
#include <cstdlib>
#include <cstring>
#include <memory>
#include <thread>
#include "libraw/libraw.h"

namespace {
using Pixel = ushort[4];

// Each difference compares measured samples of the same color. The two
// green sites remain distinct until LibRaw mixes them after interpolation.
inline int axis(const Pixel *p, int a, int b, int c, int x, int y, int d) {
  return 2 * (std::abs(p[2*a][c] - p[0][c]) + std::abs(p[a][x] - p[-a][x]))
       + std::abs(p[2*a+b][y] - p[b][y]) + std::abs(p[2*a-b][y] - p[-b][y])
       + std::abs(p[a+b][d] - p[b-a][d]) + std::abs(p[a-b][d] - p[-a-b][d]);
}

inline int diagonal(const Pixel *p, int a, int b, int c, int x, int y, int d) {
  return 2 * (std::abs(p[2*a+2*b][c] - p[0][c])
            + std::abs(p[a+2*b][x] - p[-a][x])
            + std::abs(p[2*a+b][y] - p[-b][y])
            + std::abs(p[a+b][d] - p[-a-b][d]));
}

struct Mosaic {
  int channel[4];

  void refine(const Pixel *p, Pixel &out, int w, int phase) const {
    const int c = channel[phase], x = channel[phase ^ 1];
    const int y = channel[phase ^ 2], d = channel[phase ^ 3];
    const int offsets[] = {-1, 1, -w, w, -w-1, -w+1, w-1, w+1};
    const int g[] = {
      axis(p, -1, w, c, x, y, d), axis(p, 1, w, c, x, y, d),
      axis(p, -w, 1, c, y, x, d), axis(p, w, 1, c, y, x, d),
      diagonal(p, -1, -w, c, x, y, d), diagonal(p, 1, -w, c, x, y, d),
      diagonal(p, -1, w, c, x, y, d), diagonal(p, 1, w, c, x, y, d)
    };
    const auto bounds = std::minmax_element(g, g + 8);
    if (*bounds.second == 0) {
      std::memcpy(out, *p, sizeof(Pixel));
      return;
    }
    const int threshold = *bounds.first + (*bounds.second >> 1);
    int sum[4] = {}, count = 0;
    for (int i = 0; i < 8; ++i) {
      if (g[i] > threshold) continue;
      const int step = offsets[i];
      sum[c] += (p[0][c] + p[2*step][c]) >> 1;
      sum[x] += p[step][x];
      sum[y] += p[step][y];
      sum[d] += p[step][d];
      ++count;
    }
    for (int k = 0; k < 4; ++k) {
      const int value = p[0][c] + (sum[k] - sum[c]) / count;
      out[k] = static_cast<ushort>(std::min(65535, std::max(0, value)));
    }
  }
};

class BayerProcessor final : public LibRaw {
  Mosaic mosaic{};
  static BayerProcessor &processor(void *context) {
    return *static_cast<BayerProcessor *>(static_cast<LibRaw *>(context));
  }

  bool supported() {
    const auto &id = imgdata.idata;
    const auto &params = imgdata.params;
    if (id.filters <= 1000 || id.colors != 4 || !params.four_color_rgb ||
        params.half_size || params.user_qual != 3 ||
        libraw_internal_data.internal_output_params.fuji_width ||
        imgdata.sizes.width < 8 || imgdata.sizes.height < 8)
      return false;
    unsigned seen = 0;
    for (int i = 0; i < 4; ++i) {
      mosaic.channel[i] = FC(i / 2, i % 2);
      seen |= 1u << mosaic.channel[i];
    }
    if (seen != 15) return false;
    for (int r = 2; r < 8; ++r)
      for (int x = 0; x < 2; ++x)
        if (FC(r, x) != mosaic.channel[(r % 2) * 2 + x]) return false;
    return true;
  }

  void interpolate() {
    const int w = imgdata.sizes.width, h = imgdata.sizes.height;
    // Work from a snapshot with a two-row halo. Keep scratch bounded even
    // for panoramic inputs. Only the calling thread invokes progress hooks.
    const size_t stride = sizeof(Pixel) * w;
    const int rows = std::min(256, int((16u << 20) / stride) - 4);
    std::unique_ptr<Pixel[]> input(new (std::nothrow) Pixel[(rows+4)*w]);
    if (!input) {
      vng_interpolate();
      return;
    }
    lin_interpolate();
    Pixel *image = imgdata.image;
    std::memcpy(input.get(), image, 2 * stride);
    const unsigned workers = std::min(4u, std::max(1u, std::thread::hardware_concurrency() / 2));
    for (int top = 2; top < h-2; top += rows) {
      if (callbacks.progress_cb && callbacks.progress_cb(callbacks.progresscb_data,
          LIBRAW_PROGRESS_INTERPOLATE, top-2, h-4))
        throw LIBRAW_EXCEPTION_CANCELLED_BY_CALLBACK;
      const int n = std::min(rows, h-2-top);
      std::memcpy(input.get() + 2*w, image + size_t(top)*w, (n+2)*stride);
      auto run = [&](int first, int end) {
        for (int i = first; i < end; ++i) {
          const auto *src = input.get() + (i+2)*w;
          auto *dst = image + size_t(top+i)*w;
          for (int col = 2; col < w-2; ++col)
            mosaic.refine(src+col, dst[col], w, ((top+i)&1)*2 + (col&1));
        }
      };
      std::thread tasks[3];
      const int count = n < 32 ? 1 : int(workers);
      int started = 0;
      try {
        for (; started < count-1; ++started)
          tasks[started] = std::thread(run, n*started/count, n*(started+1)/count);
      } catch (...) {
        // The caller handles any remaining rows when a helper cannot start.
      }
      run(n*started/count, n);
      for (int i = 0; i < started; ++i) tasks[i].join();
      if (n == rows)
        std::memcpy(input.get(), input.get() + n*w, 2*stride);
    }
  }

public:
  explicit BayerProcessor(unsigned flags) : LibRaw(flags) {
    callbacks.pre_interpolate_cb = [](void *ctx) {
      auto &raw = processor(ctx);
      raw.callbacks.interpolate_bayer_cb = nullptr;
      if (raw.supported()) {
        raw.callbacks.interpolate_bayer_cb = [](void *p) { processor(p).interpolate(); };
      }
    };
  }

  // Test the real callbacks against LibRaw on identical synthetic samples.
  // The caller owns the pixels, so detach them before LibRaw's destructor.
  int check(Pixel *pixels, ushort width, ushort height, unsigned filters, bool reference) {
    imgdata.idata.filters = filters;
    imgdata.idata.colors = 4;
    imgdata.params.four_color_rgb = 1;
    imgdata.params.user_qual = 3;
    imgdata.sizes.width = width;
    imgdata.sizes.height = height;
    imgdata.image = pixels;
    int result = 0;
    try {
      if (reference) {
        vng_interpolate();
        result = 1;
      } else {
        callbacks.pre_interpolate_cb(static_cast<LibRaw *>(this));
        if (callbacks.interpolate_bayer_cb) {
          callbacks.interpolate_bayer_cb(static_cast<LibRaw *>(this));
          result = 1;
        }
      }
    } catch (...) {
      result = -1;
    }
    imgdata.image = nullptr;
    return result;
  }
};
} // namespace

// libraw_close deletes through the virtual LibRaw destructor.
extern "C" libraw_data_t *oxy_libraw_init_full(unsigned flags) {
  try {
    return &(new BayerProcessor(flags))->imgdata;
  } catch (...) {
    return nullptr;
  }
}

extern "C" int oxy_libraw_check_vng(Pixel *pixels, ushort width, ushort height,
                                    unsigned filters, int reference) {
  try {
    BayerProcessor processor(0);
    return processor.check(pixels, width, height, filters, reference != 0);
  } catch (...) {
    return -1;
  }
}
