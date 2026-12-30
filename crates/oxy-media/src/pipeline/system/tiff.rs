//! Large single-strip TIFFs already contain packed RGB. Resize the mapping
//! directly for small requests and stream a lossless, upright PNG for Full.
use crate::{
    CacheColorState, MediaError, SourceRevision,
    cache::{ArtifactPresentation, OrientationState, SharpeningState},
    control::{CancellationToken, TiffWrites},
    decode_control::{self, DecodePriority},
    formats::tiff::Frame,
    media_input::MediaInput,
    pipeline::{
        artifact::{ArtifactCache, ArtifactEncoding, BackendOutput},
        input::{MediaPixels, check_cancelled},
        pixels,
    },
    types::{
        ArtifactFacts, ByteIntegrity, EncodedDimensions, ImageOperation, ImageOrigin, RenderLevel,
    },
};
use image::{DynamicImage, metadata::Orientation};
use std::{
    borrow::Cow,
    fs::File,
    io::{BufWriter, Write},
    path::Path,
    time::Instant,
};

const MAX_SIDE: u32 = 16_384;
pub(super) const EDGE: u32 = 1620;

pub(super) fn reservation(
    source: &SourceRevision,
    level: RenderLevel,
) -> Result<usize, MediaError> {
    // Charge the mapping and 16 MiB for the compressor, profile and rows.
    // Convolution borrows the input and keeps one intermediate RGB plane.
    // Encoding then needs RGB, RGBA and compressed buffers, never both phases.
    let extra = if level == RenderLevel::Full {
        0
    } else {
        let edge = if level == RenderLevel::Thumbnail {
            512
        } else {
            u64::from(EDGE)
        };
        let convolution = 3 * edge * (u64::from(MAX_SIDE) + edge);
        let encoding = 24 * edge * edge;
        convolution.max(encoding)
    };
    usize::try_from(source.size_bytes.saturating_add(16 * 1024 * 1024 + extra))
        .map_err(|_| MediaError::InvalidMediaRequest)
}

fn facts(frame: &Frame<'_>) -> Result<ArtifactFacts, MediaError> {
    let size = frame.encoded.0;
    if size.width.max(size.height) > MAX_SIDE
        || u64::from(size.width) * u64::from(size.height) > 64 * 1024 * 1024
    {
        return Err(MediaError::InvalidMediaRequest);
    }
    let display = frame.encoded.to_display(frame.orientation);
    let mut facts = crate::media_source::source_facts(
        ImageOrigin::PrimaryImage,
        "primary".into(),
        frame.encoded,
        frame.orientation,
        display,
    );
    facts.processing.push(ImageOperation::Decode {
        backend: "TIFF RGB strip".into(),
    });
    Ok(facts)
}

pub(super) fn preview(
    frame: &Frame<'_>,
    source: &SourceRevision,
    target: u32,
    cancellation: &CancellationToken,
) -> Result<MediaPixels, MediaError> {
    check_cancelled(cancellation)?;
    let mut facts = facts(frame)?;
    if !(1..=EDGE).contains(&target) {
        return Err(MediaError::InvalidMediaRequest);
    }
    if let Some(jpeg) = frame.preview {
        match camera_preview(frame, jpeg, source, target, cancellation) {
            Ok(pixels) => return Ok(pixels),
            Err(MediaError::Cancelled) => return Err(MediaError::Cancelled),
            Err(_) => check_cancelled(cancellation)?,
        }
    }
    let size = frame.encoded.0;
    let edge = target.min(size.width.max(size.height));
    let output = crate::preview_pixels::fit_extent(size.width, size.height, edge);
    let rgb = crate::preview_pixels::resize_rgb_bytes(
        frame.rgb,
        size,
        output,
        fast_image_resize::ResizeOptions::new(),
    )?;
    check_cancelled(cancellation)?;
    let mut image = DynamicImage::ImageRgb8(rgb);
    let orientation =
        Orientation::from_exif(frame.orientation).ok_or(MediaError::InvalidMediaRequest)?;
    pixels::orient(&mut image, &mut facts, orientation);
    pixels::finish(
        image,
        facts,
        source,
        CacheColorState::EmbeddedOrUnknown,
        frame.icc.map(<[u8]>::to_vec),
        target,
        cancellation,
    )
}

