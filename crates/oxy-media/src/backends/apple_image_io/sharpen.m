#import <Foundation/Foundation.h>
#import <Metal/Metal.h>

// Synchronous on a media worker. Never retain Rust storage or overwrite the
// original until the entire command has completed successfully.
bool oxy_heif_metal_sharpen(uint8_t *pixels, size_t length, uint32_t width,
                            uint32_t height, const char *source) {
  uint64_t count = (uint64_t)width * height;
  if (!count || count > 64 * 1024 * 1024 || length != count * 4) return false;
  @autoreleasepool {
    static dispatch_once_t once;
    static id<MTLCommandQueue> queue;
    static id<MTLComputePipelineState> pipeline;
    dispatch_once(&once, ^{
      id<MTLDevice> device = MTLCreateSystemDefaultDevice();
      id<MTLLibrary> library =
          [device newLibraryWithSource:[NSString stringWithUTF8String:source]
                               options:nil error:nil];
      id<MTLFunction> kernel = [library newFunctionWithName:@"sharpen"];
      if (kernel) {
        pipeline = [device newComputePipelineStateWithFunction:kernel error:nil];
        queue = [device newCommandQueue];
      }
    });
    if (!pipeline || !queue || length > queue.device.maxBufferLength) return false;
    id<MTLBuffer> rgba = [queue.device newBufferWithBytes:pixels
        length:length options:MTLResourceStorageModeShared];
    if (!rgba) return false;
    id<MTLBuffer> luma = [queue.device newBufferWithLength:(NSUInteger)count
        options:MTLResourceStorageModeShared];
    if (!luma) return false;
    id<MTLCommandBuffer> command = [queue commandBuffer];
    // Separate encoders with tracked buffers order all luma writes before
    // the second pass reads neighbors across threadgroup boundaries.
    for (uint32_t pass = 0; pass < 2; ++pass) {
      id<MTLComputeCommandEncoder> encoder = [command computeCommandEncoder];
      if (!encoder) return false;
      uint32_t params[] = {width, height, pass, 0};
      [encoder setComputePipelineState:pipeline];
      [encoder setBuffer:rgba offset:0 atIndex:0];
      [encoder setBuffer:luma offset:0 atIndex:1];
      [encoder setBytes:params length:sizeof(params) atIndex:2];
      [encoder dispatchThreadgroups:MTLSizeMake((width + 15)/16, (height + 15)/16, 1)
               threadsPerThreadgroup:MTLSizeMake(16, 16, 1)];
      [encoder endEncoding];
    }
    [command commit];
    [command waitUntilCompleted];
    if (command.status != MTLCommandBufferStatusCompleted) return false;
    memcpy(pixels, rgba.contents, length);
    return true;
  }
}
