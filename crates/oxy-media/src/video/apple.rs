//! Private per-playback Mach channel. A surface remains leased from the
//! producer through IPC, the latest-frame mailbox and native presentation.
use super::{Layout, invalid};
use std::{
    ffi::{CStr, c_char, c_void},
    io,
    ptr::NonNull,
};

unsafe extern "C" {
    fn oxy_video_listen(name: *mut c_char) -> u32;
    fn oxy_video_close(port: u32, name: *const c_char);
    fn oxy_video_receive(port: u32, pid: u32, w: u32, h: u32) -> *mut c_void;
    fn oxy_video_release(surface: *mut c_void);
}

pub(super) struct Channel {
    port: u32,
    name: [c_char; 128],
}
impl Channel {
    pub(super) fn new() -> io::Result<Self> {
        let mut name = [0; 128];
        // SAFETY: the native side writes at most 128 bytes including NUL.
        let port = unsafe { oxy_video_listen(name.as_mut_ptr()) };
        if port == 0 {
            return Err(io::Error::other("Cannot create video port"));
        }
        Ok(Self { port, name })
    }
    pub(super) fn name(&self) -> &str {
        // SAFETY: generated UUID-based ASCII service name is terminated.
        unsafe { CStr::from_ptr(self.name.as_ptr()) }
            .to_str()
            .unwrap()
    }
    pub(super) fn receive(&self, pid: u32, layout: Layout) -> io::Result<Surface> {
        // SAFETY: the port is owned by this channel until Drop. The bridge
        // verifies sender and geometry before transferring one retained lease.
        NonNull::new(unsafe { oxy_video_receive(self.port, pid, layout.width, layout.height) })
            .map(Surface)
            .ok_or_else(invalid)
    }
}
impl Drop for Channel {
    fn drop(&mut self) {
        // SAFETY: sole owner of the receive right and registration.
        unsafe { oxy_video_close(self.port, self.name.as_ptr()) }
    }
}

pub struct Surface(NonNull<c_void>);
// SAFETY: an IOSurface lease is transferable between threads. Only the
// producer can write after every lease and compositor reference is gone.
unsafe impl Send for Surface {}
impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: matches the single retained lease received from the channel.
        unsafe { oxy_video_release(self.0.as_ptr()) }
    }
}

unsafe extern "C" {
    fn oxy_video_presentation() -> *mut c_void;
    fn oxy_video_attach(
        handle: *mut c_void,
        native: *mut c_void,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        window_rect: bool,
    );
    fn oxy_video_seek(handle: *mut c_void, generation: u64);
    fn oxy_video_present(handle: *mut c_void, surface: *mut c_void, aspect: f64, generation: u64);
    fn oxy_video_detach(handle: *mut c_void);
}

/// A single, non-reusable presentation target. No UI references cross IPC.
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
    /// # Safety
    /// Call on the main thread with a live NSView from the host.
    pub unsafe fn attach(&self, native: *mut c_void, rect: [f64; 4]) {
        self.mount(native, rect, false);
    }
    /// Bottom-left origin in window points for a full-window webview.
    ///
    /// # Safety
    /// Call on the main thread with a live NSView from the host.
    pub unsafe fn attach_window_rect(&self, native: *mut c_void, rect: [f64; 4]) {
        self.mount(native, rect, true);
    }
    fn mount(&self, native: *mut c_void, rect: [f64; 4], window_rect: bool) {
        let [x, y, w, h] = rect;
        if native.is_null() || !rect.iter().all(|n| n.is_finite()) || w < 0. || h < 0. {
            return;
        }
        // SAFETY: caller supplies the live window/view for this synchronous call.
        unsafe { oxy_video_attach(self.0.as_ptr(), native, x, y, w, h, window_rect) }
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
