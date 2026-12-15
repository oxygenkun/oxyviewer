#import <Foundation/Foundation.h>
#import <Metal/Metal.h>

// Synchronous on a media worker. Never retain Rust storage or overwrite the
// original until the entire command has completed successfully.
bool oxy_heif_metal_sharpen(uint8_t *pixels, size_t length, uint32_t width,
                            uint32_t height, const char *source) {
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
    id<MTLBuffer> input = [queue.device newBufferWithBytes:pixels
        length:length options:MTLResourceStorageModeShared];
    id<MTLBuffer> output = [queue.device newBufferWithLength:length
        options:MTLResourceStorageModeShared];
    if (!input || !output) return false;
    id<MTLCommandBuffer> command = [queue commandBuffer];
    id<MTLComputeCommandEncoder> encoder = [command computeCommandEncoder];
    if (!encoder) return false;
    uint32_t size[] = {width, height};
    [encoder setComputePipelineState:pipeline];
    [encoder setBuffer:input offset:0 atIndex:0];
    [encoder setBuffer:output offset:0 atIndex:1];
    [encoder setBytes:size length:sizeof(size) atIndex:2];
    [encoder dispatchThreadgroups:MTLSizeMake((width + 15)/16, (height + 15)/16, 1)
             threadsPerThreadgroup:MTLSizeMake(16, 16, 1)];
    [encoder endEncoding];
    [command commit];
    [command waitUntilCompleted];
    if (command.status != MTLCommandBufferStatusCompleted) return false;
    memcpy(pixels, output.contents, length);
    return true;
  }
}
