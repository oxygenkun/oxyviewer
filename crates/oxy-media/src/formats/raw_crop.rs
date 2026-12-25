//! A camera-selected framing expressed in unrotated sensor coordinates.
//! Renderers apply the rectangle after EXIF orientation, leaving payloads intact.

mod panasonic;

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

    // High-resolution RW2: LibRaw's Panasonic margin table removes eight
    // pixels per side while IFD0 excludes four. Only recognize this grid
    // when both axes and a centered, full-span aspect crop corroborate it.
    fn inset_grid(self, (width, height): (u32, u32)) -> bool {
        let Some(sensor) = self.sensor else {
            return false;
        };
        let a = self.active;
        let c = self.crop;
        let axis = |total: u32, extent: u32, decoded: u32, start: u32, length: u32| {
            total.checked_sub(8) == Some(extent)
                && total.checked_sub(16) == Some(decoded)
                && start.checked_mul(2) == Some(total - length)
        };
        a.x == 4
            && a.y == 4
            && (c.width == a.width || c.height == a.height)
            && axis(sensor.width, a.width, width, c.x, c.width)
            && axis(sensor.height, a.height, height, c.y, c.height)
    }

    // RW2 can include a separate strip to the right of the imaging area.
    // LibRaw tiff.cpp adds left + right borders, then identify.cpp adds up
    // to twelve rows and applies the G9 high-resolution width adjustment.
    // Match the entire developer grid and both IFD0 rectangles. A change of
    // aspect or an unexplained margin cannot qualify reduced native detail.
    fn padded_grid(self, (width, height): (u32, u32)) -> bool {
        let Some(sensor) = self.sensor else {
            return false;
        };
        let a = self.active;
        let right = a.x + a.width;
        let bottom = a.y + a.height;
        let adjustment = if (sensor.width, sensor.height) == (10480, 7794) {
            2
        } else {
            0
        };
        self.crop == a
            && (1..=width / 200).contains(&a.x)
            && (1..=height / 200).contains(&a.y)
            && width >= right
            && width < sensor.width
            && sensor.width - width <= sensor.width / 100
            && a.x
                .checked_add(right)
                .and_then(|w| w.checked_sub(adjustment))
                == Some(width)
            && height == sensor.height
            && bottom.saturating_add(12) >= height
    }

    /// The platform may return the exact tagged frame instead of the
    /// uncropped canvas measured by LibRaw. No tolerance for reduced output.
    pub(crate) fn native_area(self, canvas: PixelDimensions) -> Option<PixelDimensions> {
        let sensor = self.sensor?;
        let oriented = |size| PixelDimensions::from(self.swap_if_rotated(size));
        let grid = oriented(canvas);
        if self.inset_grid((grid.width, grid.height)) || self.padded_grid((grid.width, grid.height))
        {
            return Some(oriented((self.crop.width, self.crop.height).into()));
        }
        let active = self.active;
        let fits = |extent: u32, margin: u32, total: u32| {
            margin <= total / 200 && extent.checked_add(2 * margin) == Some(total)
        };
        (canvas == oriented(sensor)
            && active == self.crop
            && fits(active.width, active.x, sensor.width)
            && fits(active.height, active.y, sensor.height))
        .then(|| oriented((active.width, active.height).into()))
    }

    pub(crate) fn geometry(
        self,
        display: PixelDimensions,
        developed: Option<PixelDimensions>,
    ) -> Option<PreviewGeometry> {
        let Self {
            active,
            crop,
            orientation,
            ..
        } = self;
        let unrotated = |size| self.swap_if_rotated(size);
        let (w, h) = unrotated(display);
        // A narrower decoder grid has already lost border pixels. Inscribe
        // the centered aspect in the remaining pixels rather than scaling
        // each sensor axis independently (which distorts a square).
        if active != crop && developed == Some(display) && self.inset_grid((w, h)) {
            let (width, height) =
                if u64::from(w) * u64::from(crop.height) <= u64::from(h) * u64::from(crop.width) {
                    (w, scale(crop.height, w, crop.width))
                } else {
                    (scale(crop.width, h, crop.height), h)
                };
            if width == 0 || height == 0 {
                return None;
            }
            let (width, height) = unrotated((width, height).into());
            let (cw, ch) = unrotated((crop.width, crop.height).into());
            return Some(PreviewGeometry {
                display_size: PreviewDisplaySize {
                    width: cw,
                    height: ch,
                },
                content_rect: Rect {
                    x: (display.width - width) / 2,
                    y: (display.height - height) / 2,
                    width,
                    height,
                },
            });
        }
        // Development may retain the complete sensor or just its symmetric
        // margins. Use the original canvas here, even if the requested artifact
        // is a thumbnail derived from an already developed full-resolution JPEG.
        let grid = developed
            .map(unrotated)
            .filter(|&size| preview_aspect_matches((w, h), size));
        let canvas = if let Some(frame) = grid.and_then(|size| self.rw2_extended_frame(size)) {
            frame
        } else if let Some((width, height)) =
            grid.filter(|&size| self.sensor_grid(size) || self.padded_grid(size))
        {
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

    #[test]
    fn high_resolution_crops_keep_native_pixels_on_both_decoder_grids() {
        let active = rect(4, 4, 11552, 8672);
        let square = rect(1444, 4, 8672, 8672);
        for (orientation, grid, expected) in [
            (1, (11544, 8664), rect(1440, 0, 8664, 8664)),
            (6, (8664, 11544), rect(0, 1440, 8664, 8664)),
        ] {
            let crop = RawCrop::new(active, square, orientation)
                .unwrap()
                .with_sensor(11560, 8680)
                .unwrap();
            let native = (8672, 8672).into();
            let grid = grid.into();
            assert_eq!(crop.native_area(grid), Some(native));
            assert_eq!(crop.geometry(native, Some(native)), None);
            let view = crop.geometry(grid, Some(grid)).unwrap();
            assert_eq!(view.content_rect, expected);
            assert_eq!(view.display_size.width, view.display_size.height);
        }
        let frame = |selected| {
            RawCrop::new(active, selected, 1)
                .unwrap()
                .with_sensor(11560, 8680)
                .unwrap()
        };
        let grid = (11544, 8664).into();
        assert_eq!(frame(active).native_area(grid), Some((11552, 8672).into()));
        assert_eq!(frame(active).geometry(grid, Some(grid)), None);
        assert_eq!(frame(square).native_area((11543, 8664).into()), None);
        assert_eq!(frame(square).native_area((11544, 8663).into()), None);
        assert_eq!(frame(rect(1443, 4, 8672, 8672)).native_area(grid), None);
        assert_eq!(frame(rect(4820, 3800, 1920, 1080)).native_area(grid), None);
    }

    #[test]
    fn padded_rw2_grids_require_both_sensor_borders_and_the_complete_camera_frame() {
        for (sensor, grid, active) in [
            ((10480, 7794), (10402, 7794), rect(18, 10, 10368, 7776)),
            ((12096, 8018), (12032, 8018), rect(16, 8, 12000, 8000)),
            ((6072, 4016), (6024, 4016), rect(12, 8, 6000, 4000)),
        ] {
            let frame = |crop, orientation| {
                RawCrop::new(active, crop, orientation)
                    .unwrap()
                    .with_sensor(sensor.0, sensor.1)
                    .unwrap()
            };
            let area = frame(active, 1);
            let output = (active.width, active.height).into();
            assert_eq!(area.native_area(grid.into()), Some(output));
            assert_eq!(
                area.geometry(grid.into(), Some(grid.into()))
                    .unwrap()
                    .content_rect,
                active
            );
            assert_eq!(area.geometry(output, Some(output)), None);
            assert_eq!(
                frame(active, 8).native_area((grid.1, grid.0).into()),
                Some((active.height, active.width).into())
            );
            assert_eq!(area.native_area((grid.0 - 1, grid.1).into()), None);
            assert_eq!(area.native_area((grid.0, grid.1 - 1).into()), None);
            assert_eq!(
                frame(
                    Rect {
                        width: active.width - 1,
                        ..active
                    },
                    1
                )
                .native_area(grid.into()),
                None
            );
        }
    }

    #[test]
    fn native_area_requires_the_whole_oriented_sensor_minus_only_its_borders() {
        let active = rect(4, 4, 16288, 10848);
        let canvas = (16296, 10856).into();
        let area = |active, crop, orientation, canvas| {
            RawCrop::new(active, crop, orientation)?
                .with_sensor(16296, 10856)?
                .native_area(canvas)
        };
        assert_eq!(area(active, active, 1, canvas), Some((16288, 10848).into()));
        assert_eq!(
            area(active, active, 8, (10856, 16296).into()),
            Some((10848, 16288).into())
        );
        assert_eq!(area(active, active, 8, canvas), None);
        let square = rect(2724, 4, 10848, 10848);
        assert_eq!(area(active, square, 1, canvas), None);
        assert_eq!(area(square, square, 1, canvas), None);
        let asymmetric = rect(4, 4, 16287, 10848);
        assert_eq!(area(asymmetric, asymmetric, 1, canvas), None);
    }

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
