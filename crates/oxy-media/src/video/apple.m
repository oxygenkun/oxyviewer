// The render thread writes three reusable, privately leased IOSurfaces.
#define GL_SILENCE_DEPRECATION
#import <AppKit/AppKit.h>
#import <QuartzCore/QuartzCore.h>
#import <IOSurface/IOSurface.h>
#import <OpenGL/gl3.h>
#import <OpenGL/OpenGL.h>
#import <OpenGL/CGLIOSurface.h>
#include <dlfcn.h>

void oxy_video_release(IOSurfaceRef surface) {
    IOSurfaceDecrementUseCount(surface);
    CFRelease(surface);
}

enum { SlotCount = 3 };
typedef struct {
    CGLContextObj context;
    GLuint fbo;
    GLuint texture[SlotCount];
    IOSurfaceRef slot[SlotCount];
    int current;
} Renderer;

void oxy_video_free(Renderer *r) {
    if (r->context) {
        glDeleteFramebuffers(1, &r->fbo);
        glDeleteTextures(SlotCount, r->texture);
        for (int i=0; i<SlotCount; ++i) if (r->slot[i]) CFRelease(r->slot[i]);
        CGLSetCurrentContext(NULL);
        CGLReleaseContext(r->context);
    }
    free(r);
}

Renderer *oxy_video_gl(void) {
    CGLPixelFormatAttribute attrs[] = {
        kCGLPFAOpenGLProfile, (CGLPixelFormatAttribute)kCGLOGLPVersion_3_2_Core,
        kCGLPFAAccelerated, kCGLPFAAllowOfflineRenderers, 0
    };
    CGLPixelFormatObj format = NULL;
    GLint count = 0;
    if (CGLChoosePixelFormat(attrs, &format, &count) || !format) return NULL;
    Renderer *r = calloc(1, sizeof(Renderer));
    if (!r) { CGLReleasePixelFormat(format); return NULL; }
    CGLError result = CGLCreateContext(format, NULL, &r->context);
    CGLReleasePixelFormat(format);
    if (result || CGLSetCurrentContext(r->context)) {
        oxy_video_free(r);
        return NULL;
    }
    glGenFramebuffers(1, &r->fbo);
    glGenTextures(SlotCount, r->texture);
    return r;
}

void *oxy_video_proc(void *ctx, const char *name) { (void)ctx; return dlsym(RTLD_DEFAULT, name); }

// Return 0 for backpressure, -1 for a fatal allocation or format failure.
int oxy_video_target(Renderer *r, uint32_t w, uint32_t h) {
    @autoreleasepool {
        int i;
        for (i=0; i<SlotCount; i++)
            if (!r->slot[i] || !IOSurfaceIsInUse(r->slot[i])) break;
        if (i == SlotCount) return 0;
        r->current = i;
        IOSurfaceRef surface = r->slot[i];
        if (!surface || IOSurfaceGetWidth(surface) != w || IOSurfaceGetHeight(surface) != h) {
            if (surface) CFRelease(surface);
            r->slot[i] = surface = IOSurfaceCreate((__bridge CFDictionaryRef)@{
                (id)kIOSurfaceWidth: @(w), (id)kIOSurfaceHeight: @(h),
                (id)kIOSurfaceBytesPerElement: @4, (id)kIOSurfacePixelFormat: @((uint32_t)'BGRA')
            });
            if (!surface) return -1;
            IOSurfaceSetValue(surface, kIOSurfaceColorSpace, kCGColorSpaceSRGB);
            glBindTexture(GL_TEXTURE_RECTANGLE, r->texture[i]);
            CGLError error = CGLTexImageIOSurface2D(r->context, GL_TEXTURE_RECTANGLE, GL_RGBA8,
                w, h, GL_BGRA, GL_UNSIGNED_INT_8_8_8_8_REV, surface, 0);
            glBindTexture(GL_TEXTURE_RECTANGLE, 0);
            if (error) return -1;
        }
        glBindFramebuffer(GL_FRAMEBUFFER, r->fbo);
        glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_RECTANGLE, r->texture[i], 0);
        GLenum status = glCheckFramebufferStatus(GL_FRAMEBUFFER);
        glBindFramebuffer(GL_FRAMEBUFFER, 0);
        return status == GL_FRAMEBUFFER_COMPLETE ? (int)r->fbo : -1;
    }
}

IOSurfaceRef oxy_video_lease(Renderer *r) {
    glFinish();
    IOSurfaceRef surface = r->slot[r->current];
    CFRetain(surface);
    IOSurfaceIncrementUseCount(surface);
    return surface;
}

// A transparent, non-interactive sibling of the host canvas. Only the movie
// rectangle is covered. All controls remain in the host UI.
@interface OxyVideoView : NSView
@end
@implementation OxyVideoView
- (NSView *)hitTest:(NSPoint)point { (void)point; return nil; }
@end

