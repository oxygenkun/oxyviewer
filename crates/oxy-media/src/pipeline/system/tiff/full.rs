//! Native Loupe delivery of the primary Nikon strip. The verified camera
//! preview identifies eligible selections, but supplies no Full pixels.
use super::{CAMERA_ID, EDGE, reservation};
use crate::{
    MediaError, PixelDimensions, SourceRevision,
    control::CancellationToken,
    decode_control::{self, DecodePriority},
    media_input::MediaInput,
    pipeline::input::check_cancelled,
    types::{
        AssetKind, ByteIntegrity, ImageOperation, ImageOrigin, MediaSatisfaction, PreviewKind,
        PreviewResult, RenderLevel, Sampling,
    },
};
use image::{Frame, RgbaImage};
use lcms2::{PixelFormat, Transform};
use std::path::{Path, PathBuf};

const TILE: u32 = 1024;

fn supported(size: PixelDimensions) -> bool {
    matches!((size.width, size.height), (8256, 5504) | (6048, 4024))
}

/// One selected Full worker owns the color transform. Reuse the selection's
/// mapping during reads and retain only the validated offset between tiles.
pub struct TiffFull {
    path: PathBuf,
    source: SourceRevision,
    size: PixelDimensions,
    offset: usize,
    transform: Option<Transform<u8, u8>>,
    cancellation: CancellationToken,
    cost: usize,
}

impl TiffFull {
    /// Bind Full to the revision of a complete, unchanged camera Preview.
    /// Older cache entries wrapped the same decoded samples in PNG.
    pub fn preview_revision(result: &PreviewResult) -> Option<&str> {
        let facts = result.image_facts.as_ref()?;
        let source = &facts.source;
        if result.render_level != RenderLevel::Preview
            || result.satisfaction != Some(MediaSatisfaction::Satisfied)
            || result.kind != PreviewKind::Embedded
            || result.geometry.is_some()
            || (result.width, result.height) != (EDGE, 1080)
            || !facts.is_consistent()
            || source.origin != ImageOrigin::EmbeddedPreview
            || source.candidate_id != CAMERA_ID
            || source.revision_id.is_empty()
            || source.exif_orientation != 1
            || facts.exif_orientation != 1
            || source.encoded_dimensions != Some(facts.encoded_dimensions)
            || facts.display_dimensions.0 != (result.width, result.height).into()
            || !supported(facts.detail.reference_dimensions.0)
            || !facts.detail.covers_reference()
            || facts.detail.sampled_dimensions != facts.display_dimensions
            || facts.detail.sampling != Sampling::Native
        {
            return None;
        }
        match (facts.byte_integrity, facts.processing.as_slice()) {
            (ByteIntegrity::SourcePayload, [])
            | (ByteIntegrity::MetadataAdjusted, [ImageOperation::MetadataEdit]) => {}
            (
                ByteIntegrity::Reencoded,
                [
                    ImageOperation::Decode { backend },
                    ImageOperation::Encode { format },
                ],
            ) if backend == "libjpeg" && format == "png" => {}
            _ => return None,
        }
        Some(&source.revision_id)
    }

