//! HSP stores its camera-rendered SDR view separately from the HLG primary.
//! Keep the primary canvas for coverage and never promote the JPEG to Full.
#[cfg(any(target_os = "macos", windows))]
use crate::pipeline::artifact::NativeStage;
use crate::{
    MediaError, SourceRevision,
    backends::libjpeg,
    control::CancellationToken,
    decode_control::DecodePriority,
    formats::{hsp, jpeg},
    media_input::MediaInput,
    pipeline::{input::MediaPixels, jpeg_transform, pixels},
    types::EncodedDimensions,
};
use std::path::Path;

pub(super) const EDGE: u32 = 1620;
const PREVIEW: EncodedDimensions = EncodedDimensions(crate::types::PixelDimensions {
    width: EDGE,
    height: 1080,
});

pub(super) fn cost(bytes: u64) -> Result<usize, MediaError> {
    pixels::estimate(PREVIEW.0, 24, bytes)
}

// The probe verifies a 1620 × 1080 camera JPEG. At native size the streaming
// PNG needs an RGBA plane and three output/growth planes, plus 2 B/px margin.
// A 512 thumbnail uses half IDCT. Even multi-scan coefficients are gone
// before the 810 × 540 RGB resize, and the whole-buffer PNG encoder sees
// at most 512² pixels. Both retain the mapping and ordinary 16 MiB scratch.
pub(super) fn preview_cost(bytes: u64) -> Result<usize, MediaError> {
    pixels::estimate(PREVIEW.0, 18, bytes)
}

pub(super) fn encode_preview(
    image: image::DynamicImage,
    profile: Option<Vec<u8>>,
    cancellation: &CancellationToken,
) -> Result<Vec<u8>, MediaError> {
    use crate::pipeline::input::check_cancelled;
    use std::{borrow::Cow, io::Write};

    check_cancelled(cancellation)?;
    let rgba = image.into_rgba8();
    let mut info = png::Info::with_size(rgba.width(), rgba.height());
    info.color_type = png::ColorType::Rgba;
    info.icc_profile = profile.map(Cow::Owned);
    let error = |e: png::EncodingError| MediaError::CacheArtifact(e.to_string());
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::with_info(&mut bytes, info).map_err(error)?;
    encoder.set_compression(png::Compression::Fast);
    encoder.set_filter(png::Filter::Adaptive);
    let mut writer = encoder.write_header().map_err(error)?;
    // Stream IDAT chunks straight into the publication buffer. A whole
    // compressed plane plus an uncompressed fallback would exceed the estimate.
    let mut stream = writer.stream_writer_with_size(64 * 1024).map_err(error)?;
    for chunk in rgba.as_raw().chunks(64 * 1024) {
        check_cancelled(cancellation)?;
        stream.write_all(chunk)?;
    }
    stream.finish().map_err(error)?;
    writer.finish().map_err(error)?;
    check_cancelled(cancellation)?;
    Ok(bytes)
}

pub(super) fn decode(
    path: &Path,
    source: &SourceRevision,
    target: u32,
    cancellation: &CancellationToken,
) -> Result<MediaPixels, MediaError> {
    cancellation.start_source();
    let input = MediaInput::open_for_revision(path, source)?;
    let frame = hsp::probe(input.bytes()).ok_or(MediaError::UnqualifiedFrameRepresentation)?;
    let mut primary = jpeg::Header {
        encoded_dimensions: Some(frame.encoded),
        ..Default::default()
    };
    primary.exif.orientation = Some(frame.orientation.into());
    let mut decoded = jpeg_transform::decode_frame(
        frame.jpeg,
        &primary,
        Some(&frame.header),
        libjpeg::plan_decode(PREVIEW, target),
        target,
        cancellation,
    )?;
    decoded.facts.source.candidate_id = "hsp-ifd2".into();
    pixels::finish(
        decoded.image,
        decoded.facts,
        source,
        decoded.presentation.color,
        decoded.profile,
        target,
        cancellation,
    )
}

