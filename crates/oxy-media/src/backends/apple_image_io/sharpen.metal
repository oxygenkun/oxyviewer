#include <metal_stdlib>
using namespace metal;

// Match heif_service::crop_rgba_rect, including truncation toward zero.
inline int luma(uchar4 p) {
    return (2 * int(p.r) + 5 * int(p.g) + int(p.b)) / 8;
}

kernel void sharpen(device uchar4 *rgba [[buffer(0)]],
                    device uchar *levels [[buffer(1)]],
                    constant uint4 &params [[buffer(2)]],
                    uint2 xy [[thread_position_in_grid]]) {
    uint2 size = params.xy;
    if (any(xy >= size)) return;
    uint i = xy.y * size.x + xy.x;
    uchar4 p = rgba[i];
    if (params.z == 0) {
        // The integer weights total eight, so luma is exactly 0...255.
        levels[i] = uchar(luma(p));
        return;
    }
    // Only this thread ever reads or updates rgba[i] during this pass.
    int laplace = 4 * int(levels[i])
        - int(levels[xy.x == 0 ? i : i - 1])
        - int(levels[xy.x + 1 == size.x ? i : i + 1])
        - int(levels[xy.y == 0 ? i : i - size.x])
        - int(levels[xy.y + 1 == size.y ? i : i + size.x]);
    rgba[i] = uchar4(uchar3(clamp(int3(p.rgb) + laplace / 5, 0, 255)), p.a);
}