    /// Probe the primary directory again against the admitted revision.
    /// Unsupported layouts continue through the ordinary Full pipeline.
    pub fn open(
        path: &Path,
        source: &SourceRevision,
        cancellation: &CancellationToken,
    ) -> Result<Option<Self>, MediaError> {
        check_cancelled(cancellation)?;
        if AssetKind::from_path(path) != Some(AssetKind::Tiff) {
            return Ok(None);
        }
        // Charge the entire mapping, profile workspace and one in-place tile.
        let cost =
            reservation(source, RenderLevel::Full)?.saturating_add((TILE * TILE * 4) as usize);
        if cost > decode_control::CONVERSION_BYTES {
            return Ok(None);
        }
        let _permit =
            decode_control::acquire_conversion(DecodePriority::Foreground, cost, &|| {
                cancellation.is_cancelled()
            })?;
        cancellation.start_source();
        let input = MediaInput::open_for_revision(path, source)?;
        check_cancelled(cancellation)?;
        let Some(frame) = crate::formats::tiff::probe(input.bytes()) else {
            return Ok(None);
        };
        // The Nikon parser checks the model, MakerNote layout, color tags and
        // preview headers in addition to the single uncompressed RGB strip.
        if frame.orientation != 1 || frame.preview.is_none() || !supported(frame.encoded.0) {
            return Ok(None);
        }
        let offset = input
            .bytes()
            .subslice_range(frame.rgb)
            .ok_or(MediaError::InvalidMediaRequest)?
            .start;
        let transform = frame
            .icc
            .map(|icc| crate::preview_pixels::srgb_transform(icc, PixelFormat::RGBA_8))
            .transpose()?;
        if SourceRevision::observe(path)? != *source {
            return Err(MediaError::StaleSourceRevision);
        }
        check_cancelled(cancellation)?;
        Ok(Some(Self {
            path: path.to_owned(),
            source: source.clone(),
            size: frame.encoded.0,
            offset,
            transform,
            cancellation: cancellation.clone(),
            cost,
        }))
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.size.width, self.size.height)
    }

    /// Deliver one opaque, upright tile. Both mapping access and conversion
    /// finish before the caller can block on a full delivery channel.
    pub fn bgra_frame(
        &self,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        cancelled: impl Fn() -> bool,
    ) -> Result<Frame, MediaError> {
        if !(1..=TILE).contains(&width)
            || !(1..=TILE).contains(&height)
            || x.checked_add(width).is_none_or(|end| end > self.size.width)
            || y.checked_add(height)
                .is_none_or(|end| end > self.size.height)
        {
            return Err(MediaError::InvalidMediaRequest);
        }
        let stopped = || self.cancellation.is_cancelled() || cancelled();
        let _permit =
            decode_control::acquire_conversion(DecodePriority::Foreground, self.cost, &stopped)?;
        let input = MediaInput::open_for_revision(&self.path, &self.source)?;
        let mut pixels = RgbaImage::new(width, height);
        // Source bounds and strip length were proven for this exact mapping
        // revision at open. Limit the interval between cancellation checks.
        for (row, output) in pixels
            .as_mut()
            .chunks_exact_mut(width as usize * 4)
            .enumerate()
        {
            if row.is_multiple_of(64) && stopped() {
                return Err(MediaError::Cancelled);
            }
            let pixel = (y as usize + row) * self.size.width as usize + x as usize;
            let start = self.offset + pixel * 3;
            let rgb = &input.bytes()[start..start + width as usize * 3];
            for (&[r, g, b], out) in rgb
                .as_chunks::<3>()
                .0
                .iter()
                .zip(output.as_chunks_mut::<4>().0)
            {
                *out = [r, g, b, 255];
            }
        }
        if let Some(transform) = &self.transform {
            for band in pixels.as_mut().chunks_mut(4 * 256 * 1024) {
                if stopped() {
                    return Err(MediaError::Cancelled);
                }
                transform.transform_in_place(band);
            }
        }
        let tile = crate::into_bgra_frame(pixels);
        if stopped() {
            return Err(MediaError::Cancelled);
        }
        if SourceRevision::observe(&self.path)? != self.source {
            return Err(MediaError::StaleSourceRevision);
        }
        if stopped() {
            return Err(MediaError::Cancelled);
        }
        Ok(tile)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{DisplayDimensions, EncodedDimensions, PreviewPriority};
    use std::fs;

    #[test]
    fn tiff_full_requires_a_matching_unmodified_camera_preview() {
        let mut facts = crate::media_source::source_facts(
            ImageOrigin::EmbeddedPreview,
            CAMERA_ID.into(),
            EncodedDimensions((EDGE, 1080).into()),
            1,
            DisplayDimensions((8256, 5504).into()),
        );
        facts.source.revision_id = "current".into();
        facts.byte_integrity = ByteIntegrity::SourcePayload;
        let mut preview = PreviewResult {
            image_facts: Some(facts),
            geometry: None,
            path: PathBuf::new(),
            width: EDGE,
            height: 1080,
            kind: PreviewKind::Embedded,
            render_level: RenderLevel::Preview,
            resource: None,
            satisfaction: Some(MediaSatisfaction::Satisfied),
            persistence: None,
            diagnostics: None,
        };
        assert_eq!(TiffFull::preview_revision(&preview), Some("current"));
        preview.render_level = RenderLevel::Full;
        assert!(TiffFull::preview_revision(&preview).is_none());
        preview.render_level = RenderLevel::Preview;
        let facts = preview.image_facts.as_mut().unwrap();
        facts.byte_integrity = ByteIntegrity::Reencoded;
        facts.processing = vec![
            ImageOperation::Decode {
                backend: "libjpeg".into(),
            },
            ImageOperation::Encode {
                format: "png".into(),
            },
        ];
        assert_eq!(TiffFull::preview_revision(&preview), Some("current"));
        preview
            .image_facts
            .as_mut()
            .unwrap()
            .source
            .exif_orientation = 2;
        assert!(TiffFull::preview_revision(&preview).is_none());
        let facts = preview.image_facts.as_mut().unwrap();
        facts.source.exif_orientation = 1;
        facts.source.candidate_id = "other".into();
        assert!(TiffFull::preview_revision(&preview).is_none());
    }

    #[test]
    fn tiff_full_checks_bounds_cancellation_and_replaced_source() {
        let scratch = tempfile::tempdir().unwrap();
        let path = scratch.path().join("sample.tif");
        let mut data = vec![0; 8 + 3 * 1025 * 2];
        data[8 + 3 * 1024..8 + 3 * 1025].copy_from_slice(&[9, 10, 11]);
        data[8 + 3 * 2049..].copy_from_slice(&[20, 21, 22]);
        fs::write(&path, &data).unwrap();
        let source = SourceRevision::observe(&path).unwrap();
        let token = CancellationToken::default();
        assert!(TiffFull::open(&path, &source, &token).unwrap().is_none());
        // Supply a tiny synthetic strip to exercise the reader in isolation.
        let full = TiffFull {
            path: path.clone(),
            source,
            size: (1025, 2).into(),
            offset: 8,
            transform: None,
            cancellation: token.clone(),
            cost: 1024 * 1024,
        };
        let tile = full.bgra_frame(1024, 0, 1, 2, || false).unwrap();
        assert_eq!(tile.buffer().as_raw(), &[11, 10, 9, 255, 22, 21, 20, 255]);
        for (x, y, w, h) in [
            (0, 0, 0, 1),
            (0, 0, 1025, 1),
            (u32::MAX, 0, 1, 1),
            (0, 1, 1, 2),
        ] {
            assert!(matches!(
                full.bgra_frame(x, y, w, h, || false),
                Err(MediaError::InvalidMediaRequest)
            ));
        }
        assert!(matches!(
            full.bgra_frame(0, 0, 1, 1, || true),
            Err(MediaError::Cancelled)
        ));
        fs::rename(&path, scratch.path().join("old.tif")).unwrap();
        fs::write(&path, data).unwrap();
        assert!(matches!(
            full.bgra_frame(0, 0, 1, 1, || false),
            Err(MediaError::StaleSourceRevision)
        ));
        assert!(matches!(
            TiffFull::open(&path, &full.source, &token),
            Err(MediaError::StaleSourceRevision)
        ));
        token.cancel();
        assert!(matches!(
            full.bgra_frame(0, 0, 1, 1, || false),
            Err(MediaError::Cancelled)
        ));
        assert!(matches!(
            TiffFull::open(&path, &full.source, &token),
            Err(MediaError::Cancelled)
        ));
    }

    #[test]
    #[ignore = "requires Nikon TIFF fixtures and exclusive conversion slots (--test-threads=1)"]
    fn publishing_a_d850_thumbnail_leaves_room_for_a_z6_strip() {
        use crate::ResourceLeaseEvent;
        use std::{cell::Cell, time::Duration};

        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cameras");
        let selected = root.join("nikon_z_6.tif");
        let neighbor = root.join("nikon_d850.tif");
        let token = CancellationToken::default();
        let revision = SourceRevision::observe(&selected).unwrap();
        let full = TiffFull::open(&selected, &revision, &token)
            .unwrap()
            .unwrap();
        let source = SourceRevision::observe(&neighbor).unwrap();
        let peak = reservation(&source, RenderLevel::Thumbnail).unwrap();
        assert!(peak + full.cost > decode_control::CONVERSION_BYTES);

        // Observe the actual handoff on this worker without blocking the registry.
        thread_local! {
            static AT_PUBLICATION: Cell<Option<(usize, usize)>> = const { Cell::new(None) };
        }
        let registry = crate::shared_resource_registry();
        assert!(registry.observe_leases(|_, event| {
            if matches!(event, ResourceLeaseEvent::Published(_)) && AT_PUBLICATION.get().is_some() {
                AT_PUBLICATION.set(decode_control::conversion_usage());
            }
        }));
        let cache = tempfile::tempdir().unwrap();
        AT_PUBLICATION.set(Some((0, 0)));
        let preview = crate::preview_for_app_with_completion(
            &neighbor,
            cache.path(),
            RenderLevel::Thumbnail,
            PreviewPriority::Preload,
            AssetKind::Tiff,
            &token,
        )
        .unwrap();
        let (slots, retained) = AT_PUBLICATION.take().unwrap();
        let id = preview.result.resource.unwrap().resource_id;
        let lease = registry.resolve(&id).unwrap();
        registry.release(&id);
        let expected = source.size_bytes as usize + registry.materialize(&lease).unwrap().len();
        drop(lease);
        for completion in preview.completions {
            completion.recv_timeout(Duration::from_secs(2)).unwrap();
        }
        assert_eq!((slots, retained), (1, expected));
        assert!(retained + full.cost <= decode_control::CONVERSION_BYTES);
    }

    #[test]
    #[ignore = "requires Nikon D850 and Z6 camera TIFF fixtures"]
    fn tiff_full_matches_every_camera_png_tile() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cameras");
        for (name, size) in [
            ("nikon_d850.tif", (8256, 5504)),
            ("nikon_z_6.tif", (6048, 4024)),
        ] {
            let path = root.join(name);
            let scratch = tempfile::tempdir().unwrap();
            let scope = crate::MediaReadScope::for_path(&path).unwrap();
            let source = SourceRevision::observe(&path).unwrap();
            let token = CancellationToken::default();
            let preview = crate::preview(
                &path,
                scratch.path(),
                RenderLevel::Preview,
                PreviewPriority::Loupe,
                AssetKind::Tiff,
                &token,
            )
            .unwrap();
            assert_eq!(
                TiffFull::preview_revision(&preview),
                Some(source.revision_id.as_str())
            );
            let full = TiffFull::open(&path, &source, &token).unwrap().unwrap();
            assert_eq!(full.dimensions(), size);

            // This separate Full producer needs the same conversion budget.
            // The open native session must release its permit between calls.
            let png = crate::pipeline::system::preview(
                &path,
                scratch.path(),
                RenderLevel::Full,
                DecodePriority::Foreground,
                false,
                &token,
            )
            .unwrap();
            let bytes = fs::read(&png.path).unwrap();
            assert_eq!(
                image::guess_format(&bytes).unwrap(),
                image::ImageFormat::Png
            );
            let expected = crate::full_artifact_source(&bytes, &png, || false).unwrap();
            assert_eq!(expected.dimensions(), size);
            for y in (0..size.1).step_by(TILE as usize) {
                for x in (0..size.0).step_by(TILE as usize) {
                    let (w, h) = (TILE.min(size.0 - x), TILE.min(size.1 - y));
                    let reference = expected.bgra_frame(x, y, w, h).unwrap();
                    let actual = full.bgra_frame(x, y, w, h, || false).unwrap();
                    assert!(actual.buffer() == reference.buffer(), "{name} tile {x},{y}");
                }
            }
            assert_eq!(scope.content_opens(), 1);
        }
    }
}