// The camera JPEG has no profile or display transform of its own. It
// inherits the parent RGB space (including Nikon Adobe RGB), not always sRGB.
fn camera_preview(
    frame: &Frame<'_>,
    bytes: &[u8],
    source: &SourceRevision,
    target: u32,
    cancellation: &CancellationToken,
) -> Result<MediaPixels, MediaError> {
    use crate::{backends::libjpeg, formats::jpeg, pipeline::jpeg_transform};

    let size = frame.encoded.0;
    let medium = EncodedDimensions((EDGE, 1080).into());
    let header = jpeg::probe(&mut std::io::Cursor::new(bytes), bytes.len() as u64, || {
        cancellation.is_cancelled()
    })?;
    if !header.complete
        || header.has_icc
        || header.has_edit_metadata
        || header.exif.orientation.is_some()
        || header.encoded_dimensions != Some(medium)
        || !bytes.ends_with(&[0xff, 0xd9])
        || !crate::candidates::preview_aspect_matches((size.width, size.height), (EDGE, 1080))
    {
        return Err(MediaError::UnqualifiedFrameRepresentation);
    }
    let mut primary = jpeg::Header {
        encoded_dimensions: Some(frame.encoded),
        has_icc: frame.icc.is_some(),
        ..Default::default()
    };
    primary.exif.orientation = Some(frame.orientation.into());
    let mut decoded = jpeg_transform::decode_frame(
        bytes,
        &primary,
        Some(&header),
        libjpeg::plan_decode(medium, target).single_scan_only(),
        target,
        cancellation,
    )?;
    decoded.facts.source.candidate_id = "nikon-tiff-preview".into();
    pixels::finish(
        decoded.image,
        decoded.facts,
        source,
        CacheColorState::EmbeddedOrUnknown,
        frame.icc.map(<[u8]>::to_vec),
        target,
        cancellation,
    )
}

pub(super) fn presentation() -> ArtifactPresentation {
    ArtifactPresentation {
        geometry: None,
        orientation: OrientationState::Applied,
        color: CacheColorState::EmbeddedOrUnknown,
        sharpening: SharpeningState::None,
    }
}

fn over_budget(requested: usize) -> MediaError {
    MediaError::ResourceBudgetExhausted {
        budget: "thumbnail conversion",
        current: 0,
        limit: decode_control::CONVERSION_BYTES,
        requested,
    }
}

pub(super) fn strip(input: &MediaInput, raster_cost: usize) -> Result<Frame<'_>, MediaError> {
    crate::formats::tiff::probe(input.bytes()).ok_or_else(|| over_budget(raster_cost))
}

pub(super) fn stage_full(
    path: &Path,
    artifacts: &ArtifactCache,
    source: &SourceRevision,
    raster_cost: usize,
    priority: DecodePriority,
    cancellation: &CancellationToken,
) -> Result<(BackendOutput, ArtifactFacts), MediaError> {
    let bytes = reservation(source, RenderLevel::Full)?;
    if bytes > decode_control::CONVERSION_BYTES {
        return Err(over_budget(bytes));
    }
    // Acquiring the staging lease can wait for a cache writer. Charge the
    // mapping and compressor only from source open through the last row.
    check_cancelled(cancellation)?;
    let timing = cancellation.tiff_probe();
    if let Some(t) = timing {
        t.stage.get_or_init(Instant::now);
    }
    let destination = artifacts.temporary_output(ArtifactEncoding::Png)?;
    if let Some(t) = timing {
        t.wait.get_or_init(Instant::now);
    }
    let _permit =
        decode_control::acquire_conversion(priority, bytes, &|| cancellation.is_cancelled())?;
    if let Some(t) = timing {
        t.source.get_or_init(Instant::now);
    }
    cancellation.start_source();
    let input = MediaInput::open_for_revision(path, source)?;
    let frame = strip(&input, raster_cost)?;
    if let Some(t) = timing {
        t.encode.get_or_init(Instant::now);
    }
    let facts = write_full(&frame, &destination, cancellation)?;
    if let Some(t) = timing {
        t.written.get_or_init(Instant::now);
    }
    Ok((destination, facts))
}

