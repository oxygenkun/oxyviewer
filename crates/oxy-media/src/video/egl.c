// EGL belongs to the render thread. The host owns the X11/XWayland child
// and its input/clip regions. No mpv X11 video output code is linked.
#include <X11/Xlib.h>
#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <fcntl.h>
#include <stdlib.h>
#include <unistd.h>

typedef struct {
    Display *x;
    EGLDisplay display;
    EGLContext context;
    EGLSurface surface;
    int render_fd;
} Renderer;

void oxy_video_free(Renderer *r) {
    if (r->display != EGL_NO_DISPLAY) {
        eglMakeCurrent(r->display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
        if (r->surface) eglDestroySurface(r->display, r->surface);
        if (r->context) eglDestroyContext(r->display, r->context);
        eglTerminate(r->display);
    }
    if (r->render_fd >= 0) close(r->render_fd);
    if (r->x) XCloseDisplay(r->x);
    free(r);
}

// Select the render node of this EGL display, never an arbitrary card.
static int render_node(EGLDisplay display) {
    PFNEGLQUERYDISPLAYATTRIBEXTPROC query = (PFNEGLQUERYDISPLAYATTRIBEXTPROC)
        eglGetProcAddress("eglQueryDisplayAttribEXT");
    PFNEGLQUERYDEVICESTRINGEXTPROC device = (PFNEGLQUERYDEVICESTRINGEXTPROC)
        eglGetProcAddress("eglQueryDeviceStringEXT");
    EGLAttrib id = 0;
    if (!query || !device || !query(display, EGL_DEVICE_EXT, &id)) return -1;
    const char *path = device((EGLDeviceEXT)id, EGL_DRM_RENDER_NODE_FILE_EXT);
    return path ? open(path, O_RDWR | O_CLOEXEC) : -1;
}

Renderer *oxy_video_gl(unsigned int xid) {
    Renderer *r = calloc(1, sizeof(*r));
    if (!r) return NULL;
    r->render_fd = -1;
    r->x = XOpenDisplay(NULL);
    XWindowAttributes window;
    if (!r->x || !XGetWindowAttributes(r->x, xid, &window)) goto fail;
    r->display = eglGetDisplay(r->x);
    if (!r->display || !eglInitialize(r->display, NULL, NULL) ||
        !eglBindAPI(EGL_OPENGL_API)) goto fail;

    // A compositor may use a 32-bit visual even on a 24-bit screen.
    EGLint attrs[] = {EGL_SURFACE_TYPE, EGL_WINDOW_BIT,
                      EGL_RENDERABLE_TYPE, EGL_OPENGL_BIT, EGL_NONE};
    EGLint count;
    if (!eglChooseConfig(r->display, attrs, NULL, 0, &count) || count < 1) goto fail;
    EGLConfig *configs = calloc(count, sizeof(*configs));
    if (!configs) goto fail;
    EGLConfig config = NULL;
    if (eglChooseConfig(r->display, attrs, configs, count, &count)) {
        for (int i = 0; i < count; i++) {
            EGLint visual;
            if (eglGetConfigAttrib(r->display, configs[i], EGL_NATIVE_VISUAL_ID, &visual)
                && (VisualID)visual == XVisualIDFromVisual(window.visual)) {
                config = configs[i];
                break;
            }
        }
    }
    free(configs);
    if (!config) goto fail;
    r->surface = eglCreateWindowSurface(r->display, config, xid, NULL);
    r->context = eglCreateContext(r->display, config, EGL_NO_CONTEXT, NULL);
    if (!r->surface || !r->context ||
        !eglMakeCurrent(r->display, r->surface, r->surface, r->context)) goto fail;
    r->render_fd = render_node(r->display);
    return r;
fail:
    oxy_video_free(r);
    return NULL;
}

int oxy_video_fd(Renderer *r) { return r->render_fd; }
void *oxy_video_proc(void *ctx, const char *name) {
    (void)ctx;
    return (void *)eglGetProcAddress(name);
}
int oxy_video_dimensions(Renderer *r, int *w, int *h) {
    return eglQuerySurface(r->display, r->surface, EGL_WIDTH, w) &&
           eglQuerySurface(r->display, r->surface, EGL_HEIGHT, h);
}
int oxy_video_swap(Renderer *r) { return eglSwapBuffers(r->display, r->surface); }