#[cfg(not(any(target_os = "macos", windows)))]
pub(super) fn full(
    _path: &Path,
    _cache_dir: &Path,
    _priority: DecodePriority,
    _cancellation: &CancellationToken,
) -> Result<crate::types::PreviewResult, MediaError> {
    Err(MediaError::NativeDecoderUnavailable)
}

#[cfg(target_os = "macos")]
fn transcode_frame(
    frame: &hsp::Frame<'_>,
    destination: &Path,
    priority: DecodePriority,
    cost: usize,
    stage: Option<&NativeStage>,
    cancelled: &impl Fn() -> bool,
    start_decode: impl FnOnce(),
) -> Result<(), MediaError> {
    use crate::backends::apple_image_io::JpegWriter;

    // Never wait for one resource while holding the other. If ImageIO is
    // busy, sleep on its cancellable lock and rejoin at the original priority.
    let (_permit, writer) = loop {
        let permit = crate::decode_control::acquire_conversion(priority, cost, cancelled)?;
        if let Some(writer) = JpegWriter::try_acquire() {
            break (permit, writer);
        }
        drop(permit);
        drop(JpegWriter::acquire(cancelled)?);
    };
    if cancelled() {
        return Err(MediaError::Cancelled);
    }
    let wrapped = hsp::heif::wrap(frame).ok_or(MediaError::UnqualifiedFrameRepresentation)?;
    if cancelled() {
        return Err(MediaError::Cancelled);
    }
    // Leave time for a cancelled neighbor's handoff. A foreground draw
    // cannot offer its result, nor can a neighbor whose receiver has left.
    start_decode();
    writer.transcode_hsp(&wrapped, destination, &|| {
        cancelled()
            && (priority == DecodePriority::Foreground
                || stage.is_some_and(NativeStage::receiver_left))
    })
}

#[cfg(windows)]
fn transcode_frame(
    frame: &hsp::Frame<'_>,
    destination: &Path,
    priority: DecodePriority,
    cost: usize,
    stage: Option<(&NativeStage, u64)>,
    cancelled: &impl Fn() -> bool,
    start_decode: impl FnOnce(),
) -> Result<(), MediaError> {
    use crate::backends::ffmpeg_heif::hdr;
    use std::{
        cell::OnceCell,
        time::{Duration, Instant},
    };

    let _permit = crate::decode_control::acquire_conversion(priority, cost, cancelled)?;
    let wrapped = hsp::heif::wrap(frame).ok_or(MediaError::UnqualifiedFrameRepresentation)?;
    if cancelled() {
        return Err(MediaError::Cancelled);
    }
    // With no drawable thumbnail, the selected Full waits for the SDR
    // preview (123 ms in the S5 trace). Bound that gap, but stop promptly
    // once an actual receiver leaves.
    let retired = OnceCell::new();
    let stop = || {
        cancelled()
            && (priority == DecodePriority::Foreground
                || stage.is_none_or(|(s, generation)| {
                    s.receiver_left()
                        || (retired.get_or_init(Instant::now).elapsed()
                            >= Duration::from_millis(200)
                            && !s.has_recipient(generation))
                }))
    };
    let size = frame.encoded.to_display(frame.orientation).0;
    start_decode();
    let image = hdr::decode_hsp(
        &wrapped,
        (size.width, size.height),
        frame.orientation,
        &stop,
    )?;
    drop(wrapped);
    let profile = lcms2::Profile::new_srgb()
        .icc()
        .map_err(|e| MediaError::Color(e.to_string()))?;
    let mut file = std::fs::File::create(destination)?;
    libjpeg::stitch::encode_cache_rgba_with_profile(&image.into_rgba8(), &mut file, &stop, &profile)
}

