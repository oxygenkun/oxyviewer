//! Resolve the canvas from the same representation as the pixels being drawn.
use super::Loupe;
use gpui::{ObjectFit, RenderImage};
use oxy_core::contracts::AssetKind;
use oxy_media::{ImageDimensions, preview_aspect_matches};
use std::sync::Arc;

pub(super) type Base<'a> = (&'a Arc<RenderImage>, Option<ImageDimensions>);

pub(super) struct Frame {
    pub size: (u32, u32),
    pub image: Option<Arc<RenderImage>>,
    pub can_focus: bool,
    pub has_source_size: bool,
}

fn raster(image: &RenderImage) -> (u32, u32) {
    let size = image.size(0);
    (size.width.into(), size.height.into())
}

pub(super) fn base_fit(image: &RenderImage, size: (u32, u32)) -> ObjectFit {
    if preview_aspect_matches(raster(image), size) {
        ObjectFit::Fill
    } else {
        ObjectFit::Contain
    }
}

pub(super) fn can_present_tiles(base: Option<Base<'_>>, size: Option<(u32, u32)>) -> bool {
    base.zip(size)
        .is_none_or(|((image, _), size)| matches!(base_fit(image, size), ObjectFit::Fill))
}

impl Loupe {
    pub(super) fn needs_base(&self) -> bool {
        self.paged.is_some() || (self.original && !self.done)
    }
}

impl Frame {
    pub fn resolve(
        base: Option<Base<'_>>,
        loupe: &Loupe,
        metadata: Option<(u32, u32)>,
        kind: Option<AssetKind>,
    ) -> Option<Self> {
        // A compressed source alone cannot fill the stage or anchor a zoom.
        if base.is_none() && loupe.needs_base() {
            return None;
        }
        let size = if let Some(full) = loupe.size {
            full
        } else {
            let (image, reference) = base?;
            preview_size(raster(image), reference, metadata, kind)
        };
        let full_ready = loupe.done && !loupe.tiles.is_empty() && loupe.paged.is_none();
        let aligned = base.is_some() && can_present_tiles(base, Some(size));
        // Once full pixels take over, an incompatible base would show a
        // different crop in the navigator and misrepresent its viewport.
        let image = base
            .filter(|_| !full_ready || aligned)
            .map(|(image, _)| Arc::clone(image));
        Some(Self {
            size,
            image,
            can_focus: aligned || full_ready,
            has_source_size: loupe.size.is_some()
                || base.is_some_and(|(_, reference)| reference.is_some())
                || metadata.is_some_and(|(w, h)| w > 0 && h > 0),
        })
    }
}

fn preview_size(
    pixels: (u32, u32),
    reference: Option<ImageDimensions>,
    metadata: Option<(u32, u32)>,
    kind: Option<AssetKind>,
) -> (u32, u32) {
    let reference = reference
        .map(|s| (s.width, s.height))
        .filter(|&(w, h)| w > 0 && h > 0);
    let edge = pixels.0.max(pixels.1);
    // The reference is already upright. A RAW camera crop may deliberately
    // differ from the sensor extent, so keep its aspect until development.
    if let Some(size) = reference
        && size.0.max(size.1) > edge
        && (kind != Some(AssetKind::Raw) || preview_aspect_matches(pixels, size))
    {
        return size;
    }
    let Some(size) = metadata.filter(|&(w, h)| w > 0 && h > 0).or(reference) else {
        return pixels;
    };
    let size = oriented(size, pixels);
    let long = size.0.max(size.1);
    if long <= edge {
        return pixels;
    }
    if preview_aspect_matches(pixels, size) {
        return size;
    }
    // Without a verified mapping, metadata estimates zoom only.
    let scaled = |value| (f64::from(value) * f64::from(long) / f64::from(edge)).round() as u32;
    (scaled(pixels.0), scaled(pixels.1))
}

