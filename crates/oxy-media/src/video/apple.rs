//! IOSurface leases pass directly from the renderer to the latest-frame mailbox.
use super::invalid;
use std::{ffi::c_void, io, ptr::NonNull};

unsafe extern "C" {
    fn oxy_video_release(surface: *mut c_void);
}

pub struct Surface(pub(super) NonNull<c_void>);
// SAFETY: an IOSurface lease is transferable between threads. Only the
// producer can write after every lease and compositor reference is gone.
unsafe impl Send for Surface {}
impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: matches the single retained lease acquired in oxy_video_lease.
        unsafe { oxy_video_release(self.0.as_ptr()) }
    }
}

unsafe extern "C" {
    fn oxy_video_presentation() -> *mut c_void;
    fn oxy_video_embedded_view(handle: *mut c_void) -> *mut c_void;
    fn oxy_video_attach(
        handle: *mut c_void,
        native: *mut c_void,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        window_rect: bool,
        controls: *const f64,
        radius: f64,
        opacity: f64,
    );
    fn oxy_video_seek(handle: *mut c_void, generation: u64);
    fn oxy_video_present(handle: *mut c_void, surface: *mut c_void, aspect: f64, generation: u64);
    fn oxy_video_detach(handle: *mut c_void);
}

/// A single, non-reusable presentation target.
pub struct Presentation(NonNull<c_void>);
// SAFETY: the Objective-C object marshals all layer access to the main queue.
// Seek and detach invalidate queued draws through atomic properties.
unsafe impl Send for Presentation {}
// SAFETY: concurrent references call only the synchronized methods below.
unsafe impl Sync for Presentation {}
impl Presentation {
    pub fn new() -> io::Result<Self> {
        // SAFETY: creates an owned presenter without touching AppKit.
        NonNull::new(unsafe { oxy_video_presentation() })
            .map(Self)
            .ok_or_else(invalid)
    }
    /// Obtain this presentation's unattached NSView once on the main thread.
    /// The pointer is borrowed from the presentation. The embedding toolkit
    /// must retain the view and own its placement and removal.
    pub fn embedded_view(&self) -> io::Result<NonNull<c_void>> {
        // SAFETY: the presenter is live. The bridge checks thread and ownership
        // before creating a view, and rejects repeated or mixed attachment.
        NonNull::new(unsafe { oxy_video_embedded_view(self.0.as_ptr()) })
            .ok_or_else(|| io::Error::other("Video stage unavailable"))
    }

    /// # Safety
    /// Call on the main thread with a live NSView from the host.
    pub unsafe fn attach(&self, native: *mut c_void, rect: [f64; 4], controls: Option<[f64; 4]>) {
        self.mount(native, rect, false, controls, 100);
    }
    /// Bottom-left origin in window points for a full-window webview.
    ///
    /// # Safety
    /// Call on the main thread with a live NSView from the host.
    pub unsafe fn attach_window_rect(
        &self,
        native: *mut c_void,
        rect: [f64; 4],
        controls: Option<[f64; 4]>,
        controls_opacity: u8,
    ) {
        self.mount(native, rect, true, controls, controls_opacity);
    }
    fn mount(
        &self,
        native: *mut c_void,
        rect: [f64; 4],
        window_rect: bool,
        controls: Option<[f64; 4]>,
        controls_opacity: u8,
    ) {
        let [x, y, w, h] = rect;
        if native.is_null() || !rect.iter().all(|n| n.is_finite()) || w < 0. || h < 0. {
            return;
        }
        let region = super::control_region(rect, controls).unwrap_or_default();
        // SAFETY: the host view and the four coordinates live through this synchronous call.
        unsafe {
            oxy_video_attach(
                self.0.as_ptr(),
                native,
                x,
                y,
                w,
                h,
                window_rect,
                region.as_ptr(),
                super::VIDEO_CONTROL_RADIUS,
                f64::from(controls_opacity.min(100)) / 100.,
            );
        }
    }
    pub fn seek(&self, generation: u64) {
        // SAFETY: this presenter is live for the atomic update.
        unsafe { oxy_video_seek(self.0.as_ptr(), generation) }
    }
    pub fn present(&self, surface: &Surface, status: super::Status) {
        // SAFETY: the bridge takes its own lease before enqueueing.
        unsafe {
            oxy_video_present(
                self.0.as_ptr(),
                surface.0.as_ptr(),
                status.layout.aspect.into(),
                status.generation,
            );
        }
    }
}
impl Drop for Presentation {
    fn drop(&mut self) {
        // SAFETY: invalidates queued draws and releases the owned presenter.
        unsafe { oxy_video_detach(self.0.as_ptr()) }
    }
}

#[cfg(test)]
#[path = "apple_tests.rs"]
mod tests;
