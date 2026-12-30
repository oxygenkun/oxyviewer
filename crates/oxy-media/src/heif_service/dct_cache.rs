//! HEIF tile adaptation and file ownership for coefficient-cache generation.
use super::{HeifTileData, tile_cache::PositionedTile};
use crate::{
    MediaError,
    backends::libjpeg::stitch::{JpegTile, StitchOutcome, encode_cache_rgb, stitch_coefficients},
    cache::{ArtifactPresentation, CacheColorState},
    media_source::PixelDimensions,
};
use std::{
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

/// Returns false only for unsupported inputs; cancellation and I/O propagate.
pub(super) fn write_tiles(
    width: u32,
    height: u32,
    tiles: &[PositionedTile],
    destination: &Path,
    cancel: &AtomicBool,
) -> Result<bool, MediaError> {
    if cancel.load(Ordering::Acquire) {
        return Err(MediaError::Cancelled);
    }
    let Some(inputs) = tiles
        .iter()
        .map(|positioned| {
            let HeifTileData::Jpeg(bytes) = &positioned.tile.payload else {
                return None;
            };
            Some(JpegTile {
                bytes,
                x: positioned.x,
                y: positioned.y,
                width: positioned.tile.width,
                height: positioned.tile.height,
            })
        })
        .collect::<Option<Vec<_>>>()
    else {
        return Ok(false);
    };
    // The pixel fallback publishes with no-clobber semantics. Never leave an
    // empty or partial coefficient file at its destination on rejection.
    let mut file = tempfile::NamedTempFile::new_in(destination.parent().unwrap_or(Path::new(".")))?;
    match stitch_coefficients(
        PixelDimensions { width, height },
        &inputs,
        256 * 1024 * 1024,
        &mut file,
        &|| cancel.load(Ordering::Acquire),
    )? {
        StitchOutcome::Stitched(stats) => {
            file.persist_noclobber(destination).map_err(|e| e.error)?;
            eprintln!("HEIF DCT cache: {stats:?}");
            Ok(true)
        }
        StitchOutcome::Unsupported(reason) => {
            eprintln!("HEIF DCT fallback: {reason}");
            Ok(false)
        }
    }
}

/// The foreground already decoded these tiles. Keep the cache encoder on
/// that exact canvas and stop between scanlines when the selection changes.
pub(super) fn write_pixel_fallback(
    image: &image::DynamicImage,
    destination: &Path,
    presentation: ArtifactPresentation,
    cancel: &AtomicBool,
) -> Result<(), MediaError> {
    let cancelled = || cancel.load(Ordering::Acquire);
    let fallback = || {
        crate::pipeline::heif::artifact::write_session_jpeg(
            image,
            destination,
            presentation,
            &cancelled,
        )
    };
    if presentation.color != CacheColorState::EmbeddedOrUnknown {
        return fallback();
    }
    let temporary =
        || tempfile::NamedTempFile::new_in(destination.parent().unwrap_or(Path::new(".")));
    let file = match image {
        image::DynamicImage::ImageRgb8(rgb) => {
            let mut file = temporary()?;
            encode_cache_rgb(rgb, &mut file, &cancelled)?;
            file
        }
        // Windows CPU sharpening produces RGBA tiles. Feed their assembled
        // rows directly to the same 4:4:4 encoder, without another RGB frame.
        #[cfg(windows)]
        image::DynamicImage::ImageRgba8(rgba) => {
            let mut file = temporary()?;
            crate::backends::libjpeg::stitch::encode_cache_rgba(rgba, &mut file, &cancelled)?;
            file
        }
        _ => return fallback(),
    };
    file.as_file().sync_all()?;
    if cancelled() {
        return Err(MediaError::Cancelled);
    }
    file.persist_noclobber(destination).map_err(|e| e.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::heif_service::HeifTile;
    use std::sync::Arc;

    fn tile(x: u32, y: u32, width: u32, height: u32, quality: u8) -> PositionedTile {
        let pixels = image::RgbImage::from_fn(width, height, |a, b| {
            image::Rgb([
                ((a + x) * 13 % 256) as u8,
                ((b + y) * 17 % 256) as u8,
                ((a + b) * 7 % 256) as u8,
            ])
        });
        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, quality)
            .encode_image(&image::DynamicImage::ImageRgb8(pixels))
            .unwrap();
        PositionedTile {
            x,
            y,
            tile: HeifTile {
                width,
                height,
                payload: HeifTileData::Jpeg(Arc::from(bytes)),
            },
        }
    }

    #[test]
    fn stitches_pixels_with_partial_outer_edges_and_reordered_tiles() {
        let tiles = [
            tile(16, 16, 13, 11, 90),
            tile(0, 0, 16, 16, 90),
            tile(16, 0, 13, 16, 90),
            tile(0, 16, 16, 11, 90),
        ];
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("stitched.jpg");
        assert!(write_tiles(29, 27, &tiles, &out, &AtomicBool::new(false)).unwrap());
        let actual = image::ImageReader::open(&out)
            .unwrap()
            .with_guessed_format()
            .unwrap()
            .decode()
            .unwrap()
            .into_rgba8();
        let expected = super::super::tile_cache::assemble(29, 27, &tiles, &AtomicBool::new(false))
            .unwrap()
            .into_rgba8();
        assert_eq!(actual, expected);
    }

    #[test]
    fn real_ffmpeg_tiles_preserve_pixels_with_and_without_sharpening() {
        let Some(fixture) = crate::sony_hif_fixture() else {
            eprintln!("skipping: set OXY_HIF_FIXTURE to verify real JPEG tiles");
            return;
        };
        if crate::backends::ffmpeg_heif::capability().is_err() {
            return;
        }
        let dimensions = crate::backends::libheif::dimensions(&fixture).unwrap();
        let directory = tempfile::tempdir().unwrap();
        for sharpen in [false, true] {
            let mut decoded_tiles = Vec::new();
            crate::backends::ffmpeg_heif::decode_full_jpeg_tiles(
                &fixture,
                dimensions,
                sharpen,
                &|| false,
                |tile| {
                    decoded_tiles.push(tile);
                    Ok(())
                },
            )
            .unwrap();
            let mut tiles = decoded_tiles
                .into_iter()
                .map(|tile| PositionedTile {
                    x: tile.x,
                    y: tile.y,
                    tile: HeifTile {
                        width: tile.width,
                        height: tile.height,
                        payload: HeifTileData::Jpeg(Arc::from(tile.jpeg)),
                    },
                })
                .collect::<Vec<_>>();
            tiles.reverse();
            let path = directory.path().join(format!("stitched-{sharpen}.jpg"));
            assert!(
                write_tiles(
                    dimensions.width,
                    dimensions.height,
                    &tiles,
                    &path,
                    &AtomicBool::new(false)
                )
                .unwrap()
            );
            let actual = image::open(&path).unwrap().into_rgb8();
            for tile in &tiles {
                let HeifTileData::Jpeg(bytes) = &tile.tile.payload else {
                    unreachable!()
                };
                let decoded = image::load_from_memory(bytes).unwrap().into_rgb8();
                for row in 0..tile.tile.height {
                    let offset = ((row + tile.y) * dimensions.width + tile.x) as usize * 3;
                    let input = row as usize * tile.tile.width as usize * 3;
                    let length = tile.tile.width as usize * 3;
                    assert_eq!(
                        &actual.as_raw()[offset..offset + length],
                        &decoded.as_raw()[input..input + length]
                    );
                }
            }
        }
    }

    #[test]
    #[cfg(windows)]
    fn windows_display_rgba_matches_the_rgb_cache_without_an_invented_profile() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("display.jpg");
        let mut presentation = crate::pipeline::heif::artifact::backend_presentation(
            crate::pipeline::heif::planner::HeifBackend::FfmpegRgbaFallback,
        );
        presentation.sharpening = crate::cache::SharpeningState::Display;
        let image = image::DynamicImage::ImageRgba8(image::RgbaImage::from_fn(73, 39, |x, y| {
            image::Rgba([x as u8 * 3, y as u8 * 6, 210, (x + y) as u8])
        }));
        let cancelled = AtomicBool::new(true);
        assert!(matches!(
            write_pixel_fallback(&image, &out, presentation, &cancelled),
            Err(MediaError::Cancelled)
        ));
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
        cancelled.store(false, Ordering::Release);
        let mut expected = Vec::new();
        encode_cache_rgb(&image.to_rgb8(), &mut expected, &|| false).unwrap();
        write_pixel_fallback(&image, &out, presentation, &cancelled).unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), expected);
        assert!(write_pixel_fallback(&image, &out, presentation, &cancelled).is_err());
        assert_eq!(std::fs::read(&out).unwrap(), expected);
    }

    #[test]
    fn cancelled_display_write_skips_the_assembled_tiles() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("display.jpg");
        let mut presentation = crate::pipeline::artifact::applied_srgb();
        presentation.sharpening = crate::cache::SharpeningState::Display;
        let image = image::DynamicImage::new_rgb8(32, 16);
        let result = write_pixel_fallback(&image, &out, presentation, &AtomicBool::new(true));
        assert!(matches!(result, Err(MediaError::Cancelled)));
        assert!(!out.exists());
    }

    #[test]
    fn incompatible_quantization_leaves_the_output_for_pixel_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("display.jpg");
        let tiles = [tile(0, 0, 16, 16, 90), tile(16, 0, 16, 16, 80)];
        let cancel = AtomicBool::new(false);
        assert!(!write_tiles(32, 16, &tiles, &out, &cancel).unwrap());
        assert!(!out.exists());
        let image = super::super::tile_cache::assemble(32, 16, &tiles, &cancel).unwrap();
        write_pixel_fallback(
            &image,
            &out,
            crate::pipeline::heif::artifact::backend_presentation(
                crate::pipeline::heif::planner::HeifBackend::Ffmpeg,
            ),
            &cancel,
        )
        .unwrap();
        assert_eq!(image::image_dimensions(&out).unwrap(), (32, 16));
    }

    #[test]
    fn rejects_incompatible_or_incomplete_tiles() {
        let cases = [
            vec![tile(0, 0, 16, 16, 90)],
            vec![tile(0, 0, 16, 16, 90), tile(0, 0, 16, 16, 90)],
            vec![tile(0, 0, 16, 16, 90), tile(16, 0, 16, 16, 80)],
            vec![tile(0, 0, 15, 16, 90), tile(15, 0, 17, 16, 90)],
        ];
        for tiles in cases {
            let out = tempfile::NamedTempFile::new().unwrap();
            assert!(!matches!(
                write_tiles(32, 16, &tiles, out.path(), &AtomicBool::new(false)),
                Ok(true)
            ));
            assert_eq!(out.as_file().metadata().unwrap().len(), 0);
        }
        let mut corrupt = tile(0, 0, 32, 16, 90);
        corrupt.tile.payload = HeifTileData::Jpeg(Arc::from(&b"not jpeg"[..]));
        let out = tempfile::NamedTempFile::new().unwrap();
        assert!(write_tiles(32, 16, &[corrupt], out.path(), &AtomicBool::new(false)).is_err());
    }

    #[test]
    fn rejects_chroma_subsampling_before_reading_coefficients() {
        let mut tile = tile(0, 0, 16, 16, 90);
        let HeifTileData::Jpeg(bytes) = &tile.tile.payload else {
            unreachable!()
        };
        let mut bytes = bytes.to_vec();
        let sof = bytes
            .windows(2)
            .position(|bytes| bytes == [0xff, 0xc0])
            .unwrap();
        // A legal 4:2:2 SOF header; the untouched entropy payload must not be read.
        bytes[sof + 11] = 0x21;
        tile.tile.payload = HeifTileData::Jpeg(Arc::from(bytes));
        let out = tempfile::NamedTempFile::new().unwrap();
        assert!(!write_tiles(16, 16, &[tile], out.path(), &AtomicBool::new(false)).unwrap());
        assert_eq!(out.as_file().metadata().unwrap().len(), 0);
    }
}
