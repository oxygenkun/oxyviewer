//! A native child clipped to the Loupe stage. The parent handle is obtained
//! by the UI adapter, never by IPC. The helper gets only the child ID.
use raw_window_handle::RawWindowHandle;
use std::{io, num::NonZeroU32, sync::Mutex};

#[cfg(target_os = "linux")]
mod x11;
#[cfg(target_os = "linux")]
use x11::Child;
#[cfg(windows)]
mod win32;
#[cfg(windows)]
use win32::Child;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Rect {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

impl Rect {
    fn pixels(rect: [f64; 4], scale: f64) -> Result<Self, String> {
        let [x, y, width, height] = rect.map(|v| (v * scale).round());
        if [x, y, width, height]
            .iter()
            .any(|v| !v.is_finite() || v.abs() > 32767.)
            || width < 0.
            || height < 0.
            || scale <= 0.
        {
            return Err("Invalid video stage geometry".into());
        }
        Ok(Self {
            x: x as i32,
            y: y as i32,
            width: width as i32,
            height: height as i32,
        })
    }

    fn visible(self) -> bool {
        self.width > 0 && self.height > 0
    }
}

#[derive(Default)]
struct Stage {
    child: Option<Child>,
    last: Option<Rect>,
    error: Option<String>,
}

pub struct Presentation(Mutex<Stage>);

impl Presentation {
    pub fn new() -> io::Result<Self> {
        Ok(Self(Mutex::default()))
    }
    pub fn window_id(&self) -> Result<Option<NonZeroU32>, String> {
        let stage = self.0.lock().unwrap();
        if let Some(error) = &stage.error {
            return Err(error.clone());
        }
        Ok(stage.child.as_ref().map(|child| child.id))
    }
    /// Call on the parent window's UI thread while the window is live.
    pub fn attach(&self, parent: RawWindowHandle, rect: [f64; 4], scale: f64) {
        let mut stage = self.0.lock().unwrap();
        if stage.error.is_some() {
            return;
        }
        if let Err(error) = stage.layout(parent, rect, scale) {
            stage.child = None;
            stage.error = Some(error);
        }
    }
}

impl Stage {
    fn layout(
        &mut self,
        parent: RawWindowHandle,
        rect: [f64; 4],
        scale: f64,
    ) -> Result<(), String> {
        let rect = Rect::pixels(rect, scale)?;
        if self.last == Some(rect) {
            return Ok(());
        }
        if self.child.is_none() && rect.visible() {
            self.child = Some(Child::create(parent)?);
        }
        if let Some(child) = &self.child {
            child.place(rect)?;
        }
        self.last = Some(rect);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scale_hide_and_validate_child() {
        let r = Rect::pixels([5., 2., 640., 360.], 1.5).unwrap();
        assert_eq!((r.x, r.y, r.width, r.height), (8, 3, 960, 540));
        assert!(!Rect::pixels([0.; 4], 2.).unwrap().visible());
        assert!(Rect::pixels([f64::NAN; 4], 1.).is_err());
        assert!(Rect::pixels([20000.; 4], 2.).is_err());
    }
}
