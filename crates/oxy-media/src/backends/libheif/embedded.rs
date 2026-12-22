//! Use only thumbnails associated with the primary item. An unrelated image
//! in the same container (e.g. an auxiliary depth map) is never a candidate.
use crate::{
    ImageDimensions, MediaError, MediaRequest,
    candidates::{CandidatePolicy, LOUPE_EDGE, trace},
    formats::heif::{geometry::Metadata, quirks},
    media_source::{DecodedImage, decoded_facts},
    types::{ArtifactFacts, DisplayDimensions, ImageOrigin},
};
use image::DynamicImage;
use libheif_rs::ImageHandle;
use std::path::Path;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Item {
    pub id: u32,
    pub upright: ImageDimensions,
    pub primary: ImageDimensions,
    pub turn: u8,
    pub padding: Option<&'static str>,
}

impl Item {
    fn facts(self, output: ImageDimensions, backend: &str) -> ArtifactFacts {
        decoded_facts(
            ImageOrigin::EmbeddedPreview,
            format!("heif-thumbnail-item:{}", self.id),
            DisplayDimensions(self.upright),
            DisplayDimensions(self.primary),
            DisplayDimensions(output),
            backend,
        )
    }

    fn qualifies(self, request: MediaRequest) -> bool {
        let ImageDimensions { width, height } = self.upright;
        let scale = (f64::from(request.max_size) / f64::from(width.max(height))).min(1.);
        let scaled = |edge| (f64::from(edge) * scale).round().max(1.) as u32;
        request.accepts(&self.facts((scaled(width), scaled(height)).into(), "HEIF"))
    }

    pub fn preview(
        self,
        image: DynamicImage,
        request: MediaRequest,
        backend: &str,
    ) -> Option<DecodedImage> {
        if (image.width(), image.height()) != (self.upright.width, self.upright.height) {
            return None;
        }
        // Never enlarge an interim representation or claim more samples
        // than were returned by the decoder.
        let image = if image.width().max(image.height()) > request.max_size {
            image.thumbnail(request.max_size, request.max_size)
        } else {
            image
        };
        let facts = self.facts((image.width(), image.height()).into(), backend);
        request
            .accepts(&facts)
            .then_some(DecodedImage { image, facts })
    }
}

pub(crate) fn items(path: &Path, request: Option<MediaRequest>) -> Result<Vec<Item>, MediaError> {
    let input = crate::media_input::MediaInput::open(path)?;
    let context = super::open(path, input.bytes())?;
    let primary = context
        .primary_image_handle()
        .map_err(|e| super::heif_error(path, e))?;
    Ok(associated(&primary, input.bytes(), request))
}

pub(super) fn associated(
    primary: &ImageHandle,
    bytes: &[u8],
    request: Option<MediaRequest>,
) -> Vec<Item> {
    let mut ids = [0; 16];
    let count = primary.thumbnail_ids(&mut ids);
    let size = (primary.width(), primary.height()).into();
    if count == 0 || primary.has_alpha_channel() {
        trace(format_args!("heif fallback=no-associated-opaque-preview"));
        return Vec::new();
    }
    let Some(metadata) =
        Metadata::parse(bytes).filter(|m| m.preview_turn(primary.item_id(), size).is_some())
    else {
        trace(format_args!("heif fallback=unsupported-primary-geometry"));
        return Vec::new();
    };
    let padding = quirks::coding_padding(bytes);
    let mut candidates = Vec::new();
    for id in ids.into_iter().take(count) {
        let Ok(handle) = primary.thumbnail(id) else {
            continue;
        };
        if handle.is_primary() || handle.has_alpha_channel() || handle.item_id() != id {
            continue;
        }
        let upright: ImageDimensions = (handle.width(), handle.height()).into();
        let Some(turn) = metadata.preview_turn(id, upright) else {
            trace(format_args!(
                "heif item={id} rejected=unsupported-transform"
            ));
            continue;
        };
        // Bound both the native decoder and the BMP transfer, even if a
        // container associates a second full-size image as a thumbnail.
        if upright.width.max(upright.height) > LOUPE_EDGE {
            continue;
        }
        let item = Item {
            id,
            upright,
            primary: size,
            turn,
            padding,
        };
        if request.is_none_or(|request| item.qualifies(request)) {
            candidates.push(item);
        }
    }
    let policy = request.map_or_else(
        || CandidatePolicy::loupe(size),
        |r| CandidatePolicy::thumbnail(size, r.max_size, r.allow_interim),
    );
    policy.rank(&mut candidates, |item| (item.upright, 0));
    if candidates.is_empty() {
        trace(format_args!("heif fallback=no-qualified-item"));
    }
    candidates
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_selection_checks_requested_sampling_before_decode() {
        let mut item = Item {
            id: 8,
            primary: (4672, 7008).into(),
            upright: (1046, 1600).into(),
            turn: 3,
            padding: None,
        };
        let request = MediaRequest::full_frame(item.primary, 1600);
        assert!(!item.qualifies(request));
        assert!(item.qualifies(MediaRequest {
            detail: crate::DetailRequirement::Display {
                min_long_edge: 1600
            },
            ..request
        }));
        item.upright = (1200, 1800).into();
        assert!(item.qualifies(request));
        assert!(!item.qualifies(MediaRequest {
            detail: crate::DetailRequirement::NativeDetail,
            ..request
        }));
    }

    #[test]
    fn undersized_thumbnail_fallback_requires_interim_permission() {
        let item = Item {
            id: 9,
            primary: (4000, 3000).into(),
            upright: (320, 240).into(),
            turn: 0,
            padding: None,
        };
        let mut request = MediaRequest::full_frame(item.primary, 512);
        assert!(!item.qualifies(request));
        request.allow_interim = true;
        assert!(item.qualifies(request));
        let decoded = item
            .preview(DynamicImage::new_rgb8(320, 240), request, "libheif")
            .unwrap();
        assert_eq!(decoded.image.width(), 320);
        assert!(
            item.preview(DynamicImage::new_rgb8(240, 320), request, "libheif")
                .is_none()
        );
    }
}
