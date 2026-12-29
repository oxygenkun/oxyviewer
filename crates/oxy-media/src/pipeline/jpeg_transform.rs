//! Shared JPEG thumbnail encoding for camera previews and cached representations.
mod thumbnail;

use crate::control::CancellationToken;
use crate::{
    MediaError,
    backends::libjpeg::{self, DecodePlan},
    cache::{
        ArtifactPresentation, CacheColorState, OrientationState, PixelDimensions, SharpeningState,
    },
    decode_control::{self, DecodePriority},
    delivery::{Delivery, THUMBNAIL_EDGE, THUMBNAIL_LIMITS},
    formats::jpeg::{self, Header},
};
use image::{
    ImageDecoder, ImageEncoder,
    codecs::jpeg::{JpegDecoder, JpegEncoder},
    metadata::Orientation,
};
use std::{io::Cursor, sync::Arc};

/// Encoded pixels and their presentation travel together to the publication boundary.
pub(crate) struct EncodedJpegThumbnail {
    pub facts: crate::types::ArtifactFacts,
    pub bytes: Arc<[u8]>,
    pub dimensions: PixelDimensions,
    pub presentation: ArtifactPresentation,
}

pub(super) struct ConversionPlan {
    pub cost: usize,
    pub decode: DecodePlan,
}

fn streaming_plan(
    encoded_dimensions: crate::types::EncodedDimensions,
    bytes: u64,
    metadata_bytes: u64,
) -> Result<ConversionPlan, MediaError> {
    let decode = libjpeg::plan_decode(encoded_dimensions, THUMBNAIL_EDGE);
    // Reserve the source, metadata copy, reduced RGB, resampling buffers and scratch.
    let inputs = bytes
        .checked_add(metadata_bytes)
        .ok_or(MediaError::InvalidMediaRequest)?;
    Ok(ConversionPlan {
        cost: super::pixels::estimate(decode.output.0, 6, inputs)?,
        decode,
    })
}

pub(super) fn plan_conversion(
    header: &Header,
    bytes: &[u8],
    cancellation: &CancellationToken,
) -> Result<ConversionPlan, MediaError> {
    let dimensions = header
        .encoded_dimensions
        .ok_or(MediaError::InvalidMediaRequest)?;
    let metadata = header.metadata_prefix(bytes).unwrap_or(bytes);
    let mut plan = streaming_plan(dimensions, bytes.len() as u64, metadata.len() as u64)?;
    let remaining = decode_control::CONVERSION_BYTES.saturating_sub(plan.cost);
    let estimate = super::pixels::pixel_bytes(dimensions.0, 6)?;
    // Small reservations can share both conversion slots even at the
    // conservative 4:4:4 estimate. Avoid a second header parse for them.
    let fits = estimate <= remaining as u64;
    if fits && plan.cost + estimate as usize <= decode_control::CONVERSION_BYTES / 2 {
        plan.cost += estimate as usize;
        return Ok(plan);
    }

    // A single-scan camera JPEG needs no whole-image coefficients. Otherwise
    // preserve ordinary multi-scan admission, including on an inconclusive
    // probe. Oversized estimates still require a proven bounded block count.
    let prefix = &bytes[..bytes.len().min(1024 * 1024)];
    let cost = match libjpeg::coefficient_bytes(prefix, dimensions, cancellation) {
        Err(MediaError::Cancelled) => return Err(MediaError::Cancelled),
        Ok(0) => 0,
        _ if fits => {
            plan.cost += estimate as usize;
            return Ok(plan);
        }
        Ok(cost) if cost <= remaining as u64 => cost,
        _ => 0,
    };
    plan.cost += cost as usize;
    plan.decode = plan.decode.with_coefficient_limit(cost);
    Ok(plan)
}

pub(crate) fn encode_jpeg_thumbnail(
    bytes: Vec<u8>,
    priority: DecodePriority,
    cancellation: &CancellationToken,
) -> Result<EncodedJpegThumbnail, MediaError> {
    let header = jpeg::probe(&mut Cursor::new(&bytes), bytes.len() as u64, || {
        cancellation.is_cancelled()
    })?;
    header
        .encoded_dimensions
        .ok_or_else(|| MediaError::CacheArtifact("camera JPEG has no dimensions".into()))?;
    let conversion = plan_conversion(&header, &bytes, cancellation)?;
    let _permit = decode_control::acquire_conversion(priority, conversion.cost, &|| {
        cancellation.is_cancelled()
    })?;
    normalize(&bytes, &header, None, conversion.decode, cancellation)
}