pub(super) fn oriented((w, h): (u32, u32), display: (u32, u32)) -> (u32, u32) {
    if (h > w) == (display.1 > display.0) {
        (w, h)
    } else {
        (h, w)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        app::preview::drawable,
        loupe::{fitted_scale, full::Tile},
    };
    use image::RgbaImage;

    fn jpeg_page() -> Arc<oxy_media::LargeJpeg> {
        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut bytes)
            .encode_image(&image::RgbImage::new(160, 90))
            .unwrap();
        let source = oxy_media::LargeJpeg::open(bytes, None).unwrap();
        Arc::new(source)
    }

    #[test]
    fn a_native_page_needs_a_drawable_base_before_resolving_early_input() {
        let mut loupe = Loupe::default();
        loupe.set_page(jpeg_page());
        let kind = Some(AssetKind::Jpeg);
        assert!(Frame::resolve(None, &loupe, None, kind).is_none());
        let thumb = drawable(RgbaImage::new(16, 9));
        let frame = Frame::resolve(Some((&thumb, None)), &loupe, None, kind).unwrap();
        assert_eq!(frame.size, (160, 90));
        assert!(frame.can_focus && frame.has_source_size);
        assert!(Arc::ptr_eq(&frame.image.unwrap(), &thumb));
        loupe.done = true;
        loupe.tiles.push(Tile {
            x: 0,
            y: 0,
            w: 160,
            h: 90,
            image: drawable(RgbaImage::new(160, 90)),
        });
        loupe.viewport = (200., 120.);
        loupe.origin = (20., 15.);
        loupe.ratio = 1.;
        let padded = drawable(RgbaImage::new(16, 16));
        assert!(loupe.draws_base(&thumb, frame.size, true));
        assert!(loupe.draws_base(&padded, frame.size, false));
        assert!(!loupe.draws_base(&padded, frame.size, true));
    }

    #[test]
    fn a_mismatched_page_never_hides_the_base_outside_retained_pixels() {
        let size = (160, 90);
        let mut loupe = Loupe {
            viewport: (40., 60.),
            ratio: 0.5,
            origin: (0., 7.5),
            done: true,
            ..Default::default()
        };
        loupe.set_page(jpeg_page());
        loupe.tiles.push(Tile {
            x: 0,
            y: 0,
            w: 80,
            h: 90,
            image: drawable(RgbaImage::new(80, 90)),
        });
        let padded = drawable(RgbaImage::new(16, 16));
        assert!(!loupe.draws_base(&padded, size, true));
        // One source pixel exposed, before retarget and after a failed decode.
        loupe.origin.0 = -0.5;
        assert!(loupe.draws_base(&padded, size, true));
        loupe.origin.0 = -40.;
        loupe.error = Some("region failed".into());
        assert!(loupe.draws_base(&padded, size, true));
        // Reverse while the replacement is pending. No need to wait for its margin.
        loupe.done = false;
        loupe.error = None;
        loupe.origin.0 = 0.;
        assert!(!loupe.draws_base(&padded, size, true));
        loupe.viewport.0 += 0.5;
        assert!(loupe.draws_base(&padded, size, true));
        loupe.tiles.push(Tile {
            x: 80,
            y: 0,
            w: 80,
            h: 90,
            image: drawable(RgbaImage::new(80, 90)),
        });
        assert!(!loupe.draws_base(&padded, size, true));
    }

    #[test]
    fn jpeg_overlap_waits_for_a_base_or_a_complete_frame() {
        let mut loupe = Loupe {
            original: true,
            size: Some((160, 90)),
            ..Default::default()
        };
        let kind = Some(AssetKind::Jpeg);
        assert!(Frame::resolve(None, &loupe, None, kind).is_none());
        let thumb = drawable(RgbaImage::new(16, 9));
        assert!(Frame::resolve(Some((&thumb, None)), &loupe, None, kind).is_some());
        loupe.tiles.push(Tile {
            x: 0,
            y: 0,
            w: 160,
            h: 90,
            image: drawable(RgbaImage::new(160, 90)),
        });
        assert!(Frame::resolve(None, &loupe, None, kind).is_none());
        assert!(loupe.draws_base(&thumb, (160, 90), true));
        loupe.done = true;
        assert!(!loupe.draws_base(&thumb, (160, 90), true));
        assert!(Frame::resolve(None, &loupe, None, kind).unwrap().can_focus);
    }

    #[test]
    fn thumbnail_preview_and_full_keep_one_upright_canvas() {
        let viewport = (1160., 780.);
        let scale = 1.5;
        let full = (5344, 9504);
        let thumbnail = drawable(RgbaImage::new(90, 160));
        let medium = drawable(RgbaImage::new(450, 800));
        for kind in [
            AssetKind::Heif,
            AssetKind::Jpeg,
            AssetKind::Png,
            AssetKind::Tiff,
            AssetKind::Webp,
        ] {
            let mut loupe = Loupe::default();
            let mut first = None;
            for (image, reference, source) in [
                (&thumbnail, full, None),
                (&medium, (450, 800), None),
                (&medium, (450, 800), Some(full)),
            ] {
                loupe.size = source;
                let frame = Frame::resolve(
                    Some((image, Some(reference.into()))),
                    &loupe,
                    Some((9504, 5344)),
                    Some(kind),
                )
                .unwrap();
                assert_eq!(frame.size, full);
                assert!(frame.can_focus);
                let fit = fitted_scale(viewport, frame.size, scale);
                let (_, bounds) = loupe.layer(
                    frame.image.as_ref(),
                    frame.size,
                    false,
                    viewport,
                    scale,
                    fit,
                );
                let geometry = (bounds, loupe.origin, loupe.ratio);
                assert_eq!(*first.get_or_insert(geometry), geometry);
            }
        }
    }

    #[test]
    fn unverified_padding_is_never_stretched_into_the_full_canvas() {
        let padded = drawable(RgbaImage::new(120, 160));
        for size in [(600, 900), (1200, 1800), (900, 1600), (5344, 9504)] {
            assert!(matches!(base_fit(&padded, size), ObjectFit::Contain));
        }
        for (w, h) in [(107, 160), (1080, 1616)] {
            assert!(matches!(
                base_fit(&drawable(RgbaImage::new(w, h)), (600, 900)),
                ObjectFit::Fill
            ));
        }
    }

    #[test]
    fn mismatched_base_stays_separate_from_full_tiles_focus_and_navigator() {
        let padded = drawable(RgbaImage::new(120, 160));
        let mut loupe = Loupe {
            size: Some((5344, 9504)),
            ..Loupe::default()
        };
        assert!(!Frame::resolve(None, &loupe, None, None).unwrap().can_focus);
        loupe.tiles.push(Tile {
            x: 0,
            y: 0,
            w: 1,
            h: 1,
            image: drawable(RgbaImage::new(1, 1)),
        });
        let resolve =
            |loupe: &Loupe| Frame::resolve(Some((&padded, None)), loupe, None, None).unwrap();
        let partial = resolve(&loupe);
        assert!(!can_present_tiles(Some((&padded, None)), loupe.size));
        assert!(can_present_tiles(None, loupe.size));
        assert!(can_present_tiles(Some((&padded, None)), Some((3000, 4000))));
        assert!(!partial.can_focus);
        assert!(partial.image.is_some());
        loupe.done = true;
        let complete = resolve(&loupe);
        assert!(complete.can_focus);
        assert!(complete.image.is_none());
    }

    #[test]
    fn raw_crop_preserves_its_aspect_at_sensor_zoom() {
        assert_eq!(
            preview_size(
                (160, 90),
                Some((6000, 4000).into()),
                Some((6000, 4000)),
                Some(AssetKind::Raw)
            ),
            (6000, 3375),
        );
    }

    #[test]
    fn upright_raw_focus_stays_centered_at_actual_when_full_replaces_preview() {
        // DSC00529.ARW, EXIF orientation 6. FocusInfo is already upright.
        let focus = oxy_core::contracts::FocusInfo {
            coordinate_width: 4672,
            coordinate_height: 7008,
            regions: vec![oxy_media::types::FocusRegion {
                center_x: 2395,
                center_y: 1204,
                width: Some(219),
                height: Some(219),
            }],
        };
        let viewport = (534., 516.);
        let scale = 2.;
        let preview = drawable(RgbaImage::new(341, 512));
        let metadata = Some((7028, 4688));
        let mut loupe = Loupe {
            viewport,
            pending_cycles: 2,
            ..Loupe::default()
        };
        let mut zoom = false;
        for full in [None, Some((4672, 7008)), Some((4672, 7008))] {
            loupe.size = full;
            let frame = Frame::resolve(
                Some((&preview, None)),
                &loupe,
                metadata,
                Some(AssetKind::Raw),
            )
            .unwrap();
            assert_eq!(frame.size, full.unwrap_or((4688, 7028)));
            let fit = fitted_scale(viewport, frame.size, scale);
            let regions = crate::loupe::focus::regions(&focus, frame.size, metadata);
            let r = &regions[0];
            let point = (r.x + r.w / 2., r.y + r.h / 2.);
            loupe.resolve_input(fit, frame.has_source_size.then_some(frame.size), &mut zoom);
            if let Some(target) = loupe.take_focus_target(frame.can_focus) {
                loupe.center_region(r, frame.size, target / scale);
            }
            let (_, dims) = loupe.layer(Some(&preview), frame.size, zoom, viewport, scale, fit);
            assert_eq!(loupe.factor, 1.);
            let x = (loupe.origin.0 + point.0 * dims.0 - viewport.0 / 2.) * scale;
            let y = (loupe.origin.1 + point.1 * dims.1 - viewport.1 / 2.) * scale;
            assert!(x.abs() <= 0.5 && y.abs() <= 0.5, "{full:?}: ({x}, {y})");
        }
    }
}
