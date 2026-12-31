//! Camera-rendered HEVC inside RAW. Keep the full grid separate from the
//! quick preview, even when both are encoded to sRGB JPEG for the cache.
use super::planner::LARGEST_EMBEDDED_JPEG_TARGET;
use crate::{
    MediaError,
    backends::libjpeg::stitch::encode_cache_rgb_with_profile,
    cache::{ArtifactPresentation, CacheRequest, ImageOrigin},
    control::CancellationToken,
    decode_control::{DecodePriority, acquire_decode, acquire_raw_full_decode},
    formats::raw::hdr::Picture,
    media_input::MediaInput,
    pipeline::{
        artifact::{ArtifactCache, applied_srgb, duration_ms},
        input::check_cancelled,
        pixels::{fit, orient},
    },
    policy::RAW_THUMBNAIL,
    types::{
        ArtifactFacts, ByteIntegrity, DisplayDimensions, EncodedDimensions, ImageOperation,
        PreviewDiagnostics, PreviewResult, RenderLevel,
    },
};
use image::metadata::Orientation;
use std::{path::Path, time::Instant};

#[cfg(target_os = "macos")]
const GRID: &str = "raw-canon-pq-grid-v1";
#[cfg(windows)]
const GRID: &str = "raw-canon-pq-ffmpeg-grid-v1";

pub(super) struct Candidate<'a> {
    path: &'a Path,
    input: MediaInput,
    picture: Picture,
    level: RenderLevel,
    orientation: Orientation,
    facts: ArtifactFacts,
    opened: Instant,
    probe_ms: u64,
}

pub(super) fn full(
    path: &Path,
    artifacts: &ArtifactCache,
    embedded: &CacheRequest,
    priority: DecodePriority,
    cancellation: &CancellationToken,
) -> Result<Option<PreviewResult>, MediaError> {
    use crate::{cache::ArtifactRequirement, pipeline::artifact::applied_srgb_requirement};
    if Picture::for_path(path, true).is_none() {
        return Ok(None);
    }
    let request = CacheRequest {
        artifact: ArtifactRequirement::ExactVariant {
            origin: ImageOrigin::EmbeddedPreview,
            target: GRID.into(),
        },
        presentation: applied_srgb_requirement(),
        ..embedded.clone()
    };
    let level = RenderLevel::Full;
    if let Some(result) = artifacts.lookup(&request, level)? {
        return Ok(Some(result));
    }
    check_cancelled(cancellation)?;
    let Some(candidate) = Candidate::open(path, &request, level)? else {
        return Ok(None);
    };
    // A full grid must not hold up an independent thumbnail request.
    optional(artifacts.coordinate_work(
        &request,
        level,
        GRID,
        || cancellation.is_cancelled(),
        |generation| candidate.publish(artifacts, &request, generation, priority, cancellation),
    ))
}

fn optional(
    result: Result<PreviewResult, MediaError>,
) -> Result<Option<PreviewResult>, MediaError> {
    match result {
        Err(MediaError::UnqualifiedFrameRepresentation) => Ok(None),
        other => other.map(Some),
    }
}

impl<'a> Candidate<'a> {
    pub(super) fn open(
        path: &'a Path,
        request: &CacheRequest,
        level: RenderLevel,
    ) -> Result<Option<Self>, MediaError> {
        let Some(picture) = Picture::for_path(path, level == RenderLevel::Full) else {
            return Ok(None);
        };
        let opened = Instant::now();
        let input = MediaInput::open_for_revision(path, &request.source_revision)?;
        Ok(Self::probe(path, input, picture, level, request, opened))
    }

    fn probe(
        path: &'a Path,
        input: MediaInput,
        picture: Picture,
        level: RenderLevel,
        request: &CacheRequest,
        opened: Instant,
    ) -> Option<Self> {
        let (id, size, orientation) = picture.probe(&input)?;
        let reference = DisplayDimensions(input.raw_dimensions().ok()?);
        let facts = crate::media_source::source_facts(
            ImageOrigin::EmbeddedPreview,
            id.into(),
            size,
            orientation.to_exif(),
            reference,
        );
        let display = facts.display_dimensions.0;
        if !crate::preview_aspect_matches(
            (display.width, display.height),
            (reference.0.width, reference.0.height),
        ) || !request.detail.accepts(facts.display_dimensions, false)
        {
            return None;
        }
        Some(Self {
            path,
            input,
            picture,
            level,
            orientation,
            facts,
            opened,
            probe_ms: duration_ms(opened),
        })
    }

