//! The UI only publishes geometry. No HWND is created for video.
use super::{Mutex, RawWindowHandle, Rect, Window};
use windows::Win32::Foundation::RECT;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::video) struct Placement {
    viewport: Rect,
    controls: Option<Rect>,
    radius: i32,
}

pub(super) struct Host {
    handle: usize,
    placement: Mutex<Option<Placement>>,
    #[cfg(test)]
    sample: Mutex<Option<(u8, u8)>>,
}

impl Host {
    pub(super) fn create(parent: RawWindowHandle) -> Result<Self, String> {
        let RawWindowHandle::Win32(parent) = parent else {
            return Err("Expected a Win32 window".into());
        };
        Ok(Self {
            handle: parent.hwnd.get() as usize,
            placement: Mutex::new(None),
            #[cfg(test)]
            sample: Mutex::new(None),
        })
    }

    pub(super) fn update(&self, viewport: Rect, controls: Option<Rect>, radius: i32) {
        *self.placement.lock().unwrap() = Some(Placement {
            viewport,
            controls,
            radius,
        });
    }
}

impl Window {
    pub(in crate::video) fn hwnd(&self) -> usize {
        self.0.handle
    }

    #[cfg(test)]
    pub(in crate::video) fn record_pixels(&self, center: u8, toolbar_alpha: u8) {
        *self.0.sample.lock().unwrap() = Some((center, toolbar_alpha));
    }

    #[cfg(test)]
    pub(in crate::video) fn pixels(&self) -> Option<(u8, u8)> {
        *self.0.sample.lock().unwrap()
    }

    pub(in crate::video) fn placement(&self) -> Option<Placement> {
        *self.0.placement.lock().unwrap()
    }
}

impl Placement {
    pub(in crate::video) fn bounds(self) -> [i32; 4] {
        let Rect {
            x,
            y,
            width,
            height,
        } = self.viewport;
        [x, y, width, height]
    }

    // Clear only the opaque toolbar footprint. Coordinates are physical,
    // relative to the swap chain, independent of the host's screen origin.
    pub(in crate::video) fn cutout(self) -> Vec<RECT> {
        let Some(bar) = self.controls else {
            return Vec::new();
        };
        let r = self.radius.min(bar.width / 2).min(bar.height / 2);
        let mut rows = Vec::with_capacity((2 * r + 1) as usize);
        let mut add = |inset: i32, y: i32, h: i32| {
            if h > 0 && bar.width > 2 * inset {
                rows.push(RECT {
                    left: bar.x + inset,
                    top: bar.y + y,
                    right: bar.x + bar.width - inset,
                    bottom: bar.y + y + h,
                });
            }
        };
        add(0, r, bar.height - 2 * r);
        for y in 0..r {
            let dy = f64::from(r - y) - 0.5;
            let inset = r - (f64::from(r * r) - dy * dy).sqrt().round() as i32;
            add(inset, y, 1);
            add(inset, bar.height - y - 1, 1);
        }
        rows
    }
}
