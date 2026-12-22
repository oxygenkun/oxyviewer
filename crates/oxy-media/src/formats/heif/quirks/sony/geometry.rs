//! Conservative pixel validation for the Sony sidebar JPEG rule.
use crate::types::{PreviewContentRect, PreviewDisplaySize, PreviewGeometry};
use image::{DynamicImage, GenericImageView};

pub(super) fn detect(
    image: &DynamicImage,
    size: PreviewDisplaySize,
    turn: u8,
) -> Option<PreviewGeometry> {
    let (width, height) = image.dimensions();
    // Layout eligibility comes from the rule table. This function verifies
    // the inferred content rectangle against the actual JPEG pixels.
    if size.height == 0
        || size.width < size.height
        || !width.is_multiple_of(2)
        || !height.is_multiple_of(2)
    {
        return None;
    }
    let rgb = image.to_rgb8();
    let vertical =
        u64::from(width) * u64::from(size.height) > u64::from(height) * u64::from(size.width);
    let (edge, short, long) = if vertical {
        (height, size.width, size.height)
    } else {
        (width, size.height, size.width)
    };
    // Sensor crop sizes can fall just short of a nominal aspect. For
    // 9504x5344 the sidebar extent is 89.97 rows, not 88. Check the
    // nearest even size first, retaining the previous truncated size
    // only when the actual edge transitions confirm that layout.
    let floor = u32::try_from(u64::from(edge) * u64::from(short) / u64::from(long)).ok()?;
    let nearest = (floor + 1) & !1;
    let mut rect = std::iter::once(nearest)
        .chain((nearest > floor).then_some(floor & !1))
        .filter(|&extent| extent >= 32)
        .map(|extent| {
            if vertical {
                PreviewContentRect {
                    x: (width - extent) / 2,
                    y: 0,
                    width: extent,
                    height,
                }
            } else {
                PreviewContentRect {
                    x: 0,
                    y: (height - extent) / 2,
                    width,
                    height: extent,
                }
            }
        })
        .find(|&rect| confirmed_padding(&rgb, rect))?;
    let display_size = match turn {
        0 => size,
        1 => {
            rect = PreviewContentRect {
                x: rect.y,
                y: width - rect.x - rect.width,
                width: rect.height,
                height: rect.width,
            };
            PreviewDisplaySize {
                width: size.height,
                height: size.width,
            }
        }
        2 => {
            rect.x = width - rect.x - rect.width;
            rect.y = height - rect.y - rect.height;
            size
        }
        3 => {
            rect = PreviewContentRect {
                x: height - rect.y - rect.height,
                y: rect.x,
                width: rect.height,
                height: rect.width,
            };
            PreviewDisplaySize {
                width: size.height,
                height: size.width,
            }
        }
        _ => return None,
    };
    Some(PreviewGeometry {
        display_size,
        content_rect: rect,
    })
}

