//! Recognize the native sampling grid of Panasonic RAW developers. The
//! image may include the full active area or only the selected frame.

use super::{PixelDimensions, RawCrop, Rect};

impl RawCrop {
    // With lens correction disabled, registration against the unpacked
    // green samples places Apple's raster at the tagged top left on these
    // grids. Only the right and bottom edges retain extra sensor pixels.
    pub(super) fn rw2_extended_frame(self, (width, height): (u32, u32)) -> Option<Rect> {
        let sensor = self.sensor?;
        let active = self.active;
        let bounds = (active.x, active.y, active.width, active.height);
        let raster = match ((sensor.width, sensor.height), bounds) {
            ((4104, 2272), (12, 8, 4016, 2256)) => (4020, 2258), // GH5S 16:9
            ((5264, 3912), (18, 12, 5184, 3888)) => (5202, 3900), // G9 SH2
            _ => return None,
        };
        (self.crop == active && (width, height) == raster).then_some(Rect {
            width,
            height,
            ..active
        })
    }

    pub(crate) fn rw2_native_output(
        self,
        canvas: PixelDimensions,
        output: PixelDimensions,
    ) -> Option<PixelDimensions> {
        let extended = self
            .rw2_extended_frame(self.swap_if_rotated(output))
            .is_some();
        if let Some(exact) = self.native_area(canvas) {
            return (exact == output || extended).then_some(output);
        }
        let sensor = self.sensor?;
        let a = self.active;
        let c = self.crop;
        let oriented =
            |width, height| PixelDimensions::from(self.swap_if_rotated((width, height).into()));

        // LibRaw tiff.cpp combines SensorLeftBorder + SensorRightBorder.
        // identify.cpp adds twelve lines to the bottom, bounded by the
        // sensor. A narrow extra strip on the right is outside this grid.
        let width = a.width.checked_add(a.x.checked_mul(2)?)?;
        let height = sensor.height.min((a.y + a.height).saturating_add(12));
        if canvas != oriented(width, height)
            || sensor.width.checked_sub(width)? > 256
            || a.height.checked_add(a.y.checked_mul(2)?)? != sensor.height
            || !(1..=width / 200).contains(&a.x)
            || !(1..=height / 200).contains(&a.y)
        {
            return None;
        }

        // An aspect selection spans one active edge. Some square modes
        // round the short edge down by less than one 32-pixel block.
        let square = c.width == c.height && a.width.min(a.height) - c.width < 32;
        if (c.width != a.width && c.height != a.height && !square)
            || (c.x - a.x).checked_mul(2)? != a.width - c.width
            || (c.y - a.y).checked_mul(2)? != a.height - c.height
        {
            return None;
        }

        // A developer can keep a partial margin or the entire right strip.
        // Bind geometry to those actual pixels, not the LibRaw grid.
        if output == oriented(sensor.width, sensor.height) || extended {
            return Some(output);
        }

        // Geometry maps the active frame to the camera crop. A developer
        // already at that crop must not be cropped again. Never scale.
        (output == oriented(a.width, a.height) || output == oriented(c.width, c.height))
            .then_some(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDE: Rect = Rect {
        x: 12,
        y: 8,
        width: 4016,
        height: 2256,
    };

    const BURST: Rect = Rect {
        x: 18,
        y: 12,
        width: 5184,
        height: 3888,
    };

    #[test]
    fn extended_raster_keeps_the_tagged_origin_through_every_orientation() {
        for (active, sensor, grid, raster, right, bottom) in [
            (WIDE, (4104, 2272), (4040, 2272), (4020, 2258), 4, 2),
            (BURST, (5264, 3912), (5220, 3912), (5202, 3900), 18, 12),
        ] {
            for (exif, x, y) in [
                (1, 0, 0),
                (2, right, 0),
                (3, right, bottom),
                (4, 0, bottom),
                (5, 0, 0),
                (6, bottom, 0),
                (7, bottom, right),
                (8, 0, right),
            ] {
                let crop = RawCrop::new(active, active, exif)
                    .unwrap()
                    .with_sensor(sensor.0, sensor.1)
                    .unwrap();
                let oriented = |(w, h)| -> PixelDimensions {
                    if exif >= 5 {
                        (h, w).into()
                    } else {
                        (w, h).into()
                    }
                };
                let canvas = oriented(grid);
                let output = oriented(raster);
                let camera = oriented((active.width, active.height));
                let source = crop.rw2_native_output(canvas, output);
                assert_eq!(source, Some(output));
                let view = crop.geometry(output, source).unwrap();
                assert_eq!(
                    view.content_rect,
                    Rect {
                        x,
                        y,
                        width: camera.width,
                        height: camera.height,
                    }
                );
                assert_eq!(
                    (view.display_size.width, view.display_size.height),
                    (camera.width, camera.height)
                );
                assert_eq!(crop.geometry(output, None), None);
                assert_eq!(crop.geometry(camera, Some(camera)), None);
                assert_eq!(crop.rw2_native_output(canvas, camera), Some(camera));
                assert_eq!(
                    crop.rw2_native_output(oriented((grid.1, grid.0)), output),
                    None
                );
            }
        }
    }

    #[test]
    fn extended_raster_needs_the_exact_sensor_borders_and_both_grids() {
        for (active, sensor, (gw, gh), (w, h)) in [
            (WIDE, (4104, 2272), (4040, 2272), (4020, 2258)),
            (BURST, (5264, 3912), (5220, 3912), (5202, 3900)),
        ] {
            let grid = (gw, gh).into();
            let output = (w, h).into();
            let frame = |a, c| {
                RawCrop::new(a, c, 1)
                    .unwrap()
                    .with_sensor(sensor.0, sensor.1)
                    .unwrap()
            };
            let area = frame(active, active);
            for wrong in [
                (gw - 1, gh),
                (gw, gh - 1),
                (gw + 1, gh),
                (gw, gh + 1),
                sensor,
            ] {
                assert_eq!(area.rw2_native_output(wrong.into(), output), None);
            }
            for wrong in [(w - 1, h), (w, h - 1), (w + 1, h), (w, h + 1), (1920, 1080)] {
                assert_eq!(area.rw2_native_output(grid, wrong.into()), None);
                assert_eq!(area.geometry(wrong.into(), Some(wrong.into())), None);
            }
            let shifted = Rect {
                x: active.x - 1,
                ..active
            };
            let other = Rect {
                width: active.width - 1,
                ..active
            };
            for mismatch in [
                area.with_sensor(sensor.0 + 1, sensor.1).unwrap(),
                area.with_sensor(sensor.0, sensor.1 + 1).unwrap(),
                frame(shifted, shifted),
                frame(active, other),
            ] {
                assert_eq!(mismatch.rw2_native_output(grid, output), None);
                assert_eq!(mismatch.geometry(output, Some(output)), None);
            }
        }
    }

    #[test]
    fn both_native_grids_match_exactly_before_and_after_orientation() {
        let active = Rect {
            x: 8,
            y: 8,
            width: 5184,
            height: 3888,
        };
        let selected = Rect {
            x: 8,
            y: 492,
            width: 5184,
            height: 2920,
        };
        for exif in 1..=8 {
            let oriented = |w, h| -> PixelDimensions {
                if exif >= 5 {
                    (h, w).into()
                } else {
                    (w, h).into()
                }
            };
            let crop = RawCrop::new(active, selected, exif)
                .unwrap()
                .with_sensor(5264, 3904)
                .unwrap();
            let grid = oriented(5200, 3904);
            let full = oriented(5184, 3888);
            let camera = oriented(5184, 2920);
            for output in [full, camera] {
                assert_eq!(crop.rw2_native_output(grid, output), Some(output));
                assert_eq!(crop.rw2_native_output(oriented(5199, 3904), output), None);
                assert_eq!(crop.rw2_native_output(oriented(5200, 3903), output), None);
            }
            assert_eq!(crop.geometry(camera, Some(camera)), None);
            let frame = crop.geometry(full, Some(full)).unwrap().content_rect;
            assert_eq!((frame.width, frame.height), (camera.width, camera.height));
            for smaller in [
                oriented(5183, 2920),
                oriented(5184, 2919),
                oriented(1920, 1080),
                oriented(5184, 3887),
            ] {
                assert_eq!(crop.rw2_native_output(grid, smaller), None);
            }
        }
    }

    #[test]
    fn full_sensor_with_right_strip_uses_the_original_sensor_coordinates() {
        let active = Rect {
            x: 12,
            y: 8,
            width: 5184,
            height: 3888,
        };
        let area = RawCrop::new(active, active, 1)
            .unwrap()
            .with_sensor(5280, 3904)
            .unwrap();
        let grid = (5208, 3904).into();
        let sensor = (5280, 3904).into();
        let source = area.rw2_native_output(grid, sensor);
        assert_eq!(source, Some(sensor));
        assert_eq!(area.geometry(sensor, source).unwrap().content_rect, active);
        assert_eq!(area.rw2_native_output(grid, (5279, 3904).into()), None);
        assert_eq!(area.rw2_native_output((5207, 3904).into(), sensor), None);
    }

    #[test]
    fn square_alignment_requires_centered_coordinates_and_a_matching_sensor() {
        let active = Rect {
            x: 8,
            y: 8,
            width: 4896,
            height: 3672,
        };
        let frame = |x, y, side, height| {
            RawCrop::new(
                active,
                Rect {
                    x,
                    y,
                    width: side,
                    height: side,
                },
                1,
            )?
            .with_sensor(5040, height)?
            .rw2_native_output((4912, 3688).into(), (side, side).into())
        };
        assert_eq!(frame(624, 12, 3664, 3688), Some((3664, 3664).into()));
        assert_eq!(frame(625, 12, 3664, 3688), None);
        assert_eq!(frame(624, 11, 3664, 3688), None);
        assert_eq!(frame(624, 12, 3664, 3689), None);
        assert_eq!(frame(1432, 820, 2048, 3688), None);
    }
}