pub(super) fn presentation(srgb: bool) -> ArtifactPresentation {
    ArtifactPresentation {
        geometry: None,
        orientation: OrientationState::Applied,
        color: if srgb {
            CacheColorState::Srgb
        } else {
            CacheColorState::EmbeddedOrUnknown
        },
        sharpening: SharpeningState::None,
    }
}

pub(super) struct DecodedJpeg {
    pub image: image::DynamicImage,
    pub facts: crate::types::ArtifactFacts,
    pub profile: Option<Vec<u8>>,
    pub presentation: ArtifactPresentation,
}

pub(super) fn decode_frame(
    bytes: &[u8],
    primary: &Header,
    embedded: Option<&Header>,
    plan: DecodePlan,
    target: u32,
    cancellation: &CancellationToken,
) -> Result<DecodedJpeg, MediaError> {
    let timing = std::env::var_os("OXY_ANALYSIS_TIMING").is_some();
    let started = std::time::Instant::now();
    let header = embedded.unwrap_or(primary);
    let mut decoder =
        JpegDecoder::new(Cursor::new(header.metadata_prefix(bytes).unwrap_or(bytes)))?;
    let mut profile = jpeg::color::profile(header, decoder.icc_profile()?)?;
    if let Some(profile) = &profile {
        let profile = lcms2::Profile::new_icc(profile)
            .map_err(|error| MediaError::Color(error.to_string()))?;
        if profile.color_space() != lcms2::ColorSpaceSignature::RgbData {
            return Err(MediaError::Color(
                "JPEG thumbnail needs an RGB ICC profile".into(),
            ));
        }
    }
    let orientation = if embedded.is_some() {
        Orientation::from_exif(primary.exif.orientation.unwrap_or(1) as u8)
            .unwrap_or(Orientation::NoTransforms)
    } else {
        decoder.orientation()?
    };
    if profile.is_none() && primary.exif.srgb && !primary.has_icc {
        profile = Some(
            lcms2::Profile::new_srgb()
                .icc()
                .map_err(|error| MediaError::Color(error.to_string()))?,
        );
    }
    if cancellation.is_cancelled() {
        return Err(MediaError::Cancelled);
    }
    let source_encoded = crate::types::EncodedDimensions(decoder.dimensions().into());
    let reference = primary
        .encoded_dimensions
        .unwrap_or(source_encoded)
        .to_display(primary.exif.orientation.unwrap_or(1) as u8);
    let mut facts = crate::media_source::source_facts(
        if embedded.is_some() {
            crate::types::ImageOrigin::EmbeddedPreview
        } else {
            crate::types::ImageOrigin::PrimaryImage
        },
        "jpeg-image".into(),
        source_encoded,
        orientation.to_exif(),
        reference,
    );
    drop(decoder);
    let metadata_elapsed = started.elapsed();
    let started = std::time::Instant::now();
    cancellation.start_decode();
    let image = crate::backends::libjpeg::decode_scaled(bytes, plan, cancellation)?;
    let decode_elapsed = started.elapsed();
    let started = std::time::Instant::now();
    // Resize before orientation avoids a second full-size rotation allocation.
    let target = target.min(image.width().max(image.height()));
    // Keep thumbnail rendering byte-compatible; accelerate full-frame pixel
    // preparation above the thumbnail tier without adding worker threads.
    let mut image = if target > THUMBNAIL_EDGE {
        super::resize::rgb_frame(image, target)?
    } else {
        thumbnail::resize(image, target, cancellation)?
    };
    let resize_elapsed = started.elapsed();
    let started = std::time::Instant::now();
    image.apply_orientation(orientation);
    if timing {
        eprintln!(
            "jpeg_timing metadata_ms={:.3} decode_ms={:.3} resize_ms={:.3} orient_ms={:.3}",
            metadata_elapsed.as_secs_f64() * 1000.,
            decode_elapsed.as_secs_f64() * 1000.,
            resize_elapsed.as_secs_f64() * 1000.,
            started.elapsed().as_secs_f64() * 1000.
        );
    }
    if cancellation.is_cancelled() {
        return Err(MediaError::Cancelled);
    }
    let dimensions = PixelDimensions {
        width: image.width(),
        height: image.height(),
    };
    facts.processing.push(crate::types::ImageOperation::Decode {
        backend: "libjpeg".into(),
    });
    facts.resize(crate::types::DisplayDimensions(dimensions));
    if orientation.to_exif() != 1 {
        facts.processing.push(crate::types::ImageOperation::Orient {
            exif: orientation.to_exif(),
        });
    }
    facts.encoded_dimensions = crate::types::EncodedDimensions(dimensions);
    facts.exif_orientation = 1;
    Ok(DecodedJpeg {
        image,
        facts,
        profile,
        presentation: presentation(
            primary.exif.srgb && !primary.has_icc && !embedded.is_some_and(|header| header.has_icc),
        ),
    })
}

