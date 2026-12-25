//! Sony embedded JPEGs already carry camera framing. Match only developed
//! frames where the SubIFD establishes a known pixel grid.

use super::RawCrop;
use crate::types::{DisplayDimensions, EncodedDimensions, PixelDimensions, PreviewContentRect};
use oxy_metadata_parser::arw::{self, Area, Frame};
use std::io::Cursor;

/// Only used when LibRaw cannot open the RAW stream. IFD0's preview is
/// smaller than the camera rendering in IFD2 and cannot stand in for it.
pub(crate) fn camera_preview(bytes: &[u8]) -> Option<(&[u8], DisplayDimensions)> {
    let (frame, jpeg) = arw::camera_jpeg(bytes)?;
    let active = frame.default_crop;
    if frame.width.checked_sub(active.width)? > frame.width / 100
        || frame.height.checked_sub(active.height)? > frame.height / 100
    {
        return None;
    }
    Some((jpeg, jpeg_size(frame, jpeg)?))
}

/// Some LibRaw layouts report the full tile grid. Use the camera frame
/// for embedded detail only when IFD2 actually provides every active pixel.
pub(crate) fn tiled_frame(bytes: &[u8], canvas: PixelDimensions) -> Option<PixelDimensions> {
    let (frame, jpeg) = arw::tiled_camera_jpeg(bytes)?;
    let stored = EncodedDimensions((frame.width, frame.height).into());
    if stored.to_display(frame.orientation).0 != canvas {
        return None;
    }
    Some(jpeg_size(frame, jpeg)?.0)
}

fn jpeg_size(frame: Frame, jpeg: &[u8]) -> Option<DisplayDimensions> {
    if !jpeg.ends_with(&[0xff, 0xd9]) {
        return None;
    }
    let active = frame.default_crop;
    let header =
        crate::formats::jpeg::probe(&mut Cursor::new(jpeg), jpeg.len() as u64, || false).ok()?;
    let size = header.encoded_dimensions?;
    if !header.complete
        || header.has_edit_metadata
        || size.0 != (active.width, active.height).into()
        || header.exif.orientation.unwrap_or(1) != u16::from(frame.orientation)
    {
        return None;
    }
    Some(size.to_display(frame.orientation))
}

pub(crate) fn crop(bytes: &[u8], developed: PixelDimensions) -> Option<RawCrop> {
    frame_crop(arw::frame(bytes)?, developed)
}

/// LibRaw's four-channel ARQ path retains sensor margins even when their
/// aspect is close to the selected frame. Only crop the exact native grid.
pub(crate) fn pixel_shift_crop(bytes: &[u8], developed: PixelDimensions) -> Option<RawCrop> {
    pixel_shift_grid(arw::pixel_shift_frame(bytes)?, developed)
}

fn pixel_shift_grid(frame: Frame, developed: PixelDimensions) -> Option<RawCrop> {
    if (frame.width, frame.height) != (8000, 5320) {
        return None;
    }
    verified_area(frame, developed)?;
    let (crop, selected) = framing(frame)?;
    (selected == frame.default_crop).then_some(crop)
}

/// Core Image may remove both the storage padding and the sensor margins.
/// The platform must still return every pixel in the default area, even
/// when the selected aspect will subsequently crop that area for display.
pub(crate) fn native_area(bytes: &[u8], canvas: PixelDimensions) -> Option<PixelDimensions> {
    verified_area(arw::native_frame(bytes)?, canvas)
}

fn verified_area(frame: Frame, canvas: PixelDimensions) -> Option<PixelDimensions> {
    let (_, selected) = framing(frame)?;
    let a = frame.default_crop;
    // LibRaw identify.cpp removes right-side storage padding on some Sony
    // sensors. Match the complete layout, including the active area origin.
    let grid = match ((frame.width, frame.height), (a.x, a.y), (a.width, a.height)) {
        ((4832, 3224), (12, 12), (4800, 3200)) => (4832, 3224),
        ((4928, 3708), (12, 18), (4896, 3672)) => (4928, 3708),
        ((5504, 3672), (12, 12), (5472, 3648)) => (5496, 3672),
        ((6048, 4024), (12, 12), (6000, 4000)) => (6024, 4024),
        ((8000, 5320), (8, 8), (7952, 5304)) => (7968, 5320),
        ((9600, 6376), (32, 20), (9504, 6336)) => (9568, 6376),
        _ => return None,
    };
    let oriented = |size| EncodedDimensions(size).to_display(frame.orientation).0;
    // The 42 MP α7R 16:9 crop starts two rows above center. Preserve the
    // tagged origin for this layout instead of centering the result.
    let shifted = (a.width, selected.width, selected.y, selected.height) == (7952, 7952, 422, 4472);
    if canvas != oriented(grid.into())
        || (frame.sony_crop.x == 0 && !matches!(a.width, 7952 | 9504))
        || (selected.width != a.width && selected.height != a.height)
        || 2 * (selected.x - a.x) != a.width - selected.width
        || (!shifted && 2 * (selected.y - a.y) != a.height - selected.height)
        || (selected != a
            && crate::preview_aspect_matches(
                (a.width, a.height),
                (selected.width, selected.height),
            ))
    {
        return None;
    }
    Some(oriented((a.width, a.height).into()))
}

