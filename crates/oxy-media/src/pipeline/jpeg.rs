mod planner;

use super::{
    artifact::{ArtifactCache, register_original_resource},
    jpeg_transform::{EncodedJpegThumbnail, normalize, plan_conversion},
};
use crate::control::CancellationToken;
use crate::types::{PreviewKind, PreviewResult, RenderLevel};
use crate::{
    MediaError,
    cache::{ArtifactPresentation, PixelDimensions, SourceRevision},
    decode_control::{self, DecodePriority},
    formats::jpeg::{self, Header},
    policy::JPEG_THUMBNAIL,
};
use std::{
    io::{BufReader, Cursor, Read, Seek, SeekFrom},
    path::Path,
    time::Instant,
};

// A padded Nikon APP1 can extend past the first 64 KiB block.
const NIKON_HEADER_BYTES: usize = 68 * 1024;

pub(crate) fn thumbnail(
    path: &Path,
    cache_dir: &Path,
    level: RenderLevel,
    priority: DecodePriority,
    cancellation: &CancellationToken,
) -> Result<PreviewResult, MediaError> {
    let artifacts = ArtifactCache::new(path, cache_dir)?;
    let request = planner::thumbnail_request(&artifacts);
    let source = &request.source_revision;
    // coordinate_work already checks the active and disk caches before
    // joining a producer, then checks again after acquiring the file lock.
    artifacts.coordinate_work(
        &request,
        level,
        JPEG_THUMBNAIL,
        || cancellation.is_cancelled(),
        |generation| {
            super::input::check_cancelled(cancellation)?;
            let started = Instant::now();
            cancellation.start_source();
            let input = crate::media_input::MediaInput::open_for_revision(path, source)?;
            let mut reader = BufReader::with_capacity(
                jpeg::HEADER_BUFFER,
                jpeg::TrackedReader::new(input.reader()),
            );
            let length = input.bytes().len() as u64;
            let mut primary = jpeg::probe(&mut reader, length, || cancellation.is_cancelled())?;
            let probe_ms = started.elapsed().as_millis() as u64;
            primary.encoded_dimensions.ok_or_else(|| {
                MediaError::CacheArtifact("JPEG has no bounded SOF dimensions".into())
            })?;
            if planner::can_deliver_original(&primary, length) {
                check_source(path, source, cancellation)?;
                return register_original_resource(
                    path,
                    crate::media_source::preview_result(
                        path.to_owned(),
                        PreviewKind::Original,
                        level,
                    )?,
                    cancellation,
                );
            }
            super::input::check_cancelled(cancellation)?;
            let nikon = select_nikon_thumbnail(&mut primary, input.bytes(), reader.get_mut());
            let candidates =
                probe_candidates(&mut reader, &primary, path, source, cancellation, nikon)?;
            // A rejected embedded conversion can be followed by the primary.
            // Account for both waits, excluding header probes and publication.
            let mut queue_wait = std::time::Duration::ZERO;
            for (range, candidate) in planner::plan_embedded_candidates(&primary, candidates) {
                let bytes = jpeg_range(input.bytes(), range.offset, range.length)?;
                let conversion = plan_conversion(&candidate, bytes, cancellation)?;
                let queued = Instant::now();
                let _permit =
                    match decode_control::acquire_conversion(priority, conversion.cost, &|| {
                        cancellation.is_cancelled()
                    }) {
                        Ok(permit) => permit,
                        Err(MediaError::ResourceBudgetExhausted { .. }) => continue,
                        Err(error) => return Err(error),
                    };
                queue_wait += queued.elapsed();
                // Include the decoder's borrowed range in the logical read
                // budget even though no second buffer or file read is needed.
                reader.get_mut().bytes += range.length;
                reader.get_mut().calls += 1;
                check_source(path, source, cancellation)?;
                match normalize(
                    bytes,
                    &primary,
                    Some(&candidate),
                    conversion.decode,
                    cancellation,
                ) {
                    Ok(EncodedJpegThumbnail {
                        mut facts,
                        bytes,
                        dimensions,
                        presentation,
                    }) => {
                        facts.source.candidate_id =
                            format!("mpf:{}:{}", range.offset, range.length);
                        let mut result = artifacts.publish(
                            bytes,
                            facts,
                            thumbnail_presentation(&primary, dimensions, presentation),
                            JPEG_THUMBNAIL.into(),
                            level,
                            generation,
                            &request,
                        )?;
                        result.diagnostics = Some(crate::types::PreviewDiagnostics {
                            backend: Some("jpeg-mpf-thumbnail".into()),
                            source_read_bytes: Some(reader.get_ref().bytes),
                            source_read_calls: Some(reader.get_ref().calls),
                            probe_ms: Some(probe_ms),
                            queue_wait_ms: Some(queue_wait.as_millis() as u64),
                            total_ms: Some(started.elapsed().as_millis() as u64),
                            ..Default::default()
                        });
                        return Ok(result);
                    }
                    Err(error) if candidate_failure(&error) => continue,
                    Err(error) => return Err(error),
                }
            }
            let reads = reader.into_inner();
            let conversion = plan_conversion(&primary, input.bytes(), cancellation)?;
            let queued = Instant::now();
            let mut permit =
                decode_control::acquire_conversion(priority, conversion.cost, &|| {
                    cancellation.is_cancelled()
                })?;
            queue_wait += queued.elapsed();
            check_source(path, source, cancellation)?;
            let EncodedJpegThumbnail {
                mut facts,
                bytes,
                dimensions: output_dimensions,
                presentation,
            } = normalize(
                input.bytes(),
                &primary,
                None,
                conversion.decode,
                cancellation,
            )?;
            facts.source.candidate_id = "primary".into();
            let presentation = thumbnail_presentation(&primary, output_dimensions, presentation);
            drop(primary);
            // The decoder, pixels and encoder are gone. Keep the slot, source
            // mapping, final shared JPEG and workspace allowance until publication.
            permit.shrink_bytes_to(
                input
                    .bytes()
                    .len()
                    .saturating_add(bytes.len())
                    .saturating_add(super::pixels::WORKSPACE_BYTES),
            );
            let mut result = artifacts.publish(
                bytes,
                facts,
                presentation,
                JPEG_THUMBNAIL.into(),
                level,
                generation,
                &request,
            )?;
            result.diagnostics = Some(crate::types::PreviewDiagnostics {
                backend: Some("jpeg-primary-thumbnail".into()),
                source_read_bytes: Some(reads.bytes + length),
                source_read_calls: Some(reads.calls + 1),
                probe_ms: Some(probe_ms),
                queue_wait_ms: Some(queue_wait.as_millis() as u64),
                total_ms: Some(started.elapsed().as_millis() as u64),
                ..Default::default()
            });
            Ok(result)
        },
    )
}

