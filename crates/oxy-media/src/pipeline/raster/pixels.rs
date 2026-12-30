use crate::control::CancellationToken;
use crate::pipeline::{
    input::{MediaPixels, check_cancelled},
    pixels::{estimate, finish, fit, orient, pixel_bytes},
};
use crate::types::{EncodedDimensions, ImageOperation, ImageOrigin, PixelDimensions};
use crate::{CacheColorState, MediaError, SourceRevision, backends::libjpeg, decode_control};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader};
use std::path::Path;
pub(crate) fn decode_pixels(
    path: &Path,
    revision: &SourceRevision,
    target: u32,
    cancellation: &CancellationToken,
) -> Result<MediaPixels, MediaError> {
    check_cancelled(cancellation)?;
    let input = crate::media_input::MediaInput::open(path)?;
    let length = input.bytes().len() as u64;
    let reader = ImageReader::new(input.reader()).with_guessed_format()?;
    let format = reader.format();
    let dimensions: PixelDimensions = reader.into_dimensions()?.into();
    let plan = libjpeg::plan_decode(EncodedDimensions(dimensions), target);
    let cost = if format == Some(ImageFormat::Jpeg) {
        estimate(
            dimensions,
            6,
            length
                .checked_add(pixel_bytes(plan.output.0, 6)?)
                .ok_or(MediaError::InvalidMediaRequest)?,
        )?
    } else {
        estimate(dimensions, 16, length)?
    };
    let _permit = decode_control::acquire_pixel_input(cost, &|| cancellation.is_cancelled())?;
    decode_bytes_with_limit(input.bytes(), revision, target, cost, cancellation)
}

pub(crate) fn decode_with_limit(
    path: &Path,
    revision: &SourceRevision,
    target: u32,
    cost: usize,
    cancellation: &CancellationToken,
) -> Result<MediaPixels, MediaError> {
    let input = crate::media_input::MediaInput::open(path)?;
    decode_bytes_with_limit(input.bytes(), revision, target, cost, cancellation)
}

fn decode_bytes_with_limit(
    bytes: &[u8],
    revision: &SourceRevision,
    target: u32,
    cost: usize,
    cancellation: &CancellationToken,
) -> Result<MediaPixels, MediaError> {
    let mut reader = ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
    let bytes = (reader.format() == Some(ImageFormat::Jpeg)).then_some(bytes);
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(cost as u64);
    reader.limits(limits);
    decode_reader(reader, bytes, revision, target, cancellation)
}

pub(crate) fn decode_bytes(
    bytes: &[u8],
    revision: &SourceRevision,
    facts: &crate::types::ArtifactFacts,
    target: u32,
    cancellation: &CancellationToken,
) -> Result<MediaPixels, MediaError> {
    let probe = ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
    let dimensions: PixelDimensions = probe.into_dimensions()?.into();
    let cost = estimate(dimensions, 16, bytes.len() as u64)?;
    let _permit = decode_control::acquire_pixel_input(cost, &|| cancellation.is_cancelled())?;
    // The previous TIFF cache delivered the complete camera samples as
    // RGBA PNG. A reduced JPEG IDCT would change smaller analysis inputs.
    if crate::pipeline::system::is_camera_payload(facts) {
        let edge = dimensions.width.max(dimensions.height);
        let mut input = decode_bytes_with_limit(bytes, revision, edge, cost, cancellation)?;
        check_cancelled(cancellation)?;
        input.image = fit(DynamicImage::ImageRgba8(input.image.into_rgba8()), target);
        check_cancelled(cancellation)?;
        return Ok(input);
    }
    decode_bytes_with_limit(bytes, revision, target, cost, cancellation)
}

fn decode_reader<R: std::io::BufRead + std::io::Seek + Send>(
    reader: ImageReader<R>,
    jpeg: Option<&[u8]>,
    revision: &SourceRevision,
    target: u32,
    cancellation: &CancellationToken,
) -> Result<MediaPixels, MediaError> {
    check_cancelled(cancellation)?;
    let mut decoder = reader.into_decoder()?;
    let dimensions = EncodedDimensions(decoder.dimensions().into());
    let orientation = decoder.orientation()?;
    let profile =
        crate::formats::jpeg::color::resolve(jpeg.unwrap_or_default(), decoder.icc_profile()?)?;
    let mut facts = crate::media_source::source_facts(
        ImageOrigin::PrimaryImage,
        "primary".into(),
        dimensions,
        orientation.to_exif(),
        dimensions.to_display(orientation.to_exif()),
    );
    let image = if let Some(bytes) = jpeg {
        drop(decoder);
        libjpeg::decode_scaled(
            bytes,
            libjpeg::plan_decode(dimensions, target),
            cancellation,
        )?
    } else {
        DynamicImage::from_decoder(decoder)?
    };
    facts.processing.push(ImageOperation::Decode {
        backend: if jpeg.is_some() {
            "libjpeg-turbo"
        } else {
            "image"
        }
        .into(),
    });
    let mut image = fit(image, target);
    orient(&mut image, &mut facts, orientation);
    finish(
        image,
        facts,
        revision,
        CacheColorState::EmbeddedOrUnknown,
        profile,
        target,
        cancellation,
    )
}