fn frame_crop(frame: Frame, developed: PixelDimensions) -> Option<RawCrop> {
    let (crop, selected) = framing(frame)?;
    let size = if frame.orientation >= 5 {
        (developed.height, developed.width)
    } else {
        (developed.width, developed.height)
    };
    if crate::preview_aspect_matches(size, (selected.width, selected.height)) {
        return None;
    }
    let active = frame.default_crop;
    (crop.sensor_grid(size) || size == (active.width, active.height)).then_some(crop)
}

fn framing(frame: Frame) -> Option<(RawCrop, Area)> {
    let Frame {
        width,
        height,
        orientation,
        default_crop,
        mut sony_crop,
    } = frame;
    // Some α7R cameras report x=0 when only the height changed. The
    // unchanged width spans the entire default area, including its origin.
    if sony_crop.x == 0 && sony_crop.width == default_crop.width {
        sony_crop.x = default_crop.x;
    }
    let rect = |Area {
                    x,
                    y,
                    width,
                    height,
                }| PreviewContentRect {
        x,
        y,
        width,
        height,
    };
    let crop = RawCrop::new(rect(default_crop), rect(sony_crop), orientation)?
        .with_sensor(width, height)?;
    Some((crop, sony_crop))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires Sony ILCE-7M5 ARW fixtures"]
    fn type_six_camera_jpeg_matches_the_active_area_on_full_frame_and_aps_c() {
        let folder =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cameras");
        for (name, expected) in [
            ("sony_a7_v.ARW", (7008, 4672)),
            ("8846.ARW", (7008, 4672)),
            ("8847.ARW", (7008, 4672)),
            ("8849.ARW", (4608, 3072)),
            ("8850.ARW", (4608, 3072)),
        ] {
            let path = folder.join(name);
            let mut bytes = std::fs::read(&path).unwrap();
            let (jpeg, size) = camera_preview(&bytes).unwrap();
            assert!(native_area(&bytes, size.0).is_none());
            assert_eq!(size.0, expected.into());
            assert_eq!(crate::pipeline::raw::dimensions(&path).unwrap(), size.0);
            let offset = jpeg.as_ptr() as usize - bytes.as_ptr() as usize;
            let sof = jpeg.windows(2).position(|m| m == [0xff, 0xc0]).unwrap();
            let end = offset + jpeg.len();
            for index in [offset + sof + 8, end - 1] {
                bytes[index] ^= 1;
                assert!(camera_preview(&bytes).is_none());
                bytes[index] ^= 1;
            }
        }
    }

    #[test]
    fn pixel_shift_preserves_tagged_margins_even_on_matching_aspects() {
        let active = Area {
            x: 8,
            y: 8,
            width: 7952,
            height: 5304,
        };
        let mut frame = Frame {
            width: 8000,
            height: 5320,
            orientation: 1,
            default_crop: active,
            sony_crop: Area { x: 0, ..active },
        };
        for (orientation, canvas, native) in [
            (1, (7968, 5320), (7952, 5304)),
            (8, (5320, 7968), (5304, 7952)),
        ] {
            frame.orientation = orientation;
            let canvas = canvas.into();
            let rect = pixel_shift_grid(frame, canvas)
                .unwrap()
                .geometry(canvas, Some(canvas))
                .unwrap()
                .content_rect;
            assert_eq!((rect.x, rect.y), (8, 8));
            assert_eq!((rect.width, rect.height), native);
            assert!(pixel_shift_grid(frame, native.into()).is_none());
        }
        frame.sony_crop = Area {
            x: 8,
            y: 422,
            height: 4472,
            ..active
        };
        assert!(pixel_shift_grid(frame, (5320, 7968).into()).is_none());
    }

    #[test]
    fn ifd2_jpeg_requires_the_entire_active_area_and_matching_orientation() {
        let active = Area {
            x: 12,
            y: 8,
            width: 4608,
            height: 3072,
        };
        let frame = Frame {
            width: 5120,
            height: 3584,
            orientation: 1,
            default_crop: active,
            sony_crop: active,
        };
        let mut jpeg = [
            0xff, 0xd8, 0xff, 0xc0, 0, 8, 8, 12, 0, 18, 0, 3, 0xff, 0xda, 0xff, 0xd9,
        ];
        assert_eq!(jpeg_size(frame, &jpeg).unwrap().0, (4608, 3072).into());
        assert!(
            jpeg_size(
                Frame {
                    orientation: 8,
                    ..frame
                },
                &jpeg
            )
            .is_none()
        );
        for index in [8, 10, 15] {
            jpeg[index] ^= 1;
            assert!(jpeg_size(frame, &jpeg).is_none());
            jpeg[index] ^= 1;
        }
    }

    #[test]
    fn full_detail_requires_the_tagged_sensor_origin_and_oriented_developer_grid() {
        let active = Area {
            x: 12,
            y: 12,
            width: 6000,
            height: 4000,
        };
        let mut frame = Frame {
            width: 6048,
            height: 4024,
            orientation: 1,
            default_crop: active,
            sony_crop: active,
        };
        let grid = (6024, 4024).into();
        for orientation in 1..=8 {
            frame.orientation = orientation;
            let (canvas, expected) = if orientation >= 5 {
                ((4024, 6024).into(), (4000, 6000).into())
            } else {
                (grid, (6000, 4000).into())
            };
            assert_eq!(verified_area(frame, canvas), Some(expected));
            assert!(frame_crop(frame, expected).is_none());
            assert_eq!(verified_area(frame, expected), None);
            assert_eq!(
                verified_area(frame, (canvas.height, canvas.width).into()),
                None
            );
        }
        frame.orientation = 1;
        for other in [(6048, 4024), (6023, 4024), (6024, 4023), (3012, 2012)] {
            assert_eq!(verified_area(frame, other.into()), None);
        }
        for other in [
            Frame {
                sony_crop: Area { x: 0, ..active },
                ..frame
            },
            Frame {
                orientation: 9,
                ..frame
            },
            Frame {
                width: 6049,
                ..frame
            },
            Frame {
                default_crop: Area { x: 11, ..active },
                ..frame
            },
            Frame {
                sony_crop: Area {
                    x: 347,
                    width: 5328,
                    ..active
                },
                ..frame
            },
            Frame {
                sony_crop: Area {
                    x: 1512,
                    y: 1012,
                    width: 3000,
                    height: 2000,
                },
                ..frame
            },
        ] {
            assert_eq!(verified_area(other, grid), None);
        }
    }

    #[test]
    fn rotated_sensor_coordinates_require_a_matching_developer_canvas() {
        let frame = Frame {
            width: 4928,
            height: 3708,
            orientation: 8,
            default_crop: Area {
                x: 12,
                y: 18,
                width: 4896,
                height: 3672,
            },
            sony_crop: Area {
                x: 12,
                y: 478,
                width: 4896,
                height: 2752,
            },
        };
        let display = (3708, 4928).into();
        let view = frame_crop(frame, display)
            .unwrap()
            .geometry(display, Some(display))
            .unwrap();
        assert_eq!(
            view.content_rect,
            PreviewContentRect {
                x: 478,
                y: 20,
                width: 2752,
                height: 4896
            }
        );
        for other in [(4928, 3708), (2752, 4896), (3600, 4800)] {
            assert!(frame_crop(frame, other.into()).is_none());
        }
        let native = verified_area(frame, display).unwrap();
        assert_eq!(native, (3672, 4896).into());
        let view = frame_crop(frame, native)
            .unwrap()
            .geometry(native, Some(native))
            .unwrap();
        assert_eq!(
            view.content_rect,
            PreviewContentRect {
                x: 460,
                y: 0,
                width: 2752,
                height: 4896
            }
        );
    }

    #[test]
    fn unchanged_width_with_zero_left_keeps_default_horizontal_origin() {
        let mut frame = Frame {
            width: 8000,
            height: 5320,
            orientation: 1,
            default_crop: Area {
                x: 8,
                y: 8,
                width: 7952,
                height: 5304,
            },
            sony_crop: Area {
                x: 0,
                y: 422,
                width: 7952,
                height: 4472,
            },
        };
        let display = (7968, 5320).into();
        let view = frame_crop(frame, display)
            .unwrap()
            .geometry(display, Some(display))
            .unwrap();
        assert_eq!(
            view.content_rect,
            PreviewContentRect {
                x: 8,
                y: 422,
                width: 7952,
                height: 4472
            }
        );
        let native = verified_area(frame, display).unwrap();
        assert_eq!(native, (7952, 5304).into());
        let view = frame_crop(frame, native)
            .unwrap()
            .geometry(native, Some(native))
            .unwrap();
        assert_eq!(
            view.content_rect,
            PreviewContentRect {
                x: 0,
                y: 414,
                width: 7952,
                height: 4472
            }
        );
        frame.sony_crop.y += 1;
        assert_eq!(verified_area(frame, display), None);
        frame.sony_crop.width -= 1;
        assert!(frame_crop(frame, display).is_none());
        frame.sony_crop = frame.default_crop;
        assert!(frame_crop(frame, display).is_none());
    }
}