fn jpeg_range(bytes: &[u8], offset: u64, length: u64) -> Result<&[u8], MediaError> {
    let start = usize::try_from(offset).map_err(|_| MediaError::InvalidMediaRequest)?;
    let length = usize::try_from(length).map_err(|_| MediaError::InvalidMediaRequest)?;
    bytes
        .get(start..)
        .and_then(|tail| tail.get(..length))
        .ok_or(MediaError::InvalidMediaRequest)
}

fn check_source(
    path: &Path,
    source: &SourceRevision,
    cancellation: &CancellationToken,
) -> Result<(), MediaError> {
    if cancellation.is_cancelled() {
        return Err(MediaError::Cancelled);
    }
    if SourceRevision::observe(path)? != *source {
        return Err(MediaError::StaleSourceRevision);
    }
    Ok(())
}

fn candidate_failure(error: &MediaError) -> bool {
    matches!(
        error,
        MediaError::Image(_) | MediaError::Color(_) | MediaError::CacheArtifact(_)
    ) || matches!(error, MediaError::Io(error) if error.kind() == std::io::ErrorKind::UnexpectedEof)
}

fn thumbnail_presentation(
    primary: &Header,
    encoded: PixelDimensions,
    mut result: ArtifactPresentation,
) -> ArtifactPresentation {
    if let Some(encoded_source) = primary.encoded_dimensions {
        let display = encoded_source
            .to_display(primary.exif.orientation.unwrap_or(1) as u8)
            .0;
        result.geometry = Some(crate::types::PreviewGeometry {
            display_size: crate::types::PreviewDisplaySize {
                width: display.width,
                height: display.height,
            },
            content_rect: crate::types::PreviewContentRect {
                x: 0,
                y: 0,
                width: encoded.width,
                height: encoded.height,
            },
        });
    }
    result
}

