//! A camera-selected framing expressed in unrotated sensor coordinates.
//! Renderers apply the rectangle after EXIF orientation, leaving payloads intact.

mod panasonic;
pub(super) use panasonic::Rw2Crop;

use crate::preview_aspect_matches;
use crate::types::{
    PixelDimensions, PreviewContentRect as Rect, PreviewDisplaySize, PreviewGeometry,
};

#[derive(Clone, Copy, Debug)]
pub(crate) struct RawCrop {
    active: Rect,
    crop: Rect,
    orientation: u8,
    sensor: Option<PixelDimensions>,
}

impl RawCrop {
    pub(crate) fn new(active: Rect, crop: Rect, orientation: u8) -> Option<Self> {
        if !(1..=8).contains(&orientation)
            || crop.width == 0
            || crop.height == 0
            || crop.x < active.x
            || crop.y < active.y
            || crop.x.checked_add(crop.width)? > active.x.checked_add(active.width)?
            || crop.y.checked_add(crop.height)? > active.y.checked_add(active.height)?
        {
            return None;
        }
        Some(Self {
            active,
            crop,
            orientation,
            sensor: None,
        })
    }

    pub(super) fn with_sensor(mut self, width: u32, height: u32) -> Option<Self> {
        if self.active.x + self.active.width > width || self.active.y + self.active.height > height
        {
            return None;
        }
        self.sensor = Some((width, height).into());
        Some(self)
    }

    pub(super) fn sensor_grid(self, (width, height): (u32, u32)) -> bool {
        let active = self.active;
        self.sensor == Some((width, height).into())
            || (active.x.checked_add(active.x + active.width) == Some(width)
                && active.y.checked_add(active.y + active.height) == Some(height))
    }

    // Swapping the axes is its own inverse. Pixel offsets are transformed
    // separately, after framing in sensor coordinates.
    fn swap_if_rotated(self, size: PixelDimensions) -> (u32, u32) {
        if self.orientation >= 5 {
            (size.height, size.width)
        } else {
            (size.width, size.height)
        }
    }

    pub(crate) fn geometry(
        self,
        display: PixelDimensions,
        developed: Option<PixelDimensions>,
    ) -> Option<PreviewGeometry> {
        self.geometry_with_frame(display, developed, |_| None)
    }

    fn geometry_with_frame(
        self,
        display: PixelDimensions,
        developed: Option<PixelDimensions>,
        verified_frame: impl FnOnce((u32, u32)) -> Option<Rect>,
    ) -> Option<PreviewGeometry> {
        let Self {
            active,
            crop,
            orientation,
            ..
        } = self;
        let unrotated = |size| self.swap_if_rotated(size);
        let (w, h) = unrotated(display);
        // Development may retain the complete sensor or just its symmetric
        // margins. Use the original canvas here, even if the requested artifact
        // is a thumbnail derived from an already developed full-resolution JPEG.
        let grid = developed
            .map(unrotated)
            .filter(|&size| preview_aspect_matches((w, h), size));
        let canvas = if let Some(frame) = grid.and_then(verified_frame) {
            frame
        } else if let Some((width, height)) = grid.filter(|&size| self.sensor_grid(size)) {
            Rect {
                x: 0,
                y: 0,
                width,
                height,
            }
        } else {
            // A camera JPEG usually covers the active area. Never crop a
            // second time or guess the framing of an unrelated aspect ratio.
            if active == crop
                || preview_aspect_matches((w, h), (crop.width, crop.height))
                || !preview_aspect_matches((w, h), (active.width, active.height))
            {
                return None;
            }
            active
        };
        // Round the boundaries independently to keep the far edge in bounds.
        let x = |value| scale(value - canvas.x, w, canvas.width);
        let y = |value| scale(value - canvas.y, h, canvas.height);
        let mut rect = Rect {
            x: x(crop.x),
            y: y(crop.y),
            width: x(crop.x + crop.width) - x(crop.x),
            height: y(crop.y + crop.height) - y(crop.y),
        };
        if rect.width == 0 || rect.height == 0 || (rect.width, rect.height) == (w, h) {
            return None;
        }
        let mut display_size = PreviewDisplaySize {
            width: crop.width,
            height: crop.height,
        };
        if matches!(orientation, 2 | 3 | 7 | 8) {
            rect.x = w - rect.x - rect.width;
        }
        if matches!(orientation, 3 | 4 | 6 | 7) {
            rect.y = h - rect.y - rect.height;
        }
        if orientation >= 5 {
            std::mem::swap(&mut rect.x, &mut rect.y);
            std::mem::swap(&mut rect.width, &mut rect.height);
            std::mem::swap(&mut display_size.width, &mut display_size.height);
        }
        Some(PreviewGeometry {
            display_size,
            content_rect: rect,
        })
    }
}

