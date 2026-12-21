use super::{NonZeroU32, RawWindowHandle, Rect};
use windows_sys::Win32::{Foundation::HWND, UI::WindowsAndMessaging::*};

pub(super) struct Child {
    pub(super) id: NonZeroU32,
    handle: usize,
}

impl Child {
    pub(super) fn create(parent: RawWindowHandle) -> Result<Self, String> {
        let RawWindowHandle::Win32(parent) = parent else {
            return Err("Expected a Win32 window".into());
        };
        let null = std::ptr::null_mut();
        // SAFETY: live parent on its UI thread. The system STATIC class
        // has no application callback or borrowed state. Keep focus in Loupe.
        let handle = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE,
                windows_sys::w!("STATIC"),
                std::ptr::null(),
                WS_CHILD | WS_DISABLED | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
                0,
                0,
                1,
                1,
                parent.hwnd.get() as HWND,
                null,
                null,
                null,
            )
        };
        // mpv's wid uses the lower 32 bits of HWND, also on Win64.
        let id = NonZeroU32::new(handle as usize as u32)
            .ok_or_else(|| std::io::Error::last_os_error().to_string())?;
        Ok(Self {
            id,
            handle: handle as usize,
        })
    }
    pub(super) fn place(&self, rect: Rect) -> Result<(), String> {
        let visibility = if rect.visible() {
            SWP_SHOWWINDOW
        } else {
            SWP_HIDEWINDOW
        };
        // SAFETY: this is the child owned by this stage, on its UI thread.
        if unsafe {
            SetWindowPos(
                self.handle as HWND,
                HWND_TOP,
                rect.x,
                rect.y,
                rect.width,
                rect.height,
                SWP_NOACTIVATE | visibility,
            )
        } == 0
        {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(())
    }
}
impl Drop for Child {
    fn drop(&mut self) {
        // SAFETY: WM_CLOSE makes the owning UI thread destroy its STATIC
        // window even when the last playback reference drops on a worker.
        unsafe {
            PostMessageW(self.handle as HWND, WM_CLOSE, 0, 0);
        }
    }
}