fn confirmed_padding(rgb: &image::RgbImage, rect: PreviewContentRect) -> bool {
    let (width, height) = rgb.dimensions();
    let line = |vertical: bool, position: u32| {
        let length = if vertical { height } else { width };
        let mut sum = 0_u64;
        let mut peak = 0;
        for index in 0..length {
            let pixel = if vertical {
                rgb.get_pixel(position, index)
            } else {
                rgb.get_pixel(index, position)
            };
            for channel in pixel.0 {
                sum += u64::from(channel);
                peak = peak.max(channel);
            }
        }
        (sum as f64 / f64::from(length * 3), peak)
    };
    // Validate every inferred padding line, plus a visible transition on both
    // content edges. Ambiguous dark scenes are intentionally left untouched.
    for (vertical, start, end, limit) in [
        (true, rect.x, rect.x + rect.width, width),
        (false, rect.y, rect.y + rect.height, height),
    ] {
        if start == 0 && end == limit {
            continue;
        }
        for (padding, edge, inner) in [(0..start, start, start + 1), (end..limit, end - 1, end - 2)]
        {
            let mut brightest = 0.0_f64;
            for position in padding {
                let (mean, peak) = line(vertical, position);
                if mean > 5.0 || peak > 24 {
                    return false;
                }
                brightest = brightest.max(mean);
            }
            let (mean, peak) = line(vertical, edge);
            // A dark stage may never reach the daylight threshold. Require a
            // sustained step above the whole padding band, on both sides.
            if (mean < 12.0 || peak < 32)
                && (mean < brightest + 3.0 || line(vertical, inner).0 < brightest + 3.0)
            {
                return false;
            }
        }
    }

    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::heif::geometry::Metadata;

    #[test]
    fn recognizes_square_and_wide_padding_but_rejects_nonblack_edges() {
        for (size, rect) in [
            (
                PreviewDisplaySize {
                    width: 4000,
                    height: 4000,
                },
                PreviewContentRect {
                    x: 20,
                    y: 0,
                    width: 120,
                    height: 120,
                },
            ),
            (
                PreviewDisplaySize {
                    width: 6400,
                    height: 3600,
                },
                PreviewContentRect {
                    x: 0,
                    y: 15,
                    width: 160,
                    height: 90,
                },
            ),
        ] {
            let image = DynamicImage::ImageRgb8(image::RgbImage::from_fn(160, 120, |x, y| {
                let inside = x >= rect.x
                    && x < rect.x + rect.width
                    && y >= rect.y
                    && y < rect.y + rect.height;
                image::Rgb(if inside { [80, 100, 120] } else { [0, 0, 0] })
            }));
            assert_eq!(detect(&image, size, 0).unwrap().content_rect, rect);
            let mut altered = image.to_rgb8();
            altered.put_pixel(0, 0, image::Rgb([90, 90, 90]));
            assert!(detect(&DynamicImage::ImageRgb8(altered), size, 0).is_none());
        }
    }

    #[test]
    fn dark_portrait_keeps_the_camera_crop_only_with_two_confirmed_edges() {
        let size = PreviewDisplaySize {
            width: 7008,
            height: 3942,
        };
        let photo = |start| {
            DynamicImage::ImageRgb8(image::RgbImage::from_fn(160, 120, |x, y| {
                image::Rgb(if (start..105).contains(&y) {
                    if (65..95).contains(&x) && (40..80).contains(&y) {
                        [180; 3]
                    } else {
                        [8, 6, 10]
                    }
                } else {
                    [1; 3]
                })
            }))
        };
        for turn in [1, 3] {
            let geometry = detect(&photo(15), size, turn).unwrap();
            assert_eq!(
                geometry.content_rect,
                PreviewContentRect {
                    x: 15,
                    y: 0,
                    width: 90,
                    height: 160
                }
            );
            assert_eq!(
                geometry.display_size,
                PreviewDisplaySize {
                    width: 3942,
                    height: 7008
                }
            );
            assert!(detect(&photo(16), size, turn).is_none());
        }
    }

    #[test]
    fn nearest_even_height_survives_sensor_rounding_and_requires_real_padding() {
        let photo = |padding| {
            DynamicImage::ImageRgb8(image::RgbImage::from_fn(160, 120, |_, y| {
                image::Rgb(if (padding..120 - padding).contains(&y) {
                    [18; 3]
                } else {
                    [1; 3]
                })
            }))
        };
        for height in [5343, 5344, 5345, 5346, 5347] {
            let size = PreviewDisplaySize {
                width: 9504,
                height,
            };
            for turn in [1, 3] {
                let geometry = detect(&photo(15), size, turn).unwrap();
                assert_eq!(
                    geometry.display_size,
                    PreviewDisplaySize {
                        width: height,
                        height: 9504
                    }
                );
                assert_eq!(
                    geometry.content_rect,
                    PreviewContentRect {
                        x: 15,
                        y: 0,
                        width: 90,
                        height: 160
                    }
                );
                assert!(detect(&photo(14), size, turn).is_none());
            }
        }
        // Retain a camera that actually wrote the smaller, truncated raster.
        let size = PreviewDisplaySize {
            width: 9504,
            height: 5344,
        };
        assert_eq!(detect(&photo(16), size, 0).unwrap().content_rect.height, 88);
        assert!(detect(&photo(17), size, 0).is_none());
    }

    #[test]
    fn detects_padding_and_rotates_geometry_without_reencoding() {
        let image = DynamicImage::ImageRgb8(image::RgbImage::from_fn(160, 120, |_, y| {
            image::Rgb(if (7..113).contains(&y) {
                [80, 100, 120]
            } else {
                [1, 2, 3]
            })
        }));
        for turn in 0..4 {
            let result = detect(
                &image,
                PreviewDisplaySize {
                    width: 7008,
                    height: 4672,
                },
                turn,
            )
            .unwrap();
            let rect = result.content_rect;
            if turn % 2 == 0 {
                assert_eq!((rect.x, rect.y, rect.width, rect.height), (0, 7, 160, 106));
            } else {
                assert_eq!((rect.x, rect.y, rect.width, rect.height), (7, 0, 106, 160));
                assert_eq!(result.display_size.width, 4672);
            }
        }
        assert!(
            detect(
                &DynamicImage::new_rgb8(160, 120),
                PreviewDisplaySize {
                    width: 7008,
                    height: 4672
                },
                0
            )
            .is_none()
        );
        let full = DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            160,
            120,
            image::Rgb([80, 80, 80]),
        ));
        assert!(
            detect(
                &full,
                PreviewDisplaySize {
                    width: 7008,
                    height: 4672
                },
                0
            )
            .is_none()
        );
    }

    #[test]
    fn real_fixture_primary_and_padding() {
        let Some(path) = crate::sony_hif_fixture() else {
            return;
        };
        let bytes = std::fs::read(path).unwrap();
        let (size, turn) = Metadata::parse(&bytes[..256 * 1024])
            .unwrap()
            .primary()
            .unwrap();
        assert_eq!((size.width, size.height, turn), (7008, 4672, 3));
        assert!(Metadata::parse(&bytes[..1000]).is_none());
        let image = image::load_from_memory(&bytes[155648..155648 + 8294]).unwrap();
        let result = detect(&image, size, turn).unwrap();
        assert_eq!(
            result.content_rect,
            PreviewContentRect {
                x: 7,
                y: 0,
                width: 106,
                height: 160
            }
        );
    }
}
