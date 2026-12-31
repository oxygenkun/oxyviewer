//! Decode Canon's PQ pictures in sensor orientation. Each HEVC item retains
//! its own declared size and the camera's color and codec properties. Only
//! the rightmost and bottom tiles may have samples outside the active area.

use crate::{MediaError, formats::heif::single::Item};
use image::{DynamicImage, RgbImage};
use oxy_metadata_parser::canon_pq;

#[cfg(any(windows, test))]
mod track;

#[cfg(any(windows, test))]
fn tile_sequence(
    item: &Item<'_>,
    payloads: &[&[u8]],
    cancelled: &impl Fn() -> bool,
) -> Result<crate::backends::ffmpeg_heif::hdr::Frames, MediaError> {
    let mut input = tempfile::Builder::new().suffix(".mp4").tempfile()?;
    track::write(&mut input, item, payloads, cancelled)?;
    crate::backends::ffmpeg_heif::hdr::canon_frames(
        input.path(),
        item.coded,
        payloads.len(),
        cancelled,
    )
}

#[cfg(any(windows, test))]
pub(crate) fn native_preview(
    data: &[u8],
    table: &[u8],
    cancelled: &impl Fn() -> bool,
) -> Result<RgbImage, MediaError> {
    if cancelled() {
        return Err(MediaError::Cancelled);
    }
    let preview = canon_pq::preview(data).ok_or(MediaError::UnqualifiedFrameRepresentation)?;
    // libheif checks ispe against the HEVC surface. The parser has already
    // verified the padded SPS height, independently of the active crop.
    let item = Item {
        coded: (preview.coded.0, preview.coded.1.next_multiple_of(16)),
        rotation: 0,
        config: preview.config,
        color: preview.color,
        pixels: preview.pixels,
    };
    let bytes = item
        .wrap(preview.payload)
        .ok_or(MediaError::UnqualifiedFrameRepresentation)?;
    use crate::backends::libheif::hdr;
    hdr::decode(
        &bytes,
        item.coded,
        preview.active,
        hdr::PreviewTable::CanonPq(table),
        cancelled,
    )
}

pub(crate) fn decode(
    data: &[u8],
    cancelled: impl Fn() -> bool,
) -> Result<DynamicImage, MediaError> {
    let preview = canon_pq::preview(data).ok_or(MediaError::UnqualifiedFrameRepresentation)?;
    let item = Item {
        coded: preview.coded,
        rotation: 0,
        config: preview.config,
        color: preview.color,
        pixels: preview.pixels,
    };
    assemble(preview.active, &item, &[preview.payload], cancelled)
}

pub(crate) fn full(data: &[u8], cancelled: impl Fn() -> bool) -> Result<DynamicImage, MediaError> {
    if cancelled() {
        return Err(MediaError::Cancelled);
    }
    let grid = canon_pq::full(data).ok_or(MediaError::UnqualifiedFrameRepresentation)?;
    let item = Item {
        coded: grid.tile,
        rotation: 0,
        config: grid.config,
        color: grid.color,
        pixels: grid.pixels,
    };
    assemble(grid.active, &item, &grid.items, cancelled)
}