// Measure below BufWriter. Small header writes can stay in memory until
// the next chunk. Only the worker that owns this file updates its counts.
struct PngFile<'a> {
    file: File,
    token: &'a CancellationToken,
    writes: Option<TiffWrites>,
}

impl<'a> PngFile<'a> {
    fn create(
        destination: &Path,
        token: &'a CancellationToken,
    ) -> std::io::Result<BufWriter<Self>> {
        Ok(BufWriter::new(Self {
            file: File::create_new(destination)?,
            token,
            writes: token.tiff_probe().map(|_| TiffWrites::default()),
        }))
    }
}

impl Drop for PngFile<'_> {
    fn drop(&mut self) {
        if let (Some(writes), Some(t)) = (self.writes, self.token.tiff_probe()) {
            let _ = t.writes.set(writes);
        }
    }
}

impl Write for PngFile<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        // Both PNG and BufWriter may flush on drop, after the row loop
        // observed cancellation. Interrupted would make write_all retry.
        if self.token.is_cancelled() {
            return Err(std::io::Error::other("TIFF output cancelled"));
        }
        let Some(writes) = &mut self.writes else {
            return self.file.write(buf);
        };
        let start = Instant::now();
        let result = self.file.write(buf);
        writes.elapsed += start.elapsed();
        let n = result?;
        writes.bytes += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

fn write_full(
    frame: &Frame<'_>,
    destination: &Path,
    cancellation: &CancellationToken,
) -> Result<ArtifactFacts, MediaError> {
    check_cancelled(cancellation)?;
    let mut facts = facts(frame)?;
    let size = facts.display_dimensions.0;
    let encoded = stream_png(frame, size, destination, cancellation);
    // Cancellation during a file write can surface as an encoder error.
    check_cancelled(cancellation)?;
    encoded?;
    if frame.orientation != 1 {
        facts.processing.push(ImageOperation::Orient {
            exif: frame.orientation,
        });
    }
    facts.processing.push(ImageOperation::Encode {
        format: "png".into(),
    });
    facts.byte_integrity = ByteIntegrity::Reencoded;
    facts.encoded_dimensions = EncodedDimensions(size);
    facts.exif_orientation = 1;
    Ok(facts)
}

fn stream_png(
    frame: &Frame<'_>,
    size: crate::types::PixelDimensions,
    destination: &Path,
    cancellation: &CancellationToken,
) -> Result<(), MediaError> {
    let mut info = png::Info::with_size(size.width, size.height);
    info.color_type = png::ColorType::Rgb;
    info.icc_profile = frame.icc.map(Cow::Borrowed);
    let error = |e: png::EncodingError| MediaError::CacheArtifact(e.to_string());
    let mut output = PngFile::create(destination, cancellation)?;
    let mut encoder = png::Encoder::with_info(&mut output, info).map_err(error)?;
    encoder.set_compression(png::Compression::Fastest);
    encoder.set_filter(png::Filter::Up);
    let mut writer = encoder.write_header().map_err(error)?;
    let mut stream = writer.stream_writer_with_size(64 * 1024).map_err(error)?;
    let mut row = vec![0; size.width as usize * 3];
    for y in 0..size.height as usize {
        check_cancelled(cancellation)?;
        stream.write_all(display_row(frame, y, &mut row))?;
    }
    stream.finish().map_err(error)?;
    writer.finish().map_err(error)?;
    output.flush()?;
    Ok(())
}