fn scale(value: u32, size: u32, reference: u32) -> u32 {
    ((u64::from(value) * u64::from(size) + u64::from(reference) / 2) / u64::from(reference)) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: u32, y: u32, width: u32, height: u32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn framing_follows_all_upright_transforms_and_asymmetric_offsets() {
        let active = rect(8, 8, 120, 80);
        let crop = rect(28, 18, 30, 40);
        for (orientation, expected) in [
            (1, rect(10, 5, 15, 20)),
            (2, rect(35, 5, 15, 20)),
            (3, rect(35, 15, 15, 20)),
            (4, rect(10, 15, 15, 20)),
            (5, rect(5, 10, 20, 15)),
            (6, rect(15, 10, 20, 15)),
            (7, rect(15, 35, 20, 15)),
            (8, rect(5, 35, 20, 15)),
        ] {
            let canvas = if orientation > 4 { (40, 60) } else { (60, 40) };
            let view = RawCrop::new(active, crop, orientation)
                .unwrap()
                .geometry(canvas.into(), None)
                .unwrap();
            assert_eq!(view.content_rect, expected);
            assert_eq!(
                (view.display_size.width, view.display_size.height),
                (2 * expected.width, 2 * expected.height)
            );
        }
    }

    #[test]
    fn invalid_unknown_and_already_framed_views_are_left_alone() {
        let active = rect(8, 8, 6000, 4000);
        for crop in [
            rect(1, 8, 4000, 4000),
            rect(8, 8, 0, 500),
            rect(8, 8, u32::MAX, 1),
            rect(8, 8, 6000, 4001),
        ] {
            assert!(RawCrop::new(active, crop, 1).is_none());
        }
        let selected = rect(1008, 8, 4000, 4000);
        assert!(RawCrop::new(active, selected, 0).is_none());
        let crop = RawCrop::new(active, selected, 1).unwrap();
        for size in [(4000, 4000), (512, 511), (320, 240), (0, 0)] {
            assert_eq!(crop.geometry(size.into(), None), None);
        }
        let large = rect(u32::MAX - 8, 0, 8, 4);
        assert_eq!(
            RawCrop::new(large, large, 2)
                .unwrap()
                .geometry((3, 4).into(), Some((3, 4).into())),
            None
        );
    }

    #[test]
    fn development_can_include_the_whole_raw_sensor_or_symmetric_margins() {
        let active = rect(12, 8, 5184, 3888);
        let frame = RawCrop::new(active, active, 1)
            .unwrap()
            .with_sensor(5280, 3904)
            .unwrap();
        for size in [(5280, 3904), (5208, 3904)] {
            assert_eq!(
                frame
                    .geometry(size.into(), Some(size.into()))
                    .unwrap()
                    .content_rect,
                active
            );
        }
        let thumbnail = frame
            .geometry((512, 379).into(), Some((5280, 3904).into()))
            .unwrap();
        assert_eq!(thumbnail.content_rect, rect(1, 1, 503, 377));
        assert_eq!(frame.geometry((1920, 1440).into(), None), None);
    }
}