/// A temporary backing for an isolated original without a filmstrip.
/// Borrow the bytes already held by Fit. Do not turn a miss into another
/// decode of the primary or publish these pixels as native detail.
pub fn jpeg_interim_base(
    bytes: &[u8],
    display: (u32, u32),
    cancelled: impl Fn() -> bool,
) -> Option<image::RgbaImage> {
    use crate::backends::libjpeg;
    use image::metadata::Orientation;

    if cancelled() {
        return None;
    }
    let mut reader = jpeg::TrackedReader::new(Cursor::new(bytes));
    let mut primary = jpeg::probe(&mut reader, bytes.len() as u64, &cancelled).ok()?;
    if !select_nikon_thumbnail(&mut primary, bytes, &mut reader) {
        return None;
    }
    let orientation = primary.exif.orientation? as u8;
    let size = primary.encoded_dimensions?.to_display(orientation).0;
    if (size.width, size.height) != display || cancelled() {
        return None;
    }
    let [range] = primary.previews.as_slice() else {
        return None;
    };
    if range.length > crate::delivery::THUMBNAIL_BYTES {
        return None;
    }
    let child = jpeg_range(bytes, range.offset, range.length).ok()?;
    let prefix = &child[..child.len().min(NIKON_HEADER_BYTES)];
    if !oxy_metadata_parser::jpeg_preview::nikon_mpf_thumbnail_header(prefix) {
        return None;
    }
    let candidate = jpeg::probe(&mut Cursor::new(prefix), range.length, &cancelled).ok()?;
    let (_, header) =
        planner::plan_embedded_candidates(&primary, vec![(*range, candidate)]).pop()?;
    // The validated child is a single scan, 1620 × 1080, inheriting
    // sRGB and orientation from the primary. Half IDCT preserves aspect.
    let plan = libjpeg::plan_decode(header.encoded_dimensions?, crate::delivery::THUMBNAIL_EDGE)
        .single_scan_only();
    let mut pixels = libjpeg::decode_cancellable(child, plan, &cancelled).ok()?;
    if cancelled() {
        return None;
    }
    pixels.apply_orientation(Orientation::from_exif(orientation)?);
    Some(pixels.into_rgba8())
}

// The camera records its own model and timestamp in XMP. Only the exact
// Nikon layout may qualify for a thumbnail or temporary backing.
fn select_nikon_thumbnail(
    primary: &mut Header,
    bytes: &[u8],
    reads: &mut jpeg::TrackedReader<Cursor<&[u8]>>,
) -> bool {
    if !primary.has_edit_metadata
        || !primary.exif.srgb
        || primary.has_icc
        || primary.previews.len() != 2
    {
        return false;
    }
    let Some([main, vga, hd]) = primary.metadata_prefix(bytes).and_then(|prefix| {
        oxy_metadata_parser::jpeg_preview::nikon_mpf_ranges(prefix, bytes.len() as u64)
    }) else {
        return false;
    };
    // MP offsets can survive a rewrite of the primary image. Check exact
    // boundaries under the same mapping, without scanning entropy data.
    for (left, right) in [(main, vga), (vga, hd)] {
        let end = left.offset + left.length;
        let Some(gap) = right.offset.checked_sub(end).filter(|&n| n < 512) else {
            return false;
        };
        let Ok(boundary) = jpeg_range(bytes, end - 2, gap + 4) else {
            return false;
        };
        reads.bytes += boundary.len() as u64;
        reads.calls += 1;
        if !boundary.starts_with(&[0xff, 0xd9])
            || !boundary.ends_with(&[0xff, 0xd8])
            || boundary[2..boundary.len() - 2].iter().any(|&b| b != 0)
        {
            return false;
        }
    }
    reads.bytes += 2;
    reads.calls += 1;
    if !bytes.ends_with(&[0xff, 0xd9]) {
        return false;
    }
    primary.previews.retain(|entry| *entry == hd);
    primary.has_edit_metadata = false;
    true
}

