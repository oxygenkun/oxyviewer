#include <metal_stdlib>
using namespace metal;

// Match heif_service::crop_rgba_rect, including truncation toward zero.
inline int luma(uchar4 p) {
    return (2 * int(p.r) + 5 * int(p.g) + int(p.b)) / 8;
}

kernel void sharpen(device const uchar4 *src [[buffer(0)]],
                    device uchar4 *dst [[buffer(1)]],
                    constant uint2 &size [[buffer(2)]],
                    uint2 xy [[thread_position_in_grid]]) {
    if (any(xy >= size)) return;
    uint i = xy.y * size.x + xy.x;
    uchar4 p = src[i];
    int laplace = 4 * luma(p)
        - luma(src[xy.x == 0 ? i : i - 1])
        - luma(src[xy.x + 1 == size.x ? i : i + 1])
        - luma(src[xy.y == 0 ? i : i - size.x])
        - luma(src[xy.y + 1 == size.y ? i : i + size.x]);
    dst[i] = uchar4(uchar3(clamp(int3(p.rgb) + laplace / 5, 0, 255)), p.a);
}
