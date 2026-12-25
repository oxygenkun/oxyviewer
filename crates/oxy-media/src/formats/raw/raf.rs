//! Verify native detail against both the camera crop and the pinned
//! developer's independently measured canvas.

use super::RawCrop;
use crate::types::{PixelDimensions, PreviewContentRect};
use oxy_metadata_parser::raf::{self, Frame, Layout};

pub(crate) fn native_area(data: &[u8], canvas: PixelDimensions) -> Option<PixelDimensions> {
    verified(raf::native_frame(data)?, canvas)
}

pub(crate) fn may_retain_margins(developed: PixelDimensions) -> bool {
    matches!(
        (developed.width, developed.height),
        (6032, 4028) | (4028, 6032)
    )
}

pub(crate) fn crop(data: &[u8], developed: PixelDimensions) -> Option<RawCrop> {
    if !may_retain_margins(developed) {
        return None;
    }
    compressed_crop(raf::frame(data)?, developed)
}

fn compressed_crop(frame: Frame<'_>, developed: PixelDimensions) -> Option<RawCrop> {
    if frame.sensor != (6048, 4038) {
        return None;
    }
    verified(frame, developed)?;
    // LibRaw identify.cpp uses the 6032×4032 area with a two-row top
    // margin. utils/open.cpp rounds that origin up to the X-Trans period
    // of six, leaving 4028 rows. The inset tags remain sensor-relative.
    let area = PreviewContentRect {
        x: frame.origin.0,
        y: frame.origin.1.checked_sub(6)?,
        width: frame.crop.0,
        height: frame.crop.1,
    };
    RawCrop::new(area, area, frame.orientation.try_into().ok()?)?.with_sensor(6032, 4028)
}