pub(super) fn normalize(
    bytes: &[u8],
    primary: &Header,
    embedded: Option<&Header>,
    plan: DecodePlan,
    cancellation: &CancellationToken,
) -> Result<EncodedJpegThumbnail, MediaError> {
    let DecodedJpeg {
        image,
        mut facts,
        profile,
        presentation,
    } = decode_frame(bytes, primary, embedded, plan, THUMBNAIL_EDGE, cancellation)?;
    let dimensions = facts.display_dimensions.0;
    let mut bytes = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut bytes, 90);
    if let Some(profile) = profile {
        encoder
            .set_icc_profile(profile)
            .map_err(|error| MediaError::Color(error.to_string()))?;
    }
    encoder.encode_image(&image)?;
    if THUMBNAIL_LIMITS.classify(dimensions, bytes.len() as u64) != Delivery::Direct {
        return Err(MediaError::CacheArtifact(
            "normalized JPEG exceeds thumbnail delivery budget".into(),
        ));
    }
    facts.processing.push(crate::types::ImageOperation::Encode {
        format: "jpeg".into(),
    });
    facts.byte_integrity = crate::types::ByteIntegrity::Reencoded;
    Ok(EncodedJpegThumbnail {
        facts,
        bytes: bytes.into(),
        dimensions,
        presentation,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::DynamicImage;
    #[test]
    fn large_camera_thumbnail_reserves_reduced_rgb_source_and_metadata() {
        let source = crate::types::EncodedDimensions((11648, 8736).into());
        let plan = streaming_plan(source, 68_000_000, 65536).unwrap();
        assert_eq!(plan.decode.output.0, (1456, 1092).into());
        assert!(plan.cost < decode_control::CONVERSION_BYTES);
        assert!(plan.cost >= 68_000_000 + 65536 + 1456 * 1092 * 6);
        let large = streaming_plan(source, 128 * 1024 * 1024, 128 * 1024 * 1024).unwrap();
        assert!(large.cost > decode_control::CONVERSION_BYTES);
        assert!(streaming_plan(source, u64::MAX, 1).is_err());
    }

    #[test]
    fn thumbnail_charges_entropy_once_and_keeps_exif_and_icc() {
        let mut bytes = Vec::new();
        let mut encoder = JpegEncoder::new(&mut bytes);
        encoder
            .set_icc_profile(lcms2::Profile::new_srgb().icc().unwrap())
            .unwrap();
        encoder
            .set_exif_metadata(vec![
                b'I', b'I', 42, 0, 8, 0, 0, 0, 1, 0, 0x12, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0,
                0, 0,
            ])
            .unwrap();
        encoder
            .encode_image(&DynamicImage::new_rgb8(80, 60))
            .unwrap();
        let mut header =
            jpeg::probe(&mut Cursor::new(&bytes), bytes.len() as u64, || false).unwrap();
        let cancellation = CancellationToken::default();
        let plan = plan_conversion(&header, &bytes, &cancellation).unwrap();
        let prefix = header.metadata_prefix(&bytes).unwrap();
        assert!(prefix.len() < bytes.len());
        let decoded = decode_frame(
            &bytes,
            &header,
            None,
            plan.decode,
            THUMBNAIL_EDGE,
            &cancellation,
        )
        .unwrap();
        assert_eq!(decoded.image.width(), 60);
        assert_eq!(decoded.image.height(), 80);
        assert!(decoded.profile.is_some());

        header.scan_length_offset = None;
        let fallback = plan_conversion(&header, &bytes, &cancellation).unwrap();
        assert_eq!(fallback.cost - plan.cost, bytes.len() - prefix.len());
    }

    #[test]
    fn two_streaming_camera_thumbnails_fit_without_weakening_multiscan_admission() {
        // Simulate a 24 MP camera header without allocating the original pixels.
        let mut bytes = Vec::new();
        JpegEncoder::new(&mut bytes)
            .encode_image(&DynamicImage::new_rgb8(64, 32))
            .unwrap();
        let sof = bytes.windows(2).position(|m| m == [0xff, 0xc0]).unwrap();
        let sos = bytes.windows(2).position(|m| m == [0xff, 0xda]).unwrap();
        bytes.truncate(sos + 14);
        bytes[sof + 5..sof + 7].copy_from_slice(&4000_u16.to_be_bytes());
        bytes[sof + 7..sof + 9].copy_from_slice(&6000_u16.to_be_bytes());
        let header = jpeg::probe(&mut Cursor::new(&bytes), bytes.len() as u64, || false).unwrap();
        let cancel = CancellationToken::default();
        let plan = plan_conversion(&header, &bytes, &cancel).unwrap();
        let streaming = streaming_plan(
            header.encoded_dimensions.unwrap(),
            bytes.len() as u64,
            bytes.len() as u64,
        )
        .unwrap();
        assert_eq!(plan.cost, streaming.cost);
        assert!(plan.cost * 2 <= decode_control::CONVERSION_BYTES);

        // Replacing the input with a multi-scan stream after the probe must
        // be rejected by libjpeg before allocating the coefficient arrays.
        bytes[sof + 1] = 0xc2;
        bytes[sos + 12] = 0;
        let error = libjpeg::decode_scaled(&bytes, plan.decode, &cancel).unwrap_err();
        assert!(error.to_string().contains("Multiple JPEG scans"), "{error}");
        let conservative = streaming.cost + 6000 * 4000 * 6;
        assert_eq!(
            plan_conversion(&header, &bytes, &cancel).unwrap().cost,
            conservative
        );
        // An incomplete prefix still has the original conservative path.
        let removed = bytes.len() - sos;
        bytes.truncate(sos);
        let fallback = plan_conversion(&header, &bytes, &cancel).unwrap();
        assert_eq!(fallback.cost + 2 * removed, conservative);
        cancel.cancel();
        assert!(matches!(
            plan_conversion(&header, &bytes, &cancel),
            Err(MediaError::Cancelled)
        ));
    }

    #[test]
    fn large_progressive_thumbnail_reserves_padded_blocks_and_rechecks_input() {
        let mut bytes = Vec::new();
        JpegEncoder::new(&mut bytes)
            .encode_image(&DynamicImage::new_rgb8(64, 32))
            .unwrap();
        let sof = bytes.windows(2).position(|m| m == [0xff, 0xc0]).unwrap();
        let sos = bytes.windows(2).position(|m| m == [0xff, 0xda]).unwrap();
        bytes.truncate(sos + 14);
        bytes[sof + 1] = 0xc2;
        bytes[sof + 5..sof + 7].copy_from_slice(&6337_u16.to_be_bytes());
        bytes[sof + 7..sof + 9].copy_from_slice(&9505_u16.to_be_bytes());
        bytes[sof + 11] = 0x22;
        bytes[sos + 12] = 0;
        let source = crate::types::EncodedDimensions((9505, 6337).into());
        let cancellation = CancellationToken::default();
        let header = jpeg::probe(&mut Cursor::new(&bytes), bytes.len() as u64, || false).unwrap();
        let plan = plan_conversion(&header, &bytes, &cancellation).unwrap();
        let streaming = streaming_plan(source, bytes.len() as u64, bytes.len() as u64).unwrap();
        let blocks = 595 * 397 * 6;
        let row_table = 397 * 4 * size_of::<usize>();
        assert_eq!(plan.cost - streaming.cost, blocks * 128 + row_table);
        assert!(plan.cost <= decode_control::CONVERSION_BYTES);

        // Substituting a 4:4:4 stream with the exact same dimensions must
        // fail before libjpeg allocates coefficients or reads entropy.
        bytes[sof + 11] = 0x11;
        let rejected = plan_conversion(&header, &bytes, &cancellation).unwrap();
        assert_eq!(rejected.cost, streaming.cost);
        for decode in [plan.decode, rejected.decode] {
            let error = libjpeg::decode_scaled(&bytes, decode, &cancellation).unwrap_err();
            assert!(error.to_string().contains("Multiple JPEG scans"), "{error}");
        }
        cancellation.cancel();
        assert!(matches!(
            plan_conversion(&header, &bytes, &cancellation),
            Err(MediaError::Cancelled)
        ));
    }

    #[test]
    fn incomplete_or_invalid_embedded_icc_never_inherits_srgb() {
        let mut encoded = Vec::new();
        JpegEncoder::new(&mut encoded)
            .encode_image(&DynamicImage::new_rgb8(800, 600))
            .unwrap();
        let primary = Header {
            exif: oxy_metadata_parser::jpeg_preview::ExifPresentation {
                srgb: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let child = Header {
            has_icc: true,
            ..Default::default()
        };
        assert!(matches!(
            normalize(
                &encoded,
                &primary,
                Some(&child),
                libjpeg::plan_decode(
                    crate::types::EncodedDimensions(PixelDimensions {
                        width: 800,
                        height: 600
                    }),
                    THUMBNAIL_EDGE
                ),
                &CancellationToken::default()
            ),
            Err(MediaError::Color(_))
        ));
    }

    #[test]
    fn all_exif_orientations_preserve_corner_pixels_and_profile() {
        let mut source = image::RgbImage::new(100, 60);
        for (x, y, pixel) in source.enumerate_pixels_mut() {
            *pixel = image::Rgb(if y < 30 {
                if x < 50 { [230, 10, 10] } else { [10, 230, 10] }
            } else if x < 50 {
                [10, 10, 230]
            } else {
                [230, 230, 10]
            });
        }
        let original = DynamicImage::ImageRgb8(source);
        let mut encoded = Vec::new();
        JpegEncoder::new_with_quality(&mut encoded, 95)
            .encode_image(&original)
            .unwrap();
        for orientation in 1..=8 {
            let header = Header {
                exif: oxy_metadata_parser::jpeg_preview::ExifPresentation {
                    orientation: Some(orientation),
                    srgb: true,
                    ..Default::default()
                },
                ..Default::default()
            };
            let EncodedJpegThumbnail {
                bytes, dimensions, ..
            } = normalize(
                &encoded,
                &header,
                Some(&header),
                libjpeg::plan_decode(
                    crate::types::EncodedDimensions(PixelDimensions {
                        width: 100,
                        height: 60,
                    }),
                    THUMBNAIL_EDGE,
                ),
                &CancellationToken::default(),
            )
            .unwrap();
            let mut expected = original.clone();
            expected.apply_orientation(Orientation::from_exif(orientation as u8).unwrap());
            let actual = image::load_from_memory(&bytes).unwrap().to_rgb8();
            assert_eq!(
                (dimensions.width, dimensions.height),
                (expected.width(), expected.height())
            );
            let expected = expected.to_rgb8();
            for (x, y) in [
                (10, 10),
                (10, actual.height() - 11),
                (actual.width() - 11, 10),
                (actual.width() - 11, actual.height() - 11),
            ] {
                for (actual, expected) in actual
                    .get_pixel(x, y)
                    .0
                    .into_iter()
                    .zip(expected.get_pixel(x, y).0)
                {
                    assert!((i16::from(actual) - i16::from(expected)).abs() < 15);
                }
            }
            assert!(
                JpegDecoder::new(Cursor::new(bytes))
                    .unwrap()
                    .icc_profile()
                    .unwrap()
                    .is_some()
            );
        }
    }
}