fn probe_candidates(
    reader: &mut BufReader<jpeg::TrackedReader<Cursor<&[u8]>>>,
    primary: &Header,
    path: &Path,
    source: &SourceRevision,
    cancellation: &CancellationToken,
    nikon: bool,
) -> Result<Vec<(oxy_metadata_parser::jpeg_preview::JpegRange, Header)>, MediaError> {
    if primary.has_edit_metadata {
        return Ok(Vec::new());
    }
    // Charge the extra header bytes against the same per-file budget.
    let limit = if nikon {
        NIKON_HEADER_BYTES
    } else {
        jpeg::HEADER_BUFFER
    };
    let mut ranges = primary.previews.clone();
    ranges.sort_by_key(|range| range.length);
    let mut probe_budget = (1024_u64 * 1024).saturating_sub(reader.get_ref().bytes);
    let mut candidates = Vec::new();
    for range in ranges {
        check_source(path, source, cancellation)?;
        reader.seek(SeekFrom::Start(range.offset))?;
        // Probe a prefix without materializing a potentially malicious MP entry.
        let prefix_length = range.length.min(limit as u64) as usize;
        if prefix_length as u64 > probe_budget {
            break;
        }
        probe_budget = probe_budget.saturating_sub(limit as u64);
        let mut prefix = vec![0; prefix_length];
        reader.read_exact(&mut prefix)?;
        if nikon && !oxy_metadata_parser::jpeg_preview::nikon_mpf_thumbnail_header(&prefix) {
            continue;
        }
        let candidate = match jpeg::probe(&mut Cursor::new(prefix), range.length, || {
            cancellation.is_cancelled()
        }) {
            Ok(candidate) => candidate,
            Err(error) if candidate_failure(&error) => continue,
            Err(error) => return Err(error),
        };
        candidates.push((range, candidate));
    }
    Ok(candidates)
}

