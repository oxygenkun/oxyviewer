//! One CGL context on the libmpv render thread. No readback or pixel pipe.
use super::render::param;
use libmpv2_sys as sys;
use oxy_media::video::Layout;
use std::{
    ffi::{CString, c_char, c_void},
    ptr, thread,
    time::Duration,
};

unsafe extern "C" {
    fn oxy_video_gl(name: *const c_char) -> *mut c_void;
    pub fn oxy_video_proc(ctx: *mut c_void, name: *const c_char) -> *mut c_void;
    fn oxy_video_target(renderer: *mut c_void, w: u32, h: u32) -> i32;
    fn oxy_video_send(renderer: *mut c_void) -> bool;
    fn oxy_video_free(renderer: *mut c_void);
}

pub struct Gpu(*mut c_void);
impl Gpu {
    pub fn new() -> Result<Option<Self>, String> {
        let Ok(port) = std::env::var("OXY_VIDEO_PORT") else {
            return Ok(None);
        };
        let port = CString::new(port).map_err(|e| e.to_string())?;
        // SAFETY: the bridge resolves the service synchronously and makes
        // the accelerated CGL context current on this thread.
        let raw = unsafe { oxy_video_gl(port.as_ptr()) };
        if raw.is_null() {
            return Err("Cannot initialize native video output".into());
        }
        Ok(Some(Self(raw)))
    }

    pub fn render(
        &mut self,
        ctx: *mut sys::mpv_render_context,
        layout: Layout,
        cancelled: impl Fn() -> bool,
    ) -> Result<bool, String> {
        let fbo = loop {
            // SAFETY: we own the current context and all its target slots.
            let id = unsafe { oxy_video_target(self.0, layout.width, layout.height) };
            if id > 0 {
                break id;
            }
            if id < 0 {
                return Err("Native video surface unavailable".into());
            }
            // The compositor may retain all slots during a window drag.
            // Retry without allocating more or failing a paused redraw.
            if cancelled() {
                return Ok(false);
            }
            thread::sleep(Duration::from_millis(2));
        };
        let mut target = sys::mpv_opengl_fbo {
            fbo,
            w: layout.width as i32,
            h: layout.height as i32,
            internal_format: 0x8058,
        };
        let mut params = [
            param(
                sys::mpv_render_param_type_MPV_RENDER_PARAM_OPENGL_FBO,
                ptr::from_mut(&mut target).cast(),
            ),
            param(0, ptr::null_mut()),
        ];
        // SAFETY: ctx is the live borrowed renderer bound to this CGL context.
        let result = unsafe { sys::mpv_render_context_render(ctx, params.as_mut_ptr()) };
        if result < 0 {
            return Err(format!("OpenGL render failed: {result}"));
        }
        // SAFETY: rendering finished, publish only this slot's Mach right.
        if !unsafe { oxy_video_send(self.0) } {
            return Err("Native video channel closed".into());
        }
        Ok(true)
    }
}
impl Drop for Gpu {
    fn drop(&mut self) {
        // SAFETY: runs after render_context_free on the owning thread.
        unsafe { oxy_video_free(self.0) }
    }
}
