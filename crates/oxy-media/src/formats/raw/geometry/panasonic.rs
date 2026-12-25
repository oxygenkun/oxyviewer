//! Recognize the native sampling grid of Panasonic RAW developers. The
//! image may include the full active area or only the selected frame.

use super::{PixelDimensions, PreviewDisplaySize, PreviewGeometry, RawCrop, Rect, scale};

/// Constructed only after the RW2 directory and its sensor bounds are verified.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Rw2Crop(RawCrop);

impl Rw2Crop {
    pub(crate) fn new(
        active: Rect,
        crop: Rect,
        orientation: u8,
        width: u32,
        height: u32,
    ) -> Option<Self> {
        RawCrop::new(active, crop, orientation)?
            .with_sensor(width, height)
            .map(Self)
    }

    pub(crate) fn geometry(
        self,
        display: PixelDimensions,
        developed: Option<PixelDimensions>,
    ) -> Option<PreviewGeometry> {
        let RawCrop { active, crop, .. } = self.0;
        let unrotated = |size| self.0.swap_if_rotated(size);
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
        self.0.geometry_with_frame(display, developed, |size| {
            self.extended_frame(size).or_else(|| {
                self.padded_grid(size).then_some(Rect {
                    x: 0,
                    y: 0,
                    width: size.0,
                    height: size.1,
                })
            })
        })
    }