fn verified(frame: Frame<'_>, canvas: PixelDimensions) -> Option<PixelDimensions> {
    // LibRaw identify.cpp selects a different development grid for each
    // sensor layout. Keep the raw origin in the match: an identical crop
    // size shifted on the sensor is not proof of the same field of view.
    let geometry = (frame.sensor, frame.origin, frame.crop);
    let grid = if frame.layout == Layout::XTrans && frame.model.starts_with('X') {
        match geometry {
            // Unpacked and compressed layouts of the 24 MP sensor.
            ((6160, 4032), (16, 16), (6000, 4000)) => (6032, 4032),
            ((6048, 4038), (16, 21), (6000, 4000)) => (6032, 4028),
            ((6384, 4182), (6, 13), (6240, 4160)) => (6246, 4170),
            ((6336, 4188), (12, 13), (6240, 4160)) => (6264, 4176),
            // The pinned developer uses a narrower grid for X-S20.
            ((6336, 4182), (6, 13), (6240, 4160)) if frame.model == "X-S20" => (6252, 4176),
            ((6336, 4182), (6, 13), (6240, 4160)) => (6264, 4176),
            // Sports finder mode uses a separate sensor window.
            ((6336, 3348), (630, 9), (4992, 3328)) => (5004, 3348),
            ((7872, 5196), (12, 21), (7728, 5152)) => (7752, 5178),
            _ => return None,
        }
    } else if let Layout::PackedBayer { bits } = frame.layout {
        // LibRaw retains the entire packed strip. Both resolutions
        // have eight columns and seven rows of tagged margin per side.
        match (bits, geometry) {
            (14, ((6016, 4014), (8, 7), (6000, 4000)))
            | (12, ((4912, 3278), (8, 7), (4896, 3264)))
                if frame.model.starts_with('X') =>
            {
                frame.sensor
            }
            _ => return None,
        }
    } else if frame.layout == Layout::Standard && frame.model.starts_with("GFX") {
        match geometry {
            // Full 4:3 layouts only. 35 mm crop modes have other origins.
            ((9216 | 8472, 6210), (12, 8), (8256, 6192)) => (8280, 6208),
            ((11808, 8754), (8, 7), (11648, 8736)) => (11662, 8746),
            _ => return None,
        }
    } else {
        return None;
    };
    let oriented = |(w, h)| match frame.orientation {
        1..=4 => Some(PixelDimensions::from((w, h))),
        5..=8 => Some(PixelDimensions::from((h, w))),
        _ => None,
    };
    if canvas != oriented(grid)? {
        return None;
    }
    oriented(frame.crop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compressed_frame_offsets_follow_the_six_row_libraw_origin() {
        for (orientation, x, y) in [
            (1, 16, 15),
            (2, 16, 15),
            (3, 16, 13),
            (4, 16, 13),
            (5, 15, 16),
            (6, 13, 16),
            (7, 13, 16),
            (8, 15, 16),
        ] {
            let frame = Frame {
                model: "X-E3",
                layout: Layout::XTrans,
                sensor: (6048, 4038),
                origin: (16, 21),
                crop: (6000, 4000),
                orientation,
            };
            let (grid, target) = if orientation >= 5 {
                ((4028, 6032), (4000, 6000))
            } else {
                ((6032, 4028), (6000, 4000))
            };
            assert!(may_retain_margins(grid.into()));
            assert!(!may_retain_margins(target.into()));
            let area = compressed_crop(frame, grid.into()).unwrap();
            let view = area.geometry(grid.into(), Some(grid.into())).unwrap();
            assert_eq!(
                view.content_rect,
                PreviewContentRect {
                    x,
                    y,
                    width: target.0,
                    height: target.1
                }
            );
            assert_eq!((view.display_size.width, view.display_size.height), target);
            assert_eq!(area.geometry(grid.into(), None), None);
            for wrong in [target, (grid.1, grid.0), (grid.0, grid.1 - 1), (1920, 1280)] {
                assert!(compressed_crop(frame, wrong.into()).is_none());
            }
            assert!(
                compressed_crop(
                    Frame {
                        origin: (16, 20),
                        ..frame
                    },
                    grid.into()
                )
                .is_none()
            );
        }
    }

    #[test]
    fn packed_bayer_requires_full_oriented_strip_and_exact_tagged_margins() {
        for (model, bits, sensor, crop) in [
            ("X-A20", 12, (4912, 3278), (4896, 3264)),
            ("X-T100", 14, (6016, 4014), (6000, 4000)),
        ] {
            let frame = Frame {
                model,
                layout: Layout::PackedBayer { bits },
                sensor,
                origin: (8, 7),
                crop,
                orientation: 1,
            };
            let grid = sensor.into();
            assert_eq!(verified(frame, grid), Some(crop.into()));
            let rotated = Frame {
                orientation: 6,
                ..frame
            };
            assert_eq!(
                verified(rotated, (sensor.1, sensor.0).into()),
                Some((crop.1, crop.0).into())
            );
            assert_eq!(verified(rotated, grid), None);
            for wrong in [
                (sensor.0 - 1, sensor.1),
                (sensor.0, sensor.1 - 1),
                (1920, 1280),
            ] {
                assert_eq!(verified(frame, wrong.into()), None);
            }
            for other in [
                Frame {
                    layout: Layout::XTrans,
                    ..frame
                },
                Frame {
                    layout: Layout::Standard,
                    ..frame
                },
                Frame {
                    layout: Layout::PackedBayer {
                        bits: if bits == 12 { 14 } else { 12 },
                    },
                    ..frame
                },
                Frame {
                    origin: (8, 6),
                    ..frame
                },
                Frame {
                    crop: (1920, 1280),
                    ..frame
                },
            ] {
                assert_eq!(verified(other, grid), None);
            }
        }
    }

    #[test]
    fn x_trans_checks_camera_window_and_grid_in_display_coordinates() {
        let frame = Frame {
            model: "X-E4",
            layout: Layout::XTrans,
            sensor: (6384, 4182),
            origin: (6, 13),
            crop: (6240, 4160),
            orientation: 1,
        };
        let grid = (6246, 4170).into();
        assert_eq!(verified(frame, grid), Some((6240, 4160).into()));
        for other in [
            Frame {
                layout: Layout::Standard,
                ..frame
            },
            Frame {
                model: "GFX 50S",
                ..frame
            },
            Frame {
                sensor: (6384, 4181),
                ..frame
            },
            Frame {
                origin: (6, 12),
                ..frame
            },
            Frame {
                crop: (4416, 2944),
                ..frame
            },
            Frame {
                orientation: 0,
                ..frame
            },
            Frame {
                orientation: 8,
                ..frame
            },
        ] {
            assert_eq!(verified(other, grid), None);
        }
        for other in [(6246, 4169), (6245, 4170), (4170, 6246), (4416, 2944)] {
            assert_eq!(verified(frame, other.into()), None);
        }
        let rotated = Frame {
            orientation: 8,
            ..frame
        };
        assert_eq!(
            verified(rotated, (4170, 6246).into()),
            Some((4160, 6240).into())
        );
    }

    #[test]
    fn shared_sensor_width_does_not_imply_the_same_development_grid() {
        let frame = Frame {
            model: "X-S20",
            layout: Layout::XTrans,
            sensor: (6336, 4182),
            origin: (6, 13),
            crop: (6240, 4160),
            orientation: 1,
        };
        let other = Frame {
            model: "X-M5",
            ..frame
        };
        let sports = Frame {
            sensor: (6336, 3348),
            origin: (630, 9),
            crop: (4992, 3328),
            ..other
        };
        for (f, grid) in [
            (frame, (6252, 4176)),
            (other, (6264, 4176)),
            (sports, (5004, 3348)),
        ] {
            for candidate in [(6252, 4176), (6264, 4176), (5004, 3348)] {
                let expected = (candidate == grid).then_some(f.crop.into());
                assert_eq!(verified(f, candidate.into()), expected);
            }
        }
    }

    #[test]
    fn gfx_50_uses_the_same_camera_window_in_both_raw_layouts() {
        for width in [9216, 8472] {
            let frame = Frame {
                model: "GFX 50S",
                layout: Layout::Standard,
                sensor: (width, 6210),
                origin: (12, 8),
                crop: (8256, 6192),
                orientation: 8,
            };
            assert_eq!(
                verified(frame, (6208, 8280).into()),
                Some((6192, 8256).into())
            );
            assert_eq!(verified(frame, (8280, 6208).into()), None);
            assert_eq!(verified(frame, (6208, 8279).into()), None);
        }
    }

    #[test]
    fn camera_crop_requires_the_matching_oriented_developer_grid() {
        let frame = Frame {
            model: "GFX100S",
            layout: Layout::Standard,
            sensor: (11808, 8754),
            origin: (8, 7),
            crop: (11648, 8736),
            orientation: 1,
        };
        for orientation in 1..=8 {
            let (grid, output) = if orientation >= 5 {
                ((8746, 11662), (8736, 11648))
            } else {
                ((11662, 8746), (11648, 8736))
            };
            let rotated = Frame {
                orientation,
                ..frame
            };
            assert_eq!(verified(rotated, grid.into()), Some(output.into()));
            for other in [
                (grid.1, grid.0),
                (grid.0 - 1, grid.1),
                (grid.0, grid.1 - 1),
                (4000, 3000),
            ] {
                assert_eq!(verified(rotated, other.into()), None);
            }
        }
        for other in [
            Frame {
                model: "X-T5",
                ..frame
            },
            Frame {
                origin: (8, 8),
                ..frame
            },
            Frame {
                sensor: (11808, 8753),
                ..frame
            },
            Frame {
                crop: (4000, 3000),
                ..frame
            },
        ] {
            assert_eq!(verified(other, (11662, 8746).into()), None);
        }
    }
}