    pub(super) fn preview(
        self,
        artifacts: &ArtifactCache,
        request: &CacheRequest,
        generation: u64,
        priority: DecodePriority,
        cancellation: &CancellationToken,
    ) -> Result<Option<PreviewResult>, MediaError> {
        optional(self.publish(artifacts, request, generation, priority, cancellation))
    }

    fn publish(
        self,
        artifacts: &ArtifactCache,
        request: &CacheRequest,
        generation: u64,
        priority: DecodePriority,
        cancellation: &CancellationToken,
    ) -> Result<PreviewResult, MediaError> {
        let queued = Instant::now();
        let cancelled = || cancellation.is_cancelled();
        let permit = if self.level == RenderLevel::Full {
            acquire_raw_full_decode(priority, &cancelled)?
        } else {
            acquire_decode(self.level, priority, &cancelled)?
        };
        let queue_wait_ms = duration_ms(queued);
        check_cancelled(cancellation)?;
        let data = self.input.bytes();
        cancellation.start_decode();
        let decoding = Instant::now();
        let decoded = self.picture.decode(data, || cancellation.is_cancelled());
        let decode_ms = duration_ms(decoding);
        check_cancelled(cancellation)?;
        let (mut image, backend) = match decoded {
            Ok(image) => image,
            Err(err @ (MediaError::Cancelled | MediaError::ResourceBudgetExhausted { .. })) => {
                return Err(err);
            }
            Err(_) => return Err(MediaError::UnqualifiedFrameRepresentation),
        };
        let mut facts = self.facts;
        if facts.encoded_dimensions != EncodedDimensions((image.width(), image.height()).into()) {
            return Err(MediaError::UnqualifiedFrameRepresentation);
        }
        facts.processing.extend([
            ImageOperation::Decode {
                backend: backend.into(),
            },
            ImageOperation::ColorConvert {
                target: "sRGB".into(),
            },
        ]);
        orient(&mut image, &mut facts, self.orientation);
        let target = match self.level {
            RenderLevel::Thumbnail => {
                image = fit(image, 512);
                facts.resize(DisplayDimensions((image.width(), image.height()).into()));
                RAW_THUMBNAIL
            }
            RenderLevel::Preview => LARGEST_EMBEDDED_JPEG_TARGET,
            RenderLevel::Full => GRID,
        };
        let encoding = Instant::now();
        let mut bytes = Vec::new();
        let profile = lcms2::Profile::new_srgb()
            .icc()
            .map_err(|e| MediaError::Color(e.to_string()))?;
        encode_cache_rgb_with_profile(
            &image.into_rgb8(),
            95,
            &mut bytes,
            &|| cancellation.is_cancelled(),
            &profile,
        )?;
        // The encoder consumed the last pixels. Geometry can wait for the
        // source mapping without blocking the next foreground decode.
        drop(permit);
        let encode_ms = duration_ms(encoding);
        check_cancelled(cancellation)?;
        facts.exif_orientation = 1;
        facts.encoded_dimensions = EncodedDimensions(facts.display_dimensions.0);
        facts.byte_integrity = ByteIntegrity::Reencoded;
        facts.processing.push(ImageOperation::Encode {
            format: "jpeg".into(),
        });
        let geometry = super::camera_geometry(self.path, request, &facts)?;
        check_cancelled(cancellation)?;
        let mut result = artifacts.publish(
            bytes.into(),
            facts,
            ArtifactPresentation {
                geometry,
                ..applied_srgb()
            },
            target.into(),
            self.level,
            generation,
            request,
        )?;
        // Only this producer did the work. Don't persist its timing on cache hits.
        result.diagnostics = Some(PreviewDiagnostics {
            backend: Some(backend.into()),
            probe_ms: Some(self.probe_ms),
            queue_wait_ms: Some(queue_wait_ms),
            decode_ms: Some(decode_ms),
            encode_ms: Some(encode_ms),
            total_ms: Some(duration_ms(self.opened)),
            ..Default::default()
        });
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::MediaSatisfaction;

    #[test]
    fn only_unavailable_representations_fall_back() {
        assert!(
            optional(Err(MediaError::UnqualifiedFrameRepresentation))
                .unwrap()
                .is_none()
        );
        for error in [
            MediaError::Cancelled,
            MediaError::StaleSourceRevision,
            MediaError::StaleCacheGeneration,
        ] {
            assert!(optional(Err(error)).is_err());
        }
    }

    #[test]
    #[ignore = "requires the pinned HDR fixtures and native HEVC decoder"]
    fn hdr_preview_and_grid_retain_distinct_cache_identities() {
        check("DSC_0090.NEF", "nikon-hlg-preview");
        check("AJKC0638.CR3", "canon-pq-preview");
    }

    #[test]
    #[ignore = "requires AJKL0637.CR3 and native HEVC decoding"]
    fn canon_pq_preview_and_grid_retain_distinct_cache_identities() {
        check("AJKL0637.CR3", "canon-pq-preview");
    }

    fn check(name: &str, id: &str) {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cameras");
        let cache = tempfile::tempdir().unwrap();
        let token = CancellationToken::default();

        let path = root.join(name);
        let load = |level| {
            super::super::preview(
                &path,
                cache.path(),
                level,
                DecodePriority::Foreground,
                false,
                &token,
            )
            .unwrap()
        };
        let thumb = load(RenderLevel::Thumbnail);
        assert_eq!((thumb.width, thumb.height), (512, 341));
        assert_eq!(thumb.image_facts.unwrap().source.candidate_id, id);
        let quick = load(RenderLevel::Preview);
        assert_eq!((quick.width, quick.height), (1620, 1080));
        let facts = quick.image_facts.unwrap();
        let diag = quick.diagnostics.unwrap();
        assert!(facts.processing.iter().any(|step| matches!(step,
            ImageOperation::Decode { backend } if Some(backend) == diag.backend.as_ref()
        )));
        assert!(diag.source_wait_ms.is_some());
        assert!(
            diag.probe_ms.unwrap()
                + diag.queue_wait_ms.unwrap()
                + diag.decode_ms.unwrap()
                + diag.encode_ms.unwrap()
                <= diag.total_ms.unwrap()
        );
        assert_eq!(facts.source.candidate_id, id);
        assert!(facts.is_consistent() && !facts.native_detail());
        assert_eq!(facts.exif_orientation, 1);
        assert_eq!(facts.byte_integrity, ByteIntegrity::Reencoded);
        assert_eq!(quick.satisfaction, Some(MediaSatisfaction::Satisfied));
        if name.ends_with("CR3") {
            #[cfg(windows)]
            assert!(facts.processing.iter().any(|step| matches!(step,
                ImageOperation::Decode { backend } if backend == "libheif / Canon PQ"
            )));
            for _ in 0..2 {
                let grid = load(RenderLevel::Full);
                assert_eq!((grid.width, grid.height), (5472, 3648));
                assert_eq!(grid.satisfaction, Some(MediaSatisfaction::Satisfied));
                let facts = grid.image_facts.unwrap();
                assert_eq!(facts.source.candidate_id, "canon-pq-grid");
                assert!(facts.is_consistent() && !facts.native_detail());
            }
        }
        let warm = load(RenderLevel::Preview);
        assert!(
            warm.diagnostics
                .as_ref()
                .is_none_or(|d| d.decode_ms.is_none() && d.total_ms.is_none())
        );
        assert_eq!(warm.path, quick.path);
        assert_eq!(warm.image_facts.unwrap().source.candidate_id, id);
        if name.ends_with("NEF") {
            #[cfg(windows)]
            assert_eq!(diag.backend.as_deref(), Some("libheif / Nikon HLG"));
            assert!(Picture::for_path(&path, true).is_none());
        }
    }

    #[test]
    #[ignore = "requires the ordinary 3382 CR3 fixture"]
    fn ordinary_cr3_has_no_pq_candidate() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cameras");
        let cache = tempfile::tempdir().unwrap();
        let path = root.join("3382.CR3");
        let artifacts = ArtifactCache::new(&path, cache.path()).unwrap();
        let request = super::super::planner::largest_preview_request(&artifacts);
        assert!(
            Candidate::open(&path, &request, RenderLevel::Preview)
                .unwrap()
                .is_none()
        );
    }
}