    // High-resolution RW2: LibRaw's Panasonic margin table removes eight
    // pixels per side while IFD0 excludes four. Only recognize this grid
    // when both axes and a centered, full-span aspect crop corroborate it.
    fn inset_grid(self, (width, height): (u32, u32)) -> bool {
        let Some(sensor) = self.0.sensor else {
            return false;
        };
        let a = self.0.active;
        let c = self.0.crop;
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
        let Some(sensor) = self.0.sensor else {
            return false;
        };
        let a = self.0.active;
        let right = a.x + a.width;
        let bottom = a.y + a.height;
        let adjustment = if (sensor.width, sensor.height) == (10480, 7794) {
            2
        } else {
            0
        };
        self.0.crop == a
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
    fn native_area(self, canvas: PixelDimensions) -> Option<PixelDimensions> {
        let sensor = self.0.sensor?;
        let oriented = |size| PixelDimensions::from(self.0.swap_if_rotated(size));
        let grid = oriented(canvas);
        if self.inset_grid((grid.width, grid.height)) || self.padded_grid((grid.width, grid.height))
        {
            return Some(oriented((self.0.crop.width, self.0.crop.height).into()));
        }
        let active = self.0.active;
        let fits = |extent: u32, margin: u32, total: u32| {
            margin <= total / 200 && extent.checked_add(2 * margin) == Some(total)
        };
        (canvas == oriented(sensor)
            && active == self.0.crop
            && fits(active.width, active.x, sensor.width)
            && fits(active.height, active.y, sensor.height))
        .then(|| oriented((active.width, active.height).into()))
    }

    // With lens correction disabled, registration against the unpacked
    // green samples places Apple's raster at the tagged top left on these
    // grids. Only the right and bottom edges retain extra sensor pixels.
    fn extended_frame(self, (width, height): (u32, u32)) -> Option<Rect> {
        let sensor = self.0.sensor?;
        let active = self.0.active;
        let bounds = (active.x, active.y, active.width, active.height);
        let raster = match ((sensor.width, sensor.height), bounds) {
            ((4104, 2272), (12, 8, 4016, 2256)) => (4020, 2258), // GH5S 16:9
            ((5264, 3912), (18, 12, 5184, 3888)) => (5202, 3900), // G9 SH2
            _ => return None,
        };
        (self.0.crop == active && (width, height) == raster).then_some(Rect {
            width,
            height,
            ..active
        })
    }

    pub(crate) fn native_output(
        self,
        canvas: PixelDimensions,
        output: PixelDimensions,
    ) -> Option<PixelDimensions> {
        let extended = self
            .extended_frame(self.0.swap_if_rotated(output))
            .is_some();
        if let Some(exact) = self.native_area(canvas) {
            return (exact == output || extended).then_some(output);
        }
        let sensor = self.0.sensor?;
        let a = self.0.active;
        let c = self.0.crop;
        let oriented =
            |width, height| PixelDimensions::from(self.0.swap_if_rotated((width, height).into()));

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

    #[test]
    fn high_resolution_crops_keep_native_pixels_on_both_decoder_grids() {
        let active = rect(4, 4, 11552, 8672);
        let square = rect(1444, 4, 8672, 8672);
        for (orientation, grid, expected) in [
            (1, (11544, 8664), rect(1440, 0, 8664, 8664)),
            (6, (8664, 11544), rect(0, 1440, 8664, 8664)),
        ] {
            let crop = Rw2Crop::new(active, square, orientation, 11560, 8680).unwrap();
            let native = (8672, 8672).into();
            let grid = grid.into();
            assert_eq!(crop.native_area(grid), Some(native));
            assert_eq!(crop.geometry(native, Some(native)), None);
            let view = crop.geometry(grid, Some(grid)).unwrap();
            assert_eq!(view.content_rect, expected);
            assert_eq!(view.display_size.width, view.display_size.height);
        }
        let frame = |selected| Rw2Crop::new(active, selected, 1, 11560, 8680).unwrap();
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
                Rw2Crop::new(active, crop, orientation, sensor.0, sensor.1).unwrap()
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
            Rw2Crop::new(active, crop, orientation, 16296, 10856)?.native_area(canvas)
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
                let crop = Rw2Crop::new(active, active, exif, sensor.0, sensor.1).unwrap();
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
                let source = crop.native_output(canvas, output);
                assert_eq!(source, Some(output));
                // An identical grid on another RAW must not acquire Panasonic margins.
                assert_eq!(crop.0.geometry(output, source), None);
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
                assert_eq!(crop.native_output(canvas, camera), Some(camera));
                assert_eq!(crop.native_output(oriented((grid.1, grid.0)), output), None);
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
            let frame = |a, c| Rw2Crop::new(a, c, 1, sensor.0, sensor.1).unwrap();
            let area = frame(active, active);
            for wrong in [
                (gw - 1, gh),
                (gw, gh - 1),
                (gw + 1, gh),
                (gw, gh + 1),
                sensor,
            ] {
                assert_eq!(area.native_output(wrong.into(), output), None);
            }
            for wrong in [(w - 1, h), (w, h - 1), (w + 1, h), (w, h + 1), (1920, 1080)] {
                assert_eq!(area.native_output(grid, wrong.into()), None);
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
                Rw2Crop::new(active, active, 1, sensor.0 + 1, sensor.1).unwrap(),
                Rw2Crop::new(active, active, 1, sensor.0, sensor.1 + 1).unwrap(),
                frame(shifted, shifted),
                frame(active, other),
            ] {
                assert_eq!(mismatch.native_output(grid, output), None);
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
            let crop = Rw2Crop::new(active, selected, exif, 5264, 3904).unwrap();
            let grid = oriented(5200, 3904);
            let full = oriented(5184, 3888);
            let camera = oriented(5184, 2920);
            for output in [full, camera] {
                assert_eq!(crop.native_output(grid, output), Some(output));
                assert_eq!(crop.native_output(oriented(5199, 3904), output), None);
                assert_eq!(crop.native_output(oriented(5200, 3903), output), None);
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
                assert_eq!(crop.native_output(grid, smaller), None);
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
        let area = Rw2Crop::new(active, active, 1, 5280, 3904).unwrap();
        let grid = (5208, 3904).into();
        let sensor = (5280, 3904).into();
        let source = area.native_output(grid, sensor);
        assert_eq!(source, Some(sensor));
        assert_eq!(area.geometry(sensor, source).unwrap().content_rect, active);
        assert_eq!(area.native_output(grid, (5279, 3904).into()), None);
        assert_eq!(area.native_output((5207, 3904).into(), sensor), None);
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
            Rw2Crop::new(
                active,
                Rect {
                    x,
                    y,
                    width: side,
                    height: side,
                },
                1,
                5040,
                height,
            )?
            .native_output((4912, 3688).into(), (side, side).into())
        };
        assert_eq!(frame(624, 12, 3664, 3688), Some((3664, 3664).into()));
        assert_eq!(frame(625, 12, 3664, 3688), None);
        assert_eq!(frame(624, 11, 3664, 3688), None);
        assert_eq!(frame(624, 12, 3664, 3689), None);
        assert_eq!(frame(1432, 820, 2048, 3688), None);
    }
}
