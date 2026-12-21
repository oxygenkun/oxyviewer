// The helper owns CGL and writes directly into private shareable surfaces.
// Only send rights move across the process boundary. Never use global IDs.
#define GL_SILENCE_DEPRECATION
#import <AppKit/AppKit.h>
#import <QuartzCore/QuartzCore.h>
#import <IOSurface/IOSurface.h>
#import <OpenGL/gl3.h>
#import <OpenGL/OpenGL.h>
#import <OpenGL/CGLIOSurface.h>
#include <mach/mach.h>
#include <servers/bootstrap.h>
#include <dlfcn.h>

typedef struct {
    mach_msg_header_t header;
    mach_msg_body_t body;
    mach_msg_port_descriptor_t surface;
} FrameMessage;

mach_port_t oxy_video_listen(char *name) {
    @autoreleasepool {
        snprintf(name, 128, "app.oxyviewer.video.%s", NSUUID.UUID.UUIDString.UTF8String);
        mach_port_t port = MACH_PORT_NULL;
        if (mach_port_allocate(mach_task_self(), MACH_PORT_RIGHT_RECEIVE, &port)) return 0;
        if (mach_port_insert_right(mach_task_self(), port, port, MACH_MSG_TYPE_MAKE_SEND) ||
            bootstrap_register(bootstrap_port, name, port)) {
            mach_port_destroy(mach_task_self(), port);
            return 0;
        }
        return port;
    }
}

void oxy_video_close(mach_port_t port, const char *name) {
    (void)bootstrap_register(bootstrap_port, (char *)name, MACH_PORT_NULL);
    mach_port_destroy(mach_task_self(), port);
}

IOSurfaceRef oxy_video_receive(mach_port_t port, int pid, uint32_t w, uint32_t h) {
    struct {
        FrameMessage message;
        mach_msg_audit_trailer_t trailer;
    } packet = {0};
    FrameMessage *m = &packet.message;
    mach_msg_option_t options = MACH_RCV_MSG | MACH_RCV_TIMEOUT |
        MACH_RCV_TRAILER_TYPE(MACH_MSG_TRAILER_FORMAT_0) |
        MACH_RCV_TRAILER_ELEMENTS(MACH_RCV_TRAILER_AUDIT);
    if (mach_msg(&m->header, options, 0, sizeof(packet), port, 500, MACH_PORT_NULL)) return NULL;
    IOSurfaceRef surface = NULL;
    if (m->header.msgh_size == sizeof(*m) &&
        (m->header.msgh_bits & MACH_MSGH_BITS_COMPLEX) && m->body.msgh_descriptor_count == 1 &&
        m->surface.type == MACH_MSG_PORT_DESCRIPTOR && m->surface.disposition == MACH_MSG_TYPE_PORT_SEND &&
        packet.trailer.msgh_trailer_size >= sizeof(mach_msg_audit_trailer_t) &&
        packet.trailer.msgh_audit.val[5] == (uint32_t)pid) {
        surface = IOSurfaceLookupFromMachPort(m->surface.name);
        if (surface) {
            if (IOSurfaceGetWidth(surface) != w || IOSurfaceGetHeight(surface) != h ||
                IOSurfaceGetPixelFormat(surface) != 'BGRA') {
                CFRelease(surface);
                surface = NULL;
            } else {
                // Take a local lease before destroying the in-flight port lease.
                IOSurfaceIncrementUseCount(surface);
            }
        }
    }
    mach_msg_destroy(&m->header);
    return surface;
}

void oxy_video_release(IOSurfaceRef surface) {
    IOSurfaceDecrementUseCount(surface);
    CFRelease(surface);
}

enum { SlotCount = 3 };
typedef struct {
    CGLContextObj context;
    mach_port_t sink;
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
    if (r->sink) mach_port_deallocate(mach_task_self(), r->sink);
    free(r);
}

Renderer *oxy_video_gl(const char *name) {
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
    if (result || CGLSetCurrentContext(r->context) ||
        bootstrap_look_up(bootstrap_port, name, &r->sink)) {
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

bool oxy_video_send(Renderer *r) {
    // The compositor uses a different API and process. Ensure its first
    // read cannot race the final draw. No glReadPixels or CPU copy.
    glFinish();
    mach_port_t port = IOSurfaceCreateMachPort(r->slot[r->current]);
    if (!port) return false;
    FrameMessage msg = {
        .header = {
            .msgh_bits = MACH_MSGH_BITS_COMPLEX | MACH_MSGH_BITS(MACH_MSG_TYPE_COPY_SEND, 0),
            .msgh_size = sizeof(FrameMessage),
            .msgh_remote_port = r->sink,
        },
        .body.msgh_descriptor_count = 1,
        .surface = {.name=port, .disposition=MACH_MSG_TYPE_COPY_SEND, .type=MACH_MSG_PORT_DESCRIPTOR},
    };
    kern_return_t result = mach_msg(&msg.header, MACH_SEND_MSG | MACH_SEND_TIMEOUT,
        sizeof(msg), 0, MACH_PORT_NULL, 250, MACH_PORT_NULL);
    mach_port_deallocate(mach_task_self(), port);
    return result == KERN_SUCCESS;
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

void oxy_video_attach(void *handle, void *native, double x, double y, double w, double h, bool windowRect) {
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