@interface OxyPresentation : NSObject
@property(nonatomic,strong) OxyVideoView *view;
@property(nonatomic,strong) CALayer *picture;
@property(nonatomic) NSRect bounds;
@property(nonatomic) CGRect controls;
@property(nonatomic,assign) IOSurfaceRef displayed;
@property(nonatomic) CGFloat aspect;
@property(atomic) uint64_t generation;
@property(atomic) BOOL closed;
- (void)layout;
@end

@implementation OxyPresentation
- (void)layout {
    NSView *parent = self.view.superview;
    NSRect rect = self.bounds;
    if (!parent || self.closed) return;
    self.view.frame = rect;
    CGFloat aspect = self.aspect > 0 ? self.aspect : 1;
    CGFloat h = MIN(NSHeight(rect), NSWidth(rect) / aspect), w = h * aspect;
    self.picture.frame = CGRectMake((NSWidth(rect)-w)/2, (NSHeight(rect)-h)/2, w, h);
}
@end

void *oxy_video_presentation(void) {
    return (__bridge_retained void *)[OxyPresentation new];
}

void oxy_video_attach(void *handle, void *native, double x, double y, double w, double h, bool windowRect, const double controls[4], double radius) {
    NSCAssert(NSThread.isMainThread, @"Attach must run on the UI thread");
    OxyPresentation *p = (__bridge OxyPresentation *)handle;
    if (p.closed) return;
    NSView *source = (__bridge NSView *)native;
    NSView *parent = source.window.contentView;
    if (!parent) return;
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    if (!p.view) {
        p.view = [[OxyVideoView alloc] initWithFrame:NSZeroRect];
        p.view.wantsLayer = YES;
        p.picture = [CALayer layer];
        p.picture.opaque = YES;
        if (p.displayed) p.picture.contents = (__bridge id)p.displayed;
        [p.view.layer addSublayer:p.picture];
        [parent addSubview:p.view positioned:NSWindowAbove relativeTo:nil];
    }
    NSRect rect = NSMakeRect(x,y,w,h);
    if (windowRect) source = nil; // convertRect:fromView:nil uses window coordinates.
    else if (!source.isFlipped) rect.origin.y = NSHeight(source.bounds) - NSMaxY(rect);
    p.bounds = NSIntersectionRect([parent convertRect:rect fromView:source],parent.bounds);
    [p layout];

    // The native sibling sits above both GPUI and WKWebView. Cut out just
    // the host toolbar, keeping the picture's destination constant.
    CGRect bar = CGRectMake(controls[0], h - controls[1] - controls[3], controls[2], controls[3]);
    if (CGRectIsEmpty(bar)) {
        p.view.layer.mask = nil;
        p.controls = CGRectZero;
    } else if (!CGRectEqualToRect(p.controls, bar) ||
               !CGRectEqualToRect(p.view.layer.mask.frame, p.view.bounds)) {
        p.controls = bar;
        CAShapeLayer *mask = [CAShapeLayer layer];
        mask.frame = p.view.bounds;
        mask.fillRule = kCAFillRuleEvenOdd;
        CGMutablePathRef path = CGPathCreateMutable();
        CGPathAddRect(path, NULL, mask.bounds);
        CGPathAddRoundedRect(path, NULL, bar, radius, radius);
        mask.path = path;
        CGPathRelease(path);
        p.view.layer.mask = mask;
    }
    [CATransaction commit];
}

void oxy_video_seek(void *handle, uint64_t generation) {
    ((__bridge OxyPresentation *)handle).generation = generation;
}

void oxy_video_present(void *handle, IOSurfaceRef surface, double aspect, uint64_t generation) {
    OxyPresentation *p = (__bridge OxyPresentation *)handle;
    // Transfer a lease until Core Animation has taken ownership. The three
    // producer slots bound the number of pending main-queue blocks.
    CFRetain(surface);
    IOSurfaceIncrementUseCount(surface);
    dispatch_async(dispatch_get_main_queue(), ^{
        if (!p.closed && p.generation == generation) {
            [CATransaction begin];
            [CATransaction setDisableActions:YES];
            if (p.aspect != aspect) {
                p.aspect = aspect;
                [p layout];
            }
            IOSurfaceRef previous = p.displayed;
            p.displayed = surface;
            p.picture.contents = (__bridge id)surface;
            [CATransaction commit];
            if (previous) oxy_video_release(previous);
            return;
        }
        oxy_video_release(surface);
    });
}

void oxy_video_detach(void *handle) {
    OxyPresentation *p = (__bridge_transfer OxyPresentation *)handle;
    p.closed = YES;
    void (^remove)(void) = ^{
        p.picture.contents = nil;
        if (p.displayed) oxy_video_release(p.displayed);
        p.displayed = NULL;
        [p.view removeFromSuperview];
        p.view = nil;
        p.picture = nil;
    };
    if (NSThread.isMainThread) remove();
    else dispatch_async(dispatch_get_main_queue(), remove);
}