fn assemble(
    (width, height): (u32, u32),
    item: &Item<'_>,
    payloads: &[&[u8]],
    cancelled: impl Fn() -> bool,
) -> Result<DynamicImage, MediaError> {
    let (tw, th) = item.coded;
    if width.min(height) == 0
        || width.max(height) > 8192
        || tw.min(th) == 0
        || tw.max(th) > 4096
        || payloads.len() > 64
    {
        return Err(MediaError::UnqualifiedFrameRepresentation);
    }
    let columns = width.div_ceil(tw);
    let rows = height.div_ceil(th);
    if payloads.len() != (columns * rows) as usize {
        return Err(MediaError::UnqualifiedFrameRepresentation);
    }

    // Read the Windows sequence directly into the active canvas. Other
    // decoders keep at most one tile alongside it.
    #[cfg(windows)]
    let mut sequence = (payloads.len() > 1)
        .then(|| tile_sequence(item, payloads, &cancelled))
        .transpose()?;
    let mut output = RgbImage::new(width, height);
    for (index, payload) in payloads.iter().enumerate() {
        if cancelled() {
            return Err(MediaError::Cancelled);
        }
        let x = (index as u32 % columns) * tw;
        let y = (index as u32 / columns) * th;
        #[cfg(target_os = "macos")]
        let tile = {
            let bytes = item
                .wrap(payload)
                .ok_or(MediaError::UnqualifiedFrameRepresentation)?;
            crate::backends::apple_image_io::decode_heif_bytes(&bytes, item.coded)?.into_rgba8()
        };
        #[cfg(windows)]
        let tile = if let Some(frames) = &mut sequence {
            frames.read_into(&mut output, (x, y), &cancelled)?;
            continue;
        } else {
            let bytes = item
                .wrap(payload)
                .ok_or(MediaError::UnqualifiedFrameRepresentation)?;
            crate::backends::ffmpeg_heif::hdr::decode_canon_pq(&bytes, item.coded, &cancelled)?
                .into_rgba8()
        };
        if cancelled() {
            return Err(MediaError::Cancelled);
        }
        copy_active(&mut output, x, y, &tile);
    }
    Ok(DynamicImage::ImageRgb8(output))
}

