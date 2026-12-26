//! Pass the current EGL context and, when available, its VA-API render node
//! to libmpv. A paused video must also redraw after a resize.
use super::{mpv, render::param};
use std::{
    ffi::{c_char, c_void},
    num::NonZeroU32,
    ptr,
};

unsafe extern "C" {
    fn oxy_video_gl(id: u32) -> *mut c_void;
    pub fn oxy_video_proc(ctx: *mut c_void, name: *const c_char) -> *mut c_void;
    fn oxy_video_fd(renderer: *mut c_void) -> i32;
    fn oxy_video_dimensions(renderer: *mut c_void, w: *mut i32, h: *mut i32) -> i32;
    fn oxy_video_swap(renderer: *mut c_void) -> i32;
    fn oxy_video_free(renderer: *mut c_void);
}

// mpv_opengl_drm_params_v2 from render_gl.h. mpv copies this record but
// borrows render_fd until the context is destroyed.
#[repr(C)]
struct Drm {
    fd: i32,
    crtc_id: i32,
    connector_id: i32,
    atomic_request_ptr: *mut c_void,
    render_fd: i32,
}

pub struct Gpu {
    raw: *mut c_void,
    width: i32,
    height: i32,
    drm: Drm,
}

impl Gpu {
    pub fn new(id: NonZeroU32) -> Result<Self, String> {
        // SAFETY: the caller retains the host child through context teardown.
        let raw = unsafe { oxy_video_gl(id.get()) };
        if raw.is_null() {
            return Err("Cannot create EGL video surface".into());
        }
        // SAFETY: the returned descriptor is owned by the live renderer.
        let render_fd = unsafe { oxy_video_fd(raw) };
        Ok(Self {
            raw,
            width: 0,
            height: 0,
            drm: Drm {
                fd: -1,
                crtc_id: 0,
                connector_id: 0,
                atomic_request_ptr: ptr::null_mut(),
                render_fd,
            },
        })
    }

    pub fn drm_param(&mut self) -> mpv::Param {
        param(16, ptr::from_mut(&mut self.drm).cast())
    }

    pub fn resized(&mut self) -> Result<bool, String> {
        let previous = (self.width, self.height);
        // SAFETY: two disjoint writable fields and a live EGL surface.
        if unsafe { oxy_video_dimensions(self.raw, &mut self.width, &mut self.height) } == 0 {
            return Err("Video stage unavailable".into());
        }
        Ok(previous != (self.width, self.height))
    }

    pub fn render(
        &mut self,
        api: &mpv::Api,
        ctx: *mut c_void,
        accept: impl FnOnce() -> bool,
    ) -> Result<bool, String> {
        let mut fbo = mpv::Fbo {
            fbo: 0,
            w: self.width.max(1),
            h: self.height.max(1),
            internal_format: 0,
        };
        let mut flip = 1_i32;
        let mut params = [
            param(mpv::OPENGL_FBO, ptr::from_mut(&mut fbo).cast()),
            param(mpv::FLIP_Y, ptr::from_mut(&mut flip).cast()),
            param(0, ptr::null_mut()),
        ];
        // SAFETY: default framebuffer and context belong to this thread.
        let code = unsafe { (api.render_context_render)(ctx, params.as_mut_ptr()) };
        if code >= 0 && !accept() {
            return Ok(false);
        }
        // SAFETY: the draw surface is current through this synchronous swap.
        if code < 0 || unsafe { oxy_video_swap(self.raw) } == 0 {
            return Err(format!("EGL video presentation failed ({code})"));
        }
        Ok(true)
    }
}

impl Drop for Gpu {
    fn drop(&mut self) {
        // SAFETY: libmpv context was freed first, on this same render thread.
        unsafe { oxy_video_free(self.raw) }
    }
}