#[cfg(any(target_os = "macos", windows))]
pub(super) fn full(
    path: &Path,
    cache_dir: &Path,
    priority: DecodePriority,
    cancellation: &CancellationToken,
) -> Result<crate::types::PreviewResult, MediaError> {
    use crate::{
        cache::{ArtifactRequirement, DetailRequirement},
        pipeline::{
            artifact::{ArtifactCache, applied_srgb, applied_srgb_requirement},
            input::check_cancelled,
        },
        types::{ByteIntegrity, ImageOperation, ImageOrigin, RenderLevel},
    };

    #[cfg(target_os = "macos")]
    const TARGET: &str = "hsp-hlg-imageio-srgb-v1";
    #[cfg(windows)]
    const TARGET: &str = "hsp-hlg-ffmpeg-srgb-v1";
    let artifacts = ArtifactCache::new(path, cache_dir)?;
    let request = artifacts.request(
        DetailRequirement::NativeDetail,
        ArtifactRequirement::ExactVariant {
            origin: ImageOrigin::PrimaryImage,
            target: TARGET.into(),
        },
        applied_srgb_requirement(),
        false,
    );
    // Only an exact live app waiter can take the private JPEG after a
    // background transcode loses its selection during conversion.
    let stage = artifacts
        .publishes_to_app()
        .then(|| NativeStage::new(priority));
    artifacts.coordinate_staged_work(
        &request,
        RenderLevel::Full,
        TARGET,
        || cancellation.is_cancelled(),
        stage.as_ref(),
        |generation| {
            check_cancelled(cancellation)?;
            cancellation.start_source();
            let input = MediaInput::open_for_revision(path, &request.source_revision)?;
            let frame =
                hsp::probe(input.bytes()).ok_or(MediaError::UnqualifiedFrameRepresentation)?;
            let display = frame.encoded.to_display(frame.orientation);
            let (destination, origin_job) =
                if let Some(staged) = stage.as_ref().and_then(|s| s.take(generation)) {
                    artifacts.check_generation(generation)?;
                    (staged.output, staged.trace_job)
                } else {
                    // Reserve the encoded copy, decoded surface and sRGB raster
                    // only while producing the JPEG, after staging its output.
                    let cost = pixels::estimate(display.0, 8, frame.hevc.len() as u64)?;
                    let destination = artifacts.temporary_jpeg()?;
                    transcode_frame(
                        &frame,
                        &destination,
                        priority,
                        cost,
                        #[cfg(target_os = "macos")]
                        stage.as_ref(),
                        #[cfg(windows)]
                        stage.as_ref().map(|s| (s, generation)),
                        &|| cancellation.is_cancelled(),
                        || cancellation.start_decode(),
                    )?;
                    if cancellation.is_cancelled() {
                        if let Some(stage) = &stage {
                            stage.offer(generation, destination, cancellation.trace_job(), None);
                        }
                        return Err(MediaError::Cancelled);
                    }
                    (destination, None)
                };
            check_cancelled(cancellation)?;
            if image::image_dimensions(&destination)? != (display.0.width, display.0.height) {
                return Err(MediaError::UnqualifiedFrameRepresentation);
            }
            let mut facts = crate::media_source::source_facts(
                ImageOrigin::PrimaryImage,
                "hsp-hevc".into(),
                frame.encoded,
                frame.orientation,
                display,
            );
            facts.processing.push(ImageOperation::Decode {
                #[cfg(target_os = "macos")]
                backend: "Apple ImageIO".into(),
                #[cfg(windows)]
                backend: "FFmpeg / HSP HLG".into(),
            });
            if frame.orientation != 1 {
                facts.processing.push(ImageOperation::Orient {
                    exif: frame.orientation,
                });
            }
            facts.processing.push(ImageOperation::ColorConvert {
                target: "sRGB".into(),
            });
            facts.processing.push(ImageOperation::Encode {
                format: "jpeg".into(),
            });
            facts.encoded_dimensions = EncodedDimensions(display.0);
            facts.exif_orientation = 1;
            facts.byte_integrity = ByteIntegrity::Reencoded;
            let result = artifacts.publish_staged(
                destination,
                facts,
                applied_srgb(),
                TARGET.into(),
                RenderLevel::Full,
                generation,
                &request,
            )?;
            if let Some(job) = origin_job {
                cancellation.record_jpeg_reuse(crate::control::ReusedJpeg::Hsp(job));
            }
            Ok(result)
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires the S5 HSP fixture and exclusive conversion slots (--test-threads=1)"]
    fn hsp_full_waits_for_the_writer_without_reserving_conversion_space() {
        use crate::{backends::apple_image_io::JpegWriter, decode_control};
        use std::cell::Cell;

        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cameras/_PAN0301.HSP");
        let input = MediaInput::open(&path).unwrap();
        let frame = hsp::probe(input.bytes()).unwrap();
        let cost = pixels::estimate(frame.encoded.0, 8, frame.hevc.len() as u64).unwrap();
        let output = tempfile::Builder::new().suffix(".jpg").tempfile().unwrap();
        let entered = Cell::new(false);
        let run = |cancelled: &dyn Fn() -> bool| {
            transcode_frame(
                &frame,
                output.path(),
                DecodePriority::Background,
                cost,
                None,
                &cancelled,
                || assert!(!entered.replace(true)),
            )
        };

        // A different HEIF session owns ImageIO. Ignore cancellation checks
        // inside the admission mutex and stop on the next writer poll.
        let writer = JpegWriter::acquire(&|| false).unwrap();
        let waiting = Cell::new(None);
        let result = run(&|| {
            let Some(usage) = decode_control::conversion_usage() else {
                return false;
            };
            waiting.replace(Some(usage)).is_some()
        });
        drop(writer);
        assert!(matches!(result, Err(MediaError::Cancelled)));
        assert!(!entered.get());
        assert_eq!(output.as_file().metadata().unwrap().len(), 0);
        assert_eq!(decode_control::conversion_usage(), Some((0, 0)));
        assert_eq!(waiting.get(), Some((0, 0)), "HSP Full charge {cost}");

        // On retry, release the writer at its first poll. The last check
        // before ImageIO must see the original priority and the full charge.
        let writer = Cell::new(Some(JpegWriter::acquire(&|| false).unwrap()));
        let running = Cell::new(None);
        run(&|| {
            if let Some(usage) = decode_control::conversion_usage() {
                drop(writer.take());
                running.set(Some(usage));
            }
            false
        })
        .unwrap();
        assert_eq!(running.get(), Some((1, cost)));
        assert!(entered.get());
        assert_eq!(
            decode_control::LAST_CONVERSION_PRIORITY.take(),
            Some(DecodePriority::Background)
        );
        assert_eq!(decode_control::conversion_usage(), Some((0, 0)));
        assert_eq!(
            image::image_dimensions(output.path()).unwrap(),
            (5984, 4000)
        );
    }

    #[test]
    fn hsp_thumbnail_fits_the_camera_preview_workspace() {
        let edge = crate::delivery::THUMBNAIL_EDGE;
        let reduced = libjpeg::plan_decode(PREVIEW, edge).output.0;
        assert_eq!(reduced, (810, 540).into());
        let available = preview_cost(0).unwrap() - pixels::WORKSPACE_BYTES;
        // Even a multi-scan JPEG can retain all three coefficient planes.
        // Round the 8x8 block counts to whole MCUs (sampling factors 1..=4).
        let coefficients = 3 * 136 * (204 * 128 + size_of::<usize>());
        assert!(coefficients + 3 * 810 * 540 <= available);
        // The full-buffer encoder now sees only a bounded thumbnail.
        assert!(pixels::estimate((edge, edge).into(), 24, 0).unwrap() <= preview_cost(0).unwrap());
    }

    #[test]
    #[ignore = "requires two Panasonic S5 HSP files and exclusive conversion slots (--test-threads=1)"]
    fn hsp_thumbnail_fits_beside_another_s5_full() {
        use crate::{
            decode_control::{self, CONVERSION_BYTES, LAST_CONVERSION_PRIORITY},
            delivery::THUMBNAIL_EDGE,
            types::{AssetKind, PreviewPriority, RenderLevel},
        };
        use image::{ImageDecoder, codecs::png::PngDecoder};
        use std::{cell::Cell, io::Cursor, time::Duration};

        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cameras");
        let selected = MediaInput::open(&root.join("_PAN0301.HSP")).unwrap();
        let frame = hsp::probe(selected.bytes()).unwrap();
        let full = pixels::estimate(frame.encoded.0, 8, frame.hevc.len() as u64).unwrap();
        let neighbor = root.join("_PAN0766.HSP");
        let source = SourceRevision::observe(&neighbor).unwrap();
        assert!(full + cost(source.size_bytes).unwrap() > CONVERSION_BYTES);

        // Observe the actual cold producer first, so a rejected second slot
        // can be cancelled deterministically instead of deadlocking the test.
        let token = CancellationToken::default();
        let cache = tempfile::tempdir().unwrap();
        let (preview, (slots, charge)) = decode_control::conversion_at_publication(|| {
            crate::preview_for_app_with_completion(
                &neighbor,
                cache.path(),
                RenderLevel::Thumbnail,
                PreviewPriority::Preload,
                AssetKind::Tiff,
                &token,
            )
            .unwrap()
        });
        let registry = crate::shared_resource_registry();
        let id = preview.result.resource.unwrap().resource_id;
        let lease = registry.resolve(&id).unwrap();
        registry.release(&id);
        let png = registry.materialize(&lease).unwrap();
        drop(lease);
        for completion in preview.completions {
            completion.recv_timeout(Duration::from_secs(2)).unwrap();
        }
        assert_eq!(slots, 1);
        assert_eq!(
            LAST_CONVERSION_PRIORITY.take(),
            Some(DecodePriority::Background)
        );
        let current =
            decode_control::acquire_conversion(DecodePriority::Foreground, full, &|| false)
                .unwrap();
        let attempted = Cell::new(false);
        let thumbnail =
            decode_control::acquire_conversion(DecodePriority::Background, charge, &|| {
                attempted.replace(true)
            })
            .unwrap_or_else(|error| panic!("Full {full} + thumbnail {charge}: {error}"));
        assert_eq!(charge, preview_cost(source.size_bytes).unwrap());
        assert_eq!(decode_control::conversion_usage(), Some((2, full + charge)));
        let decoded = decode(&neighbor, &source, THUMBNAIL_EDGE, &token).unwrap();
        drop(thumbnail);
        drop(current);
        let mut decoder = PngDecoder::new(Cursor::new(png)).unwrap();
        assert_eq!(decoder.dimensions(), (512, 341));
        assert_eq!(decoder.icc_profile().unwrap(), decoded.icc_profile);
        let mut rgba = vec![0; decoder.total_bytes() as usize];
        decoder.read_image(&mut rgba).unwrap();
        assert_eq!(rgba, decoded.image.into_rgba8().into_raw());
    }

    #[test]
    fn streamed_hsp_preview_preserves_pixels_and_the_embedded_profile() {
        use image::{ImageDecoder, codecs::png::PngDecoder};
        use std::io::Cursor;
        let token = CancellationToken::default();
        let profile = lcms2::Profile::new_srgb().icc().unwrap();
        // Write through several chunks with a row crossing each boundary.
        let frame = image::RgbImage::from_fn(257, 151, |x, y| {
            image::Rgb([x as u8, y as u8, (x * y) as u8])
        });
        let bytes = encode_preview(frame.clone().into(), Some(profile.clone()), &token).unwrap();
        let mut decoder = PngDecoder::new(Cursor::new(&bytes)).unwrap();
        assert_eq!(decoder.icc_profile().unwrap(), Some(profile));
        assert_eq!(image::load_from_memory(&bytes).unwrap().into_rgb8(), frame);
        token.cancel();
        assert!(matches!(
            encode_preview(frame.into(), None, &token),
            Err(MediaError::Cancelled)
        ));
    }

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    #[ignore = "requires the Panasonic S5 fixture"]
    fn selecting_an_hsp_during_conversion_traces_only_one_decode() {
        use crate::{
            control::ReusedJpeg,
            pipeline::handoff_test::check_handoff,
            types::{AssetKind, RenderLevel},
        };

        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/cameras/_PAN0301.HSP")
            .canonicalize()
            .unwrap();
        let cache = tempfile::tempdir().unwrap();
        let load = |priority, token: &CancellationToken| {
            crate::preview_for_app_with_completion(
                &path,
                cache.path(),
                RenderLevel::Full,
                priority,
                AssetKind::Tiff,
                token,
            )
        };
        let full = check_handoff(load, ReusedJpeg::Hsp);
        assert_eq!((full.width, full.height), (5984, 4000));
    }

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    #[ignore = "requires the Panasonic S5 HSP fixture"]
    fn hsp_cached_full_does_not_replace_camera_sdr() {
        use crate::decode_control::{CONVERSION_BYTES, LAST_CONVERSION_PRIORITY};
        use crate::types::{AssetKind, ImageOrigin, PreviewPriority, RenderLevel};
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cameras/_PAN0301.HSP");
        let cache = tempfile::tempdir().unwrap();
        let load = |level, admission| {
            let token = CancellationToken::timed();
            LAST_CONVERSION_PRIORITY.set(None);
            let result = crate::preview(
                &path,
                cache.path(),
                level,
                PreviewPriority::Preload,
                AssetKind::Tiff,
                &token,
            )
            .unwrap();
            assert_eq!(LAST_CONVERSION_PRIORITY.take(), admission, "{level:?}");
            assert_eq!(token.source_started_at().is_some(), admission.is_some());
            assert_eq!(token.tiff_full_stages(), None);
            if level == RenderLevel::Full {
                assert_eq!(token.decode_started_at().is_some(), admission.is_some());
                assert_eq!(token.reused_jpeg(), None);
            }
            if level == RenderLevel::Preview && admission.is_some() {
                let revision = SourceRevision::observe(&path).unwrap();
                let decoded = decode(&path, &revision, EDGE, &token).unwrap();
                let stored = image::open(&result.path).unwrap().into_rgba8();
                assert_eq!(stored, decoded.image.into_rgba8());

                // The original S5 primary and its bounded camera preview
                // can now run together without expanding the shared limit.
                let input = MediaInput::open_for_revision(&path, &revision).unwrap();
                let frame = hsp::probe(input.bytes()).unwrap();
                let full = pixels::estimate(frame.encoded.0, 8, frame.hevc.len() as u64).unwrap();
                assert!(full + cost(revision.size_bytes).unwrap() > CONVERSION_BYTES);
                assert!(full + preview_cost(revision.size_bytes).unwrap() <= CONVERSION_BYTES);
            }
            let facts = result.image_facts.unwrap();
            assert!(facts.is_consistent());
            assert_eq!(facts.detail.reference_dimensions.0, (5984, 4000).into());
            assert_eq!(facts.native_detail(), level == RenderLevel::Full);
            (facts.source.origin, result.width, result.height)
        };
        for admission in [Some(DecodePriority::Background), None] {
            assert_eq!(
                load(RenderLevel::Full, admission),
                (ImageOrigin::PrimaryImage, 5984, 4000)
            );
            assert_eq!(
                load(RenderLevel::Preview, admission),
                (ImageOrigin::EmbeddedPreview, 1620, 1080)
            );
            assert_eq!(
                load(RenderLevel::Thumbnail, admission),
                (ImageOrigin::EmbeddedPreview, 512, 341)
            );
        }
    }
}