fn copy_active(output: &mut RgbImage, x: u32, y: u32, tile: &image::RgbaImage) {
    let width = tile.width().min(output.width() - x) as usize;
    let height = tile.height().min(output.height() - y) as usize;
    let stride = output.width() as usize * 3;
    let offset = y as usize * stride + x as usize * 3;
    let rows = output.as_mut()[offset..].chunks_mut(stride);
    for (destination, source) in rows.zip(tile.rows()).take(height) {
        for (dst, src) in destination[..width * 3]
            .as_chunks_mut::<3>()
            .0
            .iter_mut()
            .zip(source)
        {
            *dst = [src[0], src[1], src[2]];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backends::ffmpeg_heif::hdr;
    #[test]
    #[ignore = "requires the Canon AJKL0637 RAW and packaged FFmpeg"]
    fn native_pq_preview_tracks_the_perceptual_reference() {
        check(&["AJKL0637.CR3"]);
    }

    #[test]
    #[ignore = "requires all ten Canon PQ RAWs and packaged FFmpeg"]
    fn native_pq_matrix() {
        check(&[
            "AJKL0637.CR3",
            "AJKC0638.CR3",
            "6585.CR3",
            "6587.CR3",
            "6588.CR3",
            "6589.CR3",
            "7881.CR3",
            "7882.CR3",
            "db-EOS_R50-4.CR3",
            "db-EOS_R50-5.CR3",
        ]);
    }

    fn check(names: &[&str]) {
        let root =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cameras");
        #[cfg(target_os = "macos")]
        let generated = crate::backends::ffmpeg_heif::test_hdr_table(16);
        #[cfg(target_os = "macos")]
        let table = generated.as_slice();
        #[cfg(windows)]
        let table = crate::backends::libheif::hdr::CANON_PQ;
        for name in names {
            let data = std::fs::read(root.join(name)).unwrap();
            let p = oxy_metadata_parser::canon_pq::preview(&data).unwrap();
            let item = Item {
                coded: p.coded,
                rotation: 0,
                config: p.config,
                color: p.color,
                pixels: p.pixels,
            };
            let bytes = item.wrap(p.payload).unwrap();
            let native = native_preview(&data, table, &|| false).unwrap();
            assert_eq!(native.dimensions(), p.active);
            let matched = hdr::canon_shared_chroma_reference(&bytes, p.coded).unwrap();
            compare(name, &native, matched, 1.0);
            let original = hdr::decode_canon_pq(&bytes, p.coded, &|| false).unwrap();
            compare(name, &native, original, 3.0);
        }
    }

    fn compare(name: &str, native: &RgbImage, reference: DynamicImage, limit: f64) {
        let reference = reference.into_rgb8();
        let mut errors = [0u64; 3];
        for (x, y, pixel) in native.enumerate_pixels() {
            let expected = reference.get_pixel(x, y);
            for i in 0..3 {
                errors[i] += u64::from(pixel[i].abs_diff(expected[i]));
            }
        }
        let mae = errors.map(|e| e as f64 / f64::from(native.width() * native.height()));
        eprintln!("{name} MAE {mae:?} limit {limit}");
        assert!(mae.into_iter().all(|v| v < limit), "{name} {mae:?}");
    }

    #[test]
    #[ignore = "requires AJKL0637.CR3 and bundled FFmpeg"]
    fn canon_pq_sequence_matches_each_independent_tile() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/cameras/AJKL0637.CR3");
        let data = std::fs::read(path).unwrap();
        let grid = canon_pq::full(&data).unwrap();
        let item = Item {
            coded: grid.tile,
            rotation: 0,
            config: grid.config,
            color: grid.color,
            pixels: grid.pixels,
        };
        assert_eq!(grid.items.len(), 4);
        assert!(matches!(
            tile_sequence(&item, &grid.items, &|| true),
            Err(MediaError::Cancelled)
        ));
        let mut frames = tile_sequence(&item, &grid.items, &|| false).unwrap();
        let mut expected = RgbImage::new(grid.active.0, grid.active.1);
        let mut direct = RgbImage::new(grid.active.0, grid.active.1);
        for (index, payload) in grid.items.iter().enumerate() {
            let bytes = item.wrap(payload).unwrap();
            let tile =
                crate::backends::ffmpeg_heif::hdr::decode_canon_pq(&bytes, item.coded, &|| false)
                    .unwrap();
            let x = index as u32 % 2 * item.coded.0;
            let y = index as u32 / 2 * item.coded.1;
            copy_active(&mut expected, x, y, &tile.into_rgba8());
            frames.read_into(&mut direct, (x, y), &|| false).unwrap();
        }
        assert!(
            direct == expected,
            "direct grid differs from individual active tiles"
        );
        assert!(frames.read(&|| false).is_err());
    }

    #[test]
    fn grid_preserves_seams_and_discards_only_trailing_padding() {
        let mut canvas = RgbImage::new(5, 3);
        for y in [0, 2] {
            for x in [0, 3] {
                let tile = image::RgbaImage::from_fn(3, 2, |i, j| {
                    image::Rgba([(i + x) as u8, (j + y) as u8, 42, 255])
                });
                copy_active(&mut canvas, x, y, &tile);
            }
        }
        for (x, y, sample) in canvas.enumerate_pixels() {
            assert_eq!(sample.0, [x as u8, y as u8, 42]);
        }
        assert!(matches!(full(&[], || true), Err(MediaError::Cancelled)));
        assert!(decode(&[], || false).is_err());
    }

    #[test]
    #[ignore = "requires unmodified Canon HDR PQ CR3 camera fixtures"]
    fn decodes_canon_pq_native_extents_before_orientation() {
        let root =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cameras");
        for (name, size) in [
            ("AJKL0637.CR3", (5472, 3648)),
            ("6585.CR3", (6000, 4000)),
            ("7881.CR3", (8192, 5464)),
        ] {
            let input = crate::media_input::MediaInput::open(&root.join(name)).unwrap();
            let preview = decode(input.bytes(), || false).unwrap();
            assert_eq!((preview.width(), preview.height()), (1620, 1080));
            let image = full(input.bytes(), || false).unwrap();
            assert_eq!((image.width(), image.height()), size);
            assert!(image.as_rgb8().is_some());
            let stopped = std::cell::Cell::new(0);
            assert!(matches!(
                full(input.bytes(), || {
                    stopped.set(stopped.get() + 1);
                    stopped.get() == 3
                }),
                Err(MediaError::Cancelled)
            ));
        }
    }
}