// The validated strip is exactly width × height × 3 bytes. Rotated images
// gather one display row at a time instead of allocating a second raster.
fn display_row<'a>(frame: &'a Frame<'_>, y: usize, row: &'a mut [u8]) -> &'a [u8] {
    let width = frame.encoded.0.width as usize;
    let height = frame.encoded.0.height as usize;
    let orientation = frame.orientation;
    if matches!(orientation, 1 | 4) {
        let line = if orientation == 4 { height - 1 - y } else { y };
        return &frame.rgb[line * row.len()..(line + 1) * row.len()];
    }
    for (x, pixel) in row.as_chunks_mut::<3>().0.iter_mut().enumerate() {
        let (mut u, mut v) = if orientation >= 5 { (y, x) } else { (x, y) };
        if matches!(orientation, 2 | 3 | 7 | 8) {
            u = width - 1 - u;
        }
        if matches!(orientation, 3 | 4 | 6 | 7) {
            v = height - 1 - v;
        }
        let at = 3 * (v * width + u);
        pixel.copy_from_slice(&frame.rgb[at..at + 3]);
    }
    row
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode_control::LAST_CONVERSION_PRIORITY;
    use image::ImageDecoder;

    #[test]
    fn strip_stream_matches_ordinary_rotation_and_keeps_embedded_color() {
        let scratch = tempfile::tempdir().unwrap();
        let icc = lcms2::Profile::new_srgb().icc().unwrap();
        let image = image::RgbImage::from_fn(23, 17, |x, y| image::Rgb([x as u8, 100, y as u8]));
        for orientation in 1..=8 {
            let token = if orientation == 1 {
                CancellationToken::timed()
            } else {
                CancellationToken::default()
            };
            let frame = Frame {
                encoded: EncodedDimensions(image.dimensions().into()),
                orientation,
                rgb: image.as_raw(),
                icc: Some(&icc),
                preview: None,
            };
            let destination = scratch.path().join(format!("{orientation}.png"));
            let facts = write_full(&frame, &destination, &token).unwrap();
            assert!(facts.is_consistent() && facts.native_detail());
            assert_eq!(facts.source.exif_orientation, orientation);
            assert_eq!(facts.exif_orientation, 1);
            let mut decoder = image::ImageReader::open(&destination)
                .unwrap()
                .into_decoder()
                .unwrap();
            assert_eq!(decoder.icc_profile().unwrap().unwrap(), icc);
            let got = DynamicImage::from_decoder(decoder).unwrap().into_rgb8();
            let mut expected = DynamicImage::ImageRgb8(image.clone());
            expected.apply_orientation(Orientation::from_exif(orientation).unwrap());
            assert_eq!(got, expected.into_rgb8());
            let source = SourceRevision::observe(&destination).unwrap();
            if let Some(t) = token.tiff_probe() {
                assert_eq!(t.writes.get().unwrap().bytes, source.size_bytes);
                assert_eq!(token.tiff_full_stages(), None);
            }
            let preview = preview(&frame, &source, 12, &token).unwrap();
            assert!(preview.facts.is_consistent() && !preview.facts.native_detail());
            assert_eq!(preview.icc_profile.as_deref(), Some(icc.as_slice()));
            assert_eq!(preview.image.width().max(preview.image.height()), 12);
            assert_eq!(
                preview.image.width() > preview.image.height(),
                orientation < 5
            );
        }
    }

    #[test]
    fn tiff_conversion_preserves_the_dispatched_priority() {
        use crate::types::{
            AssetKind,
            PreviewPriority::{Loupe, Nearby, Preload, Visible},
        };

        for (level, priority, expected) in [
            (RenderLevel::Full, Preload, DecodePriority::Background),
            (RenderLevel::Thumbnail, Nearby, DecodePriority::Background),
            (RenderLevel::Thumbnail, Visible, DecodePriority::Visible),
            (RenderLevel::Full, Loupe, DecodePriority::Foreground),
        ] {
            let scratch = tempfile::tempdir().unwrap();
            let path = scratch.path().join("small.tif");
            let cache = scratch.path().join("cache");
            image::RgbImage::new(16, 8).save(&path).unwrap();
            LAST_CONVERSION_PRIORITY.set(None);
            for admission in [Some(expected), None] {
                let result = crate::preview(
                    &path,
                    &cache,
                    level,
                    priority,
                    AssetKind::Tiff,
                    &CancellationToken::default(),
                )
                .unwrap();
                assert_eq!((result.width, result.height), (16, 8));
                assert_eq!(
                    LAST_CONVERSION_PRIORITY.take(),
                    admission,
                    "{level:?} {priority:?}"
                );
            }
        }
    }

    #[test]
    fn tiff_rejects_cancelled_or_oversized_full_before_staging() {
        let scratch = tempfile::tempdir().unwrap();
        let path = scratch.path().join("input.tif");
        std::fs::write(&path, []).unwrap();
        let cache = crate::DiskMediaCache::new(scratch.path(), 8).unwrap();
        let artifacts = ArtifactCache::new(&path, scratch.path()).unwrap();
        let stage = |source: &SourceRevision, token: &CancellationToken| {
            stage_full(
                &path,
                &artifacts,
                source,
                usize::MAX,
                DecodePriority::Background,
                token,
            )
        };
        let mut source = SourceRevision::observe(&path).unwrap();
        let cancelled = CancellationToken::timed();
        cancelled.cancel();
        assert!(matches!(
            stage(&source, &cancelled),
            Err(MediaError::Cancelled)
        ));
        assert_eq!(cancelled.tiff_full_stages(), None);
        assert_eq!(cancelled.source_started_at(), None);
        source.size_bytes = decode_control::CONVERSION_BYTES as u64;
        assert!(matches!(
            stage(&source, &CancellationToken::default()),
            Err(MediaError::ResourceBudgetExhausted { requested, .. })
                if requested == decode_control::CONVERSION_BYTES + 16 * 1024 * 1024
        ));
        assert!(!cache.root().join(".backend-tmp").exists());
    }

    #[test]
    #[ignore = "requires Nikon TIFF fixtures and exclusive conversion slots (--test-threads=1)"]
    fn blocked_neighbor_staging_leaves_the_tiff_preview_budget_free() {
        use crate::{DiskMediaCache, pipeline::artifact::assert_foreground_during_staging};
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cameras");
        let path = root.join("nikon_d850.tif");
        let source = SourceRevision::observe(&path).unwrap();
        let preview = SourceRevision::observe(&root.join("nikon_z_6.tif")).unwrap();
        let required = reservation(&preview, RenderLevel::Preview).unwrap();
        let full = reservation(&source, RenderLevel::Full).unwrap();
        assert!(required + full > decode_control::CONVERSION_BYTES);
        let cost = super::super::conversion_cost(&path, source.size_bytes).unwrap();
        assert!(cost > decode_control::CONVERSION_BYTES);
        let scratch = tempfile::tempdir().unwrap();
        let cache = DiskMediaCache::new(scratch.path(), 8).unwrap();
        let artifacts = ArtifactCache::new(&path, scratch.path()).unwrap();
        assert_foreground_during_staging(
            &cache,
            move |token| {
                stage_full(
                    &path,
                    &artifacts,
                    &source,
                    cost,
                    DecodePriority::Background,
                    token,
                )
            },
            |stop| {
                decode_control::acquire_conversion(DecodePriority::Foreground, required, &stop)
                    .is_ok()
            },
        );
    }

    #[test]
    #[ignore = "requires Nikon camera TIFF fixtures"]
    fn camera_tiff_full_never_substitutes_for_a_bounded_preview() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cameras");
        for (name, size) in [
            ("nikon_d850.tif", (8256, 5504)),
            ("nikon_z_6.tif", (6048, 4024)),
        ] {
            let path = root.join(name);
            let scratch = tempfile::tempdir().unwrap();
            let load = |level, token: &CancellationToken| {
                let result = super::super::preview(
                    &path,
                    scratch.path(),
                    level,
                    DecodePriority::Foreground,
                    false,
                    token,
                )
                .unwrap();
                let facts = result.image_facts.unwrap();
                assert!(facts.is_consistent());
                assert_eq!(facts.detail.reference_dimensions.0, size.into());
                assert_eq!(facts.native_detail(), level == RenderLevel::Full);
                assert_eq!(
                    image::image_dimensions(result.path).unwrap(),
                    (result.width, result.height)
                );
                (facts.source.candidate_id, (result.width, result.height))
            };
            let token = CancellationToken::timed();
            assert_eq!(load(RenderLevel::Full, &token), ("primary".into(), size));
            let (stages, writes) = token.tiff_full_stages().unwrap();
            assert!(stages.is_sorted());
            assert!(writes.elapsed <= stages[4] - stages[3]);
            assert!(writes.bytes > 0);
            assert_eq!(token.tiff_partial_writes(), None);
            assert!((stages[2]..=stages[3]).contains(&token.source_started_at().unwrap()));
            assert_eq!(token.decode_started_at(), None);
            let hit = CancellationToken::timed();
            assert_eq!(load(RenderLevel::Full, &hit), ("primary".into(), size));
            assert_eq!(hit.tiff_full_stages(), None);
            assert_eq!(hit.source_started_at(), None);
            for cold in [true, false] {
                for (level, dimensions) in [
                    (RenderLevel::Thumbnail, (512, 341)),
                    (RenderLevel::Preview, (1620, 1080)),
                ] {
                    let token = CancellationToken::timed();
                    assert_eq!(
                        load(level, &token),
                        ("nikon-tiff-preview".into(), dimensions)
                    );
                    assert_eq!(token.source_started_at().is_some(), cold);
                    assert_eq!(token.tiff_full_stages(), None);
                }
            }
        }
    }

    #[test]
    fn cancelled_png_writer_drops_the_partial_chunk_without_a_final_write() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("partial.png");
        let token = CancellationToken::timed();
        {
            let mut output = PngFile::create(&path, &token).unwrap();
            let mut encoder = png::Encoder::new(&mut output, 128, 64);
            encoder.set_color(png::ColorType::Rgb);
            let mut writer = encoder.write_header().unwrap();
            let mut stream = writer.stream_writer_with_size(64 * 1024).unwrap();
            stream.write_all(&[25; 128 * 3]).unwrap();
            assert_eq!(path.metadata().unwrap().len(), 0);
            token.cancel();
        }
        assert_eq!(path.metadata().unwrap().len(), 0);
        assert_eq!(token.tiff_partial_writes(), Some(TiffWrites::default()));
        assert_eq!(token.tiff_full_stages(), None);
    }

    #[test]
    fn cancelled_png_writer_counts_only_chunks_already_written() {
        let dir = tempfile::tempdir().unwrap();
        for timed in [true, false] {
            let path = dir.path().join(format!("{timed}.png"));
            let token = if timed {
                CancellationToken::timed()
            } else {
                CancellationToken::default()
            };
            let mut output = PngFile::create(&path, &token).unwrap();
            output.write_all(&[7; 64 * 1024]).unwrap();
            output.flush().unwrap();
            output.write_all(&[8; 64]).unwrap();
            token.cancel();
            assert!(output.flush().is_err());
            drop(output);
            assert_eq!(path.metadata().unwrap().len(), 64 * 1024);
            assert_eq!(
                token.tiff_partial_writes().map(|w| w.bytes),
                timed.then_some(64 * 1024)
            );
        }
    }

    #[test]
    fn cancelled_strip_leaves_no_output() {
        let scratch = tempfile::tempdir().unwrap();
        let file = scratch.path().join("cancelled.png");
        let token = CancellationToken::default();
        token.cancel();
        let frame = Frame {
            encoded: EncodedDimensions((1, 1).into()),
            orientation: 1,
            rgb: &[15, 25, 35],
            icc: None,
            preview: None,
        };
        assert!(matches!(
            write_full(&frame, &file, &token),
            Err(MediaError::Cancelled)
        ));
        assert!(!file.exists());
    }
}
