//! Native Loupe geometry. The UI adapter supplies a host handle directly.
use raw_window_handle::RawWindowHandle;
use std::{
    io,
    sync::{Arc, Mutex},
};

#[cfg(target_os = "linux")]
mod x11;
#[cfg(target_os = "linux")]
use std::num::NonZeroU32;
#[cfg(target_os = "linux")]
use x11::Child as Host;
#[cfg(windows)]
mod win32;
#[cfg(windows)]
use win32::Host;
#[cfg(windows)]
pub(super) use win32::Placement;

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
    host: Option<Arc<Host>>,
    last: Option<(Rect, Option<Rect>)>,
    error: Option<String>,
}

pub struct Presentation(Mutex<Stage>);

/// A render worker retains its stage without retaining the UI session.
#[derive(Clone)]
pub struct Window(Arc<Host>);

#[cfg(target_os = "linux")]
impl Window {
    pub(super) fn id(&self) -> NonZeroU32 {
        self.0.id
    }
}

impl Presentation {
    pub fn new() -> io::Result<Self> {
        Ok(Self(Mutex::default()))
    }
    pub fn window(&self) -> Result<Option<Window>, String> {
        let stage = self.0.lock().unwrap();
        if let Some(error) = &stage.error {
            return Err(error.clone());
        }
        Ok(stage.host.as_ref().map(|c| Window(Arc::clone(c))))
    }
    /// Call on the parent window's UI thread while the window is live.
    pub fn attach(
        &self,
        parent: RawWindowHandle,
        rect: [f64; 4],
        scale: f64,
        controls: Option<[f64; 4]>,
    ) {
        let mut stage = self.0.lock().unwrap();
        if stage.error.is_some() {
            return;
        }
        if let Err(error) = stage.layout(parent, rect, scale, controls) {
            stage.host = None;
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
        controls: Option<[f64; 4]>,
    ) -> Result<(), String> {
        let controls = super::control_region(rect, controls)
            .map(|bar| Rect::pixels(bar, scale))
            .transpose()?;
        let rect = Rect::pixels(rect, scale)?;
        if self.last == Some((rect, controls)) {
            return Ok(());
        }
        if self.host.is_none() && rect.visible() {
            self.host = Some(Arc::new(Host::create(parent)?));
        }
        #[cfg(windows)]
        if let Some(host) = &self.host {
            let radius = (super::VIDEO_CONTROL_RADIUS * scale).round() as i32;
            host.update(rect, controls, radius);
        }
        #[cfg(target_os = "linux")]
        if let Some(child) = &self.host {
            if rect.visible() {
                let radius = (super::VIDEO_CONTROL_RADIUS * scale).round() as i32;
                child.clip(rect, controls, radius)?;
            }
            if self.last.is_none_or(|(last, _)| last != rect) {
                child.place(rect)?;
            }
        }
        self.last = Some((rect, controls));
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
