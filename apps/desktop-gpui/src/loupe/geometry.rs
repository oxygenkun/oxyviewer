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

impl Frame {
    pub fn resolve(
        base: Option<Base<'_>>,
        loupe: &Loupe,
        metadata: Option<(u32, u32)>,
        kind: Option<AssetKind>,
    ) -> Option<Self> {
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
}