pub(crate) fn decode_pixels(
    path: &Path,
    source: &SourceRevision,
    request: crate::MediaRequest,
    cancellation: &CancellationToken,
) -> Result<super::input::MediaPixels, MediaError> {
    super::input::check_cancelled(cancellation)?;
    let input = crate::media_input::MediaInput::open_for_revision(path, source)?;
    let mut reader = BufReader::with_capacity(
        jpeg::HEADER_BUFFER,
        jpeg::TrackedReader::new(input.reader()),
    );
    let length = input.bytes().len() as u64;
    let primary = jpeg::probe(&mut reader, length, || cancellation.is_cancelled())?;
    let candidates = probe_candidates(&mut reader, &primary, path, source, cancellation, false)?;
    let mut candidates = planner::plan_candidates(&primary, candidates, request)
        .into_iter()
        .map(|(range, header)| (range, Some(header)))
        .collect::<Vec<_>>();
    candidates.push((
        oxy_metadata_parser::jpeg_preview::JpegRange { offset: 0, length },
        None,
    ));
    for (range, embedded) in candidates {
        let header = embedded.as_ref().unwrap_or(&primary);
        let dimensions = header
            .encoded_dimensions
            .ok_or_else(|| MediaError::CacheArtifact("JPEG has no dimensions".into()))?;
        let plan = crate::backends::libjpeg::plan_decode(dimensions, request.max_size);
        let cost = super::pixels::estimate(
            dimensions.0,
            6,
            range
                .length
                .checked_add(super::pixels::pixel_bytes(plan.output.0, 6)?)
                .ok_or(MediaError::InvalidMediaRequest)?,
        )?;
        // Decode coefficients and fixed-point resampling have disjoint lifetimes.
        // Three RGB16 buffers conservatively bound SIMD input/output/scratch;
        // reserve the larger phase, not a second concurrent decode slot.
        let resize_cost = super::pixels::estimate(plan.output.0, 18, range.length)?;
        let _permit = decode_control::acquire_pixel_input(cost.max(resize_cost), &|| {
            cancellation.is_cancelled()
        })?;
        let bytes = jpeg_range(input.bytes(), range.offset, range.length)?;
        check_source(path, source, cancellation)?;
        let decoded = super::jpeg_transform::decode_frame(
            bytes,
            &primary,
            embedded.as_ref(),
            plan,
            request.max_size,
            cancellation,
        );
        match decoded {
            Ok(mut decoded) => {
                decoded.facts.source.candidate_id = if embedded.is_some() {
                    format!("mpf:{}:{}", range.offset, range.length)
                } else {
                    "primary".into()
                };
                if !request.accepts(&decoded.facts) {
                    continue;
                }
                return super::pixels::finish(
                    decoded.image,
                    decoded.facts,
                    source,
                    decoded.presentation.color,
                    decoded.profile,
                    request.max_size,
                    cancellation,
                );
            }
            Err(error) if embedded.is_some() && candidate_failure(&error) => continue,
            Err(error) => return Err(error),
        }
    }
    Err(MediaError::UnqualifiedFrameRepresentation)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::DynamicImage;

    #[test]
    #[ignore = "requires DSCF1025.JPG, Nikon D850 TIFF and exclusive conversion slots (--test-threads=1)"]
    fn publishing_a_primary_jpeg_thumbnail_leaves_room_for_a_d850_strip() {
        use crate::types::{AssetKind, PreviewPriority};
        use std::{cell::Cell, time::Duration};

        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cameras");
        let selected = root.join("nikon_d850.tif");
        let neighbor = root.join("DSCF1025.JPG");
        let token = CancellationToken::default();
        let revision = SourceRevision::observe(&selected).unwrap();
        let full = crate::TiffFull::open(&selected, &revision, &token)
            .unwrap()
            .unwrap();
        // Sample the real reservation from inside a strip, independently of
        // the JPEG run. Never wait on a second permit while holding the first.
        let strip = Cell::new(None);
        full.bgra_frame(0, 0, 1024, 1024, || {
            if let Some((1, bytes)) = decode_control::conversion_usage() {
                strip.set(Some(bytes));
            }
            false
        })
        .unwrap();
        let strip = strip.get().unwrap();

        let source = std::fs::read(&neighbor).unwrap();
        let mapped = source.len();
        let header = jpeg::probe(&mut Cursor::new(&source), mapped as u64, || false).unwrap();
        assert!(header.previews.is_empty());
        let peak = plan_conversion(&header, &source, &token).unwrap().cost;
        drop(source);
        assert!(peak + strip > decode_control::CONVERSION_BYTES);

        let cache = tempfile::tempdir().unwrap();
        let (preview, (slots, retained)) = decode_control::conversion_at_publication(|| {
            crate::preview_for_app_with_completion(
                &neighbor,
                cache.path(),
                RenderLevel::Thumbnail,
                PreviewPriority::Preload,
                AssetKind::Jpeg,
                &token,
            )
            .unwrap()
        });
        assert_eq!(decode_control::conversion_usage(), Some((0, 0)));
        let registry = crate::shared_resource_registry();
        let id = preview.result.resource.unwrap().resource_id;
        let lease = registry.resolve(&id).unwrap();
        registry.release(&id);
        let output = registry.materialize(&lease).unwrap().len();
        drop(lease);
        for completion in preview.completions {
            completion.recv_timeout(Duration::from_secs(2)).unwrap();
        }
        assert_eq!((preview.result.width, preview.result.height), (512, 384));
        assert_eq!((slots, retained), (1, mapped + output + 16 * 1024 * 1024));
        assert!(retained + strip <= decode_control::CONVERSION_BYTES);
    }

    #[test]
    fn thumbnail_keeps_primary_display_geometry_separate_from_rounded_mpf_pixels() {
        let header = Header {
            encoded_dimensions: Some(crate::types::EncodedDimensions(PixelDimensions {
                width: 7008,
                height: 4672,
            })),
            exif: oxy_metadata_parser::jpeg_preview::ExifPresentation {
                orientation: Some(8),
                ..Default::default()
            },
            ..Default::default()
        };
        let geometry = thumbnail_presentation(
            &header,
            PixelDimensions {
                width: 342,
                height: 512,
            },
            super::super::jpeg_transform::presentation(true),
        )
        .geometry
        .unwrap();
        assert_eq!(
            (geometry.display_size.width, geometry.display_size.height),
            (4672, 7008)
        );
        assert_eq!(
            (geometry.content_rect.width, geometry.content_rect.height),
            (342, 512)
        );
    }

    #[test]
    fn primary_fallback_and_full_are_separate() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("primary.jpg");
        DynamicImage::new_rgb8(1200, 800).save(&path).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert!(jpeg_interim_base(&bytes, (1200, 800), || false).is_none());
        let cancellation = CancellationToken::timed();
        let first = thumbnail(
            &path,
            directory.path(),
            RenderLevel::Thumbnail,
            DecodePriority::Visible,
            &cancellation,
        )
        .unwrap();
        assert_eq!((first.width, first.height), (512, 341));
        assert_ne!(first.path, path);
        assert!(
            cancellation.source_started_at().unwrap() <= cancellation.decode_started_at().unwrap()
        );
        let cancellation = CancellationToken::timed();
        let second = thumbnail(
            &path,
            directory.path(),
            RenderLevel::Thumbnail,
            DecodePriority::Visible,
            &cancellation,
        )
        .unwrap();
        assert_eq!(first.path, second.path);
        assert!(cancellation.source_started_at().is_none());
        assert!(cancellation.decode_started_at().is_none());
        let full = super::super::dispatcher::preview(
            &path,
            directory.path(),
            RenderLevel::Full,
            crate::types::PreviewPriority::Loupe,
            crate::types::AssetKind::Jpeg,
            &cancellation,
        )
        .unwrap();
        assert_eq!(full.path, path);
        assert_eq!((full.width, full.height), (1200, 800));
        assert!(cancellation.source_started_at().is_some());
        assert!(cancellation.decode_started_at().is_none());
    }

    #[test]
    #[ignore = "requires the progressive L0104435.JPG compatibility fixture"]
    fn large_progressive_thumbnail_ignores_stale_mpf_offsets() {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cameras/L0104435.JPG");
        let cache = tempfile::tempdir().unwrap();
        let result = thumbnail(
            &path,
            cache.path(),
            RenderLevel::Thumbnail,
            DecodePriority::Visible,
            &CancellationToken::default(),
        )
        .unwrap();
        assert_eq!((result.width, result.height), (512, 341));
        let diagnostics = result.diagnostics.unwrap();
        assert_eq!(
            diagnostics.backend.as_deref(),
            Some("jpeg-primary-thumbnail")
        );
        assert!(diagnostics.queue_wait_ms.unwrap() <= diagnostics.total_ms.unwrap());
        assert_eq!(
            result.image_facts.unwrap().source.origin,
            crate::types::ImageOrigin::PrimaryImage
        );
    }

    #[test]
    #[ignore = "requires the local Nikon camera fixtures"]
    fn nikon_mpf_preserves_full_and_rejects_edited_or_stale_thumbnails() {
        let cameras = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cameras");
        let cache = tempfile::tempdir().unwrap();
        let cancellation = CancellationToken::default();
        let load = |path: &Path| {
            thumbnail(
                path,
                cache.path(),
                RenderLevel::Thumbnail,
                DecodePriority::Visible,
                &cancellation,
            )
            .unwrap()
        };
        for (name, dimensions) in [
            ("DSC_0293.JPG", (8256, 5504)),
            ("nikon_z50.JPG", (3712, 5568)),
        ] {
            let path = cameras.join(name).canonicalize().unwrap();
            let bytes = std::fs::read(&path).unwrap();
            let interim = jpeg_interim_base(&bytes, dimensions, || false).unwrap();
            assert!(jpeg_interim_base(&bytes, dimensions, || true).is_none());
            assert!(jpeg_interim_base(&bytes, (dimensions.1, dimensions.0), || false).is_none());
            // Independently decode the child in storage order. The Z50
            // fixture is EXIF 8, the Z8 fixture is already upright.
            let [_, _, hd] = oxy_metadata_parser::jpeg_preview::nikon_mpf_ranges(
                &bytes[..128 * 1024],
                bytes.len() as u64,
            )
            .unwrap();
            let raw = crate::backends::libjpeg::decode_scaled(
                jpeg_range(&bytes, hd.offset, hd.length).unwrap(),
                crate::backends::libjpeg::plan_decode(
                    crate::EncodedDimensions((1620, 1080).into()),
                    810,
                ),
                &cancellation,
            )
            .unwrap()
            .into_rgba8();
            assert_eq!(raw.dimensions(), (810, 540));
            let expected = if name == "nikon_z50.JPG" {
                image::imageops::rotate270(&raw)
            } else {
                raw
            };
            assert!(interim == expected);
            let result = load(&path);
            let geometry = result.geometry.unwrap();
            assert_eq!(
                (geometry.display_size.width, geometry.display_size.height),
                dimensions
            );
            assert_eq!(result.kind, PreviewKind::Embedded);
            assert!(result.diagnostics.unwrap().source_read_bytes.unwrap() < 2 * 1024 * 1024);
            let full = super::super::dispatcher::preview(
                &path,
                cache.path(),
                RenderLevel::Full,
                crate::types::PreviewPriority::Loupe,
                crate::types::AssetKind::Jpeg,
                &cancellation,
            )
            .unwrap();
            assert_eq!(full.path, path);
            assert_eq!(full.kind, PreviewKind::Original);
        }
        let bytes = std::fs::read(cameras.join("DSC_0293.JPG")).unwrap();
        let signature = b"NIKON Z 8 Ver.";
        let creator = bytes
            .windows(signature.len())
            .position(|s| s == signature)
            .unwrap();
        let header = jpeg::probe(&mut Cursor::new(&bytes), bytes.len() as u64, || false).unwrap();
        // This camera has a little-endian MP entry table at TIFF + 50.
        let tiff = bytes.windows(4).position(|s| s == b"MPF\0").unwrap() + 4;
        let length = tiff + 50 + 4;
        // Each mutation leaves the primary raster intact.
        for (name, offset) in [
            ("edited.jpg", creator),
            ("length.jpg", length),
            ("stale.jpg", header.previews[1].offset as usize),
        ] {
            let mut changed = bytes.clone();
            changed[offset] ^= 1;
            assert!(jpeg_interim_base(&changed, (8256, 5504), || false).is_none());
            let path = cache.path().join(name);
            std::fs::write(&path, changed).unwrap();
            assert_eq!(
                load(&path).image_facts.unwrap().source.origin,
                crate::types::ImageOrigin::PrimaryImage
            );
        }
    }

    /// External photographs are opt-in and never checked into the repository.
    #[test]
    fn external_jpeg_fixture_uses_mpf_and_bounds() {
        let Some(path) = std::env::var_os("OXY_JPEG_FIXTURE").map(std::path::PathBuf::from) else {
            return;
        };
        let mut reader =
            BufReader::with_capacity(jpeg::HEADER_BUFFER, std::fs::File::open(&path).unwrap());
        let length = reader.get_ref().metadata().unwrap().len();
        let header = jpeg::probe(&mut reader, length, || false).unwrap();
        assert!(header.complete);
        assert!(!header.previews.is_empty(), "{header:?}");
        println!("primary header: {header:?}");
        for range in &header.previews {
            reader.seek(SeekFrom::Start(range.offset)).unwrap();
            let mut bytes = vec![0; range.length.min(68 * 1024) as usize];
            reader.read_exact(&mut bytes).unwrap();
            let child = jpeg::probe(&mut Cursor::new(bytes), range.length, || false);
            println!("candidate header: {child:?}");
        }
        let directory = tempfile::tempdir().unwrap();
        let started = std::time::Instant::now();
        let result = thumbnail(
            &path,
            directory.path(),
            RenderLevel::Thumbnail,
            DecodePriority::Visible,
            &CancellationToken::default(),
        )
        .unwrap();
        assert!(result.width <= 512 && result.height <= 512);
        assert_eq!(result.width.max(result.height), 512);
        assert_eq!(result.kind, PreviewKind::Embedded);
        let diagnostics = result.diagnostics.as_ref().unwrap();
        assert!(diagnostics.queue_wait_ms.unwrap() <= diagnostics.total_ms.unwrap());
        assert!(
            diagnostics.source_read_bytes.unwrap() < length / 4,
            "{diagnostics:?}"
        );
        println!("read diagnostics: {diagnostics:?}");
        let output = std::fs::read(&result.path).unwrap();
        assert!(output.len() <= crate::delivery::THUMBNAIL_BYTES as usize);
        println!(
            "MPF thumbnail: {}x{}, {} bytes, {:?}",
            result.width,
            result.height,
            output.len(),
            started.elapsed()
        );
        if let Some(output_path) = std::env::var_os("OXY_JPEG_OUTPUT") {
            std::fs::write(output_path, output).unwrap();
        }
    }
}
