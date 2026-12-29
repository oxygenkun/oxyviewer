//! Native-detail access to oversized JPEGs without a full decoded raster.
use super::NativePixels;
use crate::{
    MediaError,
    backends::libjpeg,
    formats::jpeg,
    types::{EncodedDimensions, PixelDimensions, PreviewContentRect, PreviewGeometry},
};
use image::{
    DynamicImage, ImageDecoder, RgbaImage, codecs::jpeg::JpegDecoder, metadata::Orientation,
};
use std::{io::Cursor, sync::Arc};

const MAX_REGION_PIXELS: u64 = 16 * 1024 * 1024;

/// Immutable encoded source. Concurrent requests have independent decoder and
/// color-transform state and return upright, opaque sRGB pixels.
pub struct LargeJpeg {
    bytes: Arc<Vec<u8>>,
    encoded: EncodedDimensions,
    orientation: Orientation,
    content: PreviewContentRect,
    profile: Option<Vec<u8>>,
    restarts: Option<libjpeg::RestartRows>,
    interim: Option<std::ops::Range<usize>>,
    reduced: bool,
}

impl LargeJpeg {
    /// Use the stored dimensions, even when the preview shows a smaller crop.
    pub fn needed(bytes: &[u8]) -> bool {
        jpeg::probe(&mut Cursor::new(bytes), bytes.len() as u64, || false)
            .ok()
            .and_then(|header| header.encoded_dimensions)
            .is_some_and(|size| {
                u64::from(size.0.width) * u64::from(size.0.height) > 64 * 1024 * 1024
            })
    }

    pub fn open(bytes: Vec<u8>, geometry: Option<PreviewGeometry>) -> Result<Self, MediaError> {
        Self::open_shared(Arc::new(bytes), geometry)
    }

    /// Share one validated original with an in-flight fitted preview.
    pub fn open_shared(
        bytes: Arc<Vec<u8>>,
        geometry: Option<PreviewGeometry>,
    ) -> Result<Self, MediaError> {
        let mut reader = Cursor::new(bytes.as_slice());
        let header = jpeg::probe(&mut reader, bytes.len() as u64, || false)?;
        let encoded = header
            .encoded_dimensions
            .ok_or(MediaError::InvalidMediaRequest)?;
        if !header.complete
            || !(1..=16_384).contains(&encoded.0.width)
            || !(1..=16_384).contains(&encoded.0.height)
        {
            return Err(MediaError::InvalidMediaRequest);
        }
        libjpeg::check_single_scan(&bytes, encoded)?;

        let prefix = header
            .metadata_prefix(&bytes)
            .ok_or(MediaError::InvalidMediaRequest)?;
        let restarts = libjpeg::RestartRows::parse(prefix, encoded);
        let mut decoder = JpegDecoder::new(Cursor::new(prefix))?;
        if decoder.dimensions() != (encoded.0.width, encoded.0.height) {
            return Err(MediaError::InvalidMediaRequest);
        }
        let reduced = geometry.is_none()
            && decoder.color_type() == image::ColorType::Rgb8
            && decoder.total_bytes() > super::MAX_DECODE_BYTES;
        let orientation = decoder.orientation()?;
        let profile = jpeg::color::profile(&header, decoder.icc_profile()?)?;
        let display = encoded.to_display(orientation.to_exif()).0;
        let content = if let Some(geometry) = geometry {
            let rect = geometry.content_rect;
            // Display dimensions express aspect, not sampling density. Accept
            // only geometry for which the regular pipeline would not rescale.
            let size = geometry.display_size;
            if size.width == 0
                || size.height == 0
                || super::fit_extent(size.width, size.height, rect.width.max(rect.height))
                    != (rect.width, rect.height)
                || !inside(rect, display)
            {
                return Err(MediaError::InvalidMediaRequest);
            }
            rect
        } else {
            PreviewContentRect {
                x: 0,
                y: 0,
                width: display.width,
                height: display.height,
            }
        };
        let interim = if geometry.is_none()
            && (encoded.0.width, encoded.0.height) == (11648, 8736)
            && !header.has_edit_metadata
            && !header.has_icc
            && profile.is_none()
            && header.exif.srgb
            && header.exif.orientation == Some(orientation.to_exif().into())
        {
            oxy_metadata_parser::jpeg_preview::fuji_gfx_preview(
                prefix,
                orientation.to_exif().into(),
            )
            .map(|range| range.offset as usize..(range.offset + range.length) as usize)
        } else {
            None
        };
        Ok(Self {
            reduced,
            interim,
            bytes,
            encoded,
            orientation,
            content,
            profile,
            restarts,
        })
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.content.width, self.content.height)
    }

    /// Temporary upright sRGB backing for a page with no drawable thumbnail.
    /// Never use this camera rendering as the fitted preview or native detail.
    pub fn interim_base(&self, cancelled: impl Fn() -> bool) -> Option<RgbaImage> {
        let bytes = self.bytes.get(self.interim.clone()?)?;
        if cancelled() {
            return None;
        }
        let plan =
            libjpeg::plan_decode(EncodedDimensions((640, 480).into()), 640).single_scan_only();
        let mut image = libjpeg::decode_cancellable(bytes, plan, &cancelled).ok()?;
        if cancelled() {
            return None;
        }
        image.apply_orientation(self.orientation);
        Some(image.into_rgba8())
    }

    /// The same fitted frame as preview_pixels_cancellable, when the
    /// original is eligible for half-size IDCT and independent MCU rows.
    pub fn reduced_base(
        &self,
        cancelled: impl Fn() -> bool + Sync,
    ) -> Option<Result<RgbaImage, MediaError>> {
        if !self.reduced {
            return None;
        }
        let rows = self.restarts.as_ref()?;
        let frame = super::jpeg::reduced_base(
            self.encoded,
            &self.bytes,
            self.orientation,
            rows,
            &cancelled,
        );
        Some(
            frame.and_then(|pixels| {
                super::finish_pixels(pixels, self.profile.as_deref(), &cancelled)
            }),
        )
    }

    /// Read at 1:1 in the oriented, cropped display coordinate system.
    pub fn region(
        &self,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        cancelled: impl Fn() -> bool,
    ) -> Result<RgbaImage, MediaError> {
        self.native_region(x, y, width, height, &cancelled)?
            .into_rgba(cancelled)
    }

    /// Read the same upright window for tile uploads. Without a color
    /// transform the decoder's RGB samples can go straight into the tiles.
    pub fn native_region(
        &self,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        cancelled: impl Fn() -> bool,
    ) -> Result<NativePixels, MediaError> {
        let mut rect = PreviewContentRect {
            x,
            y,
            width,
            height,
        };
        if !inside(rect, self.dimensions().into())
            || u64::from(width) * u64::from(height) > MAX_REGION_PIXELS
        {
            return Err(MediaError::InvalidMediaRequest);
        }
        if cancelled() {
            return Err(MediaError::Cancelled);
        }
        rect.x += self.content.x;
        rect.y += self.content.y;
        let window = self.encoded_window(rect);
        let mut image = libjpeg::decode_region(
            &self.bytes,
            self.encoded,
            window,
            self.restarts.as_ref(),
            &cancelled,
        )?;
        if cancelled() {
            return Err(MediaError::Cancelled);
        }
        // encoded_window already mapped the crop. For a transposed source
        // each requested tile can now rotate just its own local samples.
        if self.profile.is_none()
            && self.orientation.to_exif() >= 5
            && let DynamicImage::ImageRgb8(rgb) = image
        {
            return Ok(NativePixels::Transposed(rgb, self.orientation));
        }
        image.apply_orientation(self.orientation);
        if cancelled() {
            return Err(MediaError::Cancelled);
        }
        if self.profile.is_none()
            && let DynamicImage::ImageRgb8(rgb) = image
        {
            return Ok(NativePixels::Rgb(rgb));
        }
        super::finish_pixels(image.into_rgba8(), self.profile.as_deref(), &cancelled)
            .map(NativePixels::Rgba)
    }

    // Invert the EXIF mapping using half-open bounds. The upright rectangle
    // has already been validated against the complete display extent.
    fn encoded_window(&self, mut rect: PreviewContentRect) -> PreviewContentRect {
        let exif = self.orientation.to_exif();
        if exif >= 5 {
            std::mem::swap(&mut rect.x, &mut rect.y);
            std::mem::swap(&mut rect.width, &mut rect.height);
        }
        if matches!(exif, 2 | 3 | 7 | 8) {
            rect.x = self.encoded.0.width - rect.x - rect.width;
        }
        if matches!(exif, 3 | 4 | 6 | 7) {
            rect.y = self.encoded.0.height - rect.y - rect.height;
        }
        rect
    }
}

fn inside(rect: PreviewContentRect, size: PixelDimensions) -> bool {
    rect.width > 0
        && rect.height > 0
        && rect
            .x
            .checked_add(rect.width)
            .is_some_and(|end| end <= size.width)
        && rect
            .y
            .checked_add(rect.height)
            .is_some_and(|end| end <= size.height)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::PreviewDisplaySize;
    use image::{ImageEncoder, Rgb, RgbImage, codecs::jpeg::JpegEncoder};
    use std::cell::Cell;

    fn sample(orientation: u8) -> Vec<u8> {
        rows(orientation, 0, 297, true)
    }

    #[test]
    fn rotated_full_can_stop_between_strips_before_applying_icc() {
        let bytes = sample(6);
        let polls = Cell::new(0);
        let result = crate::full_pixels_cancellable(&bytes, None, || {
            polls.set(polls.get() + 1);
            polls.get() == 7
        });
        assert!(matches!(result, Err(MediaError::Cancelled)));
    }

    fn rows(orientation: u8, start: u32, height: u32, icc: bool) -> Vec<u8> {
        let image = RgbImage::from_fn(93, height, |x, y| {
            let y = y + start;
            Rgb([(x * 19) as u8, (y * 37) as u8, (x * y) as u8])
        });
        let mut bytes = Vec::new();
        let mut encoder = JpegEncoder::new(&mut bytes);
        // One little-endian TIFF IFD with a single EXIF orientation tag.
        let mut exif = b"II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0".to_vec();
        exif.extend_from_slice(&[orientation, 0, 0, 0, 0, 0, 0, 0]);
        encoder.set_exif_metadata(exif).unwrap();
        if icc {
            encoder
                .set_icc_profile(lcms2::Profile::new_srgb().icc().unwrap())
                .unwrap();
        }
        encoder.encode_image(&image).unwrap();
        bytes
    }

    /// Each separately encoded MCU row starts with reset DC predictors.
    /// Join the entropy fragments with RST markers and declare one row per DRI.
    fn restart_sample(orientation: u8) -> Vec<u8> {
        let mut out = Vec::new();
        for (i, y) in (0..297).step_by(8).enumerate() {
            let mut strip = rows(orientation, y, 8.min(297 - y), true);
            let sos = strip.windows(2).position(|m| m == [0xff, 0xda]).unwrap();
            if i == 0 {
                let sof = strip.windows(2).position(|m| m == [0xff, 0xc0]).unwrap();
                strip[sof + 5..sof + 7].copy_from_slice(&297_u16.to_be_bytes());
                out.extend_from_slice(&strip[..sos]);
                out.extend_from_slice(&[0xff, 0xdd, 0, 4, 0, 12]);
                out.extend_from_slice(&strip[sos..sos + 14]);
            } else {
                out.extend_from_slice(&[0xff, 0xd0 + ((i - 1) % 8) as u8]);
            }
            out.extend_from_slice(&strip[sos + 14..strip.len() - 2]);
        }
        out.extend_from_slice(&[0xff, 0xd9]);
        out
    }

    #[test]
    fn restart_rows_match_full_decode_across_cycles_and_at_odd_edges() {
        for orientation in [1, 6] {
            let source = LargeJpeg::open(restart_sample(orientation), None).unwrap();
            assert!(source.restarts.is_some());
            assert!(source.interim_base(|| false).is_none());
            let plan = libjpeg::plan_decode(source.encoded, u32::MAX);
            let mut image = libjpeg::decode_cancellable(&source.bytes, plan, &|| false).unwrap();
            image.apply_orientation(source.orientation);
            let mut expected = image.into_rgba8();
            super::super::apply_profile(&mut expected, source.profile.as_deref().unwrap()).unwrap();
            for (x, y, width, height) in [
                (1, 0, 23, 7),
                (17, 63, 29, 12),
                (0, 64, 93, 129),
                (24, 125, 24, 32),
                (92, 296, 1, 1),
                (7, 227, 86, 70),
            ] {
                let (x, y, w, h) = if orientation == 6 {
                    (297 - y - height, x, height, width)
                } else {
                    (x, y, width, height)
                };
                assert_eq!(
                    source.region(x, y, w, h, || false).unwrap(),
                    image::imageops::crop_imm(&expected, x, y, w, h).to_image()
                );
            }
        }
    }

    #[test]
    #[ignore = "requires the five local GFX camera JPEGs"]
    fn gfx_interim_requires_camera_metadata_and_applies_orientation_once() {
        for suffix in ["", "_ii", "rf", "s", "s_ii"] {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
                "../../tests/fixtures/cameras/fujifilm_gfx_100{suffix}.JPG"
            ));
            let source = LargeJpeg::open(std::fs::read(path).unwrap(), None).unwrap();
            let expected = if matches!(suffix, "_ii" | "s") {
                (480, 640)
            } else {
                (640, 480)
            };
            assert_eq!(
                source
                    .interim_base(|| false)
                    .unwrap_or_else(|| panic!("missing GFX 100{suffix}"))
                    .dimensions(),
                expected
            );
            assert!(source.interim_base(|| true).is_none());
            let range = source.interim.unwrap();
            let mut bytes = Arc::into_inner(source.bytes).unwrap();
            let software = b"Digital Camera ";
            let pos = bytes
                .windows(software.len())
                .position(|w| w == software)
                .unwrap();
            bytes[pos] = b'E';
            let edited = LargeJpeg::open(bytes, None).unwrap();
            assert!(edited.interim_base(|| false).is_none());
            let mut bytes = Arc::into_inner(edited.bytes).unwrap();
            bytes[pos] = b'D';
            if suffix == "rf" {
                let key = b"xmp:Rating";
                let index = bytes.windows(key.len()).position(|w| w == key).unwrap();
                bytes[index..index + key.len()].copy_from_slice(b"xmp:Edited");
                let changed = LargeJpeg::open(bytes, None).unwrap();
                assert!(changed.interim_base(|| false).is_none());
                bytes = Arc::into_inner(changed.bytes).unwrap();
                bytes[index..index + key.len()].copy_from_slice(key);
            }
            bytes[range.start + 5] ^= 1;
            let damaged = LargeJpeg::open(bytes, None).unwrap();
            assert!(damaged.interim_base(|| false).is_none());
        }
    }

    #[test]
    #[ignore = "requires the local 100 MP Fujifilm camera fixture"]
    fn gfx_multi_restart_window_matches_sequential_decode() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/cameras/fujifilm_gfx_100rf.JPG");
        let mut source = LargeJpeg::open(std::fs::read(path).unwrap(), None).unwrap();
        assert_eq!(source.dimensions(), (11648, 8736));
        let (x, y, w, h) = (4096, 8197, 515, 137);
        let indexed = source.region(x, y, w, h, || false).unwrap();
        assert_eq!(source.restarts.take().unwrap().indexed_strips(), Some(137));
        let sequential = source.region(x, y, w, h, || false).unwrap();
        assert!(indexed == sequential);
    }

    #[test]
    fn restart_rows_require_matching_interval_and_sampling() {
        let bytes = restart_sample(1);
        let dri = bytes.windows(2).position(|m| m == [0xff, 0xdd]).unwrap();
        let sof = bytes.windows(2).position(|m| m == [0xff, 0xc0]).unwrap();
        for (offset, value) in [(dri + 5, 11), (sof + 11, 0x22)] {
            let mut invalid = bytes.clone();
            invalid[offset] = value;
            let source = LargeJpeg::open(invalid, None).unwrap();
            assert!(source.restarts.is_none());
        }
    }

    #[test]
    fn native_windows_match_oriented_full_decode_at_odd_seams_and_limit_edges() {
        fn send_sync<T: Send + Sync>() {}
        send_sync::<LargeJpeg>();
        for code in 1..=8 {
            let source = LargeJpeg::open(sample(code), None).unwrap();
            assert_eq!(source.orientation.to_exif(), code);
            let plan = libjpeg::plan_decode(source.encoded, u32::MAX);
            let mut decoded = libjpeg::decode_cancellable(&source.bytes, plan, &|| false).unwrap();
            decoded.apply_orientation(Orientation::from_exif(code).unwrap());
            let mut expected = decoded.into_rgba8();
            super::super::apply_profile(&mut expected, source.profile.as_deref().unwrap()).unwrap();
            let (w, h) = source.dimensions();
            assert_eq!((w, h), expected.dimensions());
            for (x, y, width, height) in [
                (0, 0, 11, 7),
                (11, 7, 49, 51),
                (w - 23, h - 17, 23, 17),
                (0, 1, w, 2),
            ] {
                let got = source.region(x, y, width, height, || false).unwrap();
                let reference =
                    image::imageops::crop_imm(&expected, x, y, width, height).to_image();
                assert!(got == reference, "EXIF {code} at ({x},{y})");
            }
        }
    }

    #[test]
    fn native_tiles_match_full_image_inside_a_cropped_oriented_window() {
        let geometry = PreviewGeometry {
            display_size: PreviewDisplaySize {
                width: 75,
                height: 71,
            },
            content_rect: PreviewContentRect {
                x: 7,
                y: 9,
                width: 75,
                height: 71,
            },
        };
        for code in 1..=8 {
            for icc in [false, true] {
                let bytes = rows(code, 0, 297, icc);
                let source = LargeJpeg::open(bytes, Some(geometry)).unwrap();
                let native = source.native_region(5, 3, 65, 61, || false).unwrap();
                assert_eq!(native.dimensions(), (65, 61));
                assert_eq!(matches!(native, NativePixels::Rgba(_)), icc);
                assert_eq!(
                    matches!(native, NativePixels::Transposed(..)),
                    !icc && code >= 5
                );

                // Independently orient the complete source, including pixels
                // outside the crop, and compare an interior tile and both edges.
                let plan = libjpeg::plan_decode(source.encoded, u32::MAX);
                let mut full = libjpeg::decode_cancellable(&source.bytes, plan, &|| false).unwrap();
                full.apply_orientation(Orientation::from_exif(code).unwrap());
                let mut full = full.into_rgba8();
                if let Some(profile) = &source.profile {
                    super::super::apply_profile(&mut full, profile).unwrap();
                }
                for (x, y, w, h) in [(0, 0, 1, 61), (3, 5, 51, 43), (54, 52, 11, 9)] {
                    let expected =
                        super::super::copy_bgra_frame(&full, 12 + x, 12 + y, w, h).unwrap();
                    let actual = native.bgra_frame(x, y, w, h).unwrap();
                    assert!(
                        actual.buffer() == expected.buffer(),
                        "EXIF {code}, ICC {icc}"
                    );
                }
            }
        }
    }

    #[test]
    fn crop_coordinates_are_upright_and_cannot_stretch_or_escape() {
        let bytes = sample(6);
        let geometry = PreviewGeometry {
            display_size: PreviewDisplaySize {
                width: 61,
                height: 45,
            },
            content_rect: PreviewContentRect {
                x: 8,
                y: 13,
                width: 61,
                height: 45,
            },
        };
        let cropped = LargeJpeg::open(bytes.clone(), Some(geometry)).unwrap();
        let whole = LargeJpeg::open(bytes.clone(), None).unwrap();
        assert_eq!(cropped.dimensions(), (61, 45));
        assert_eq!(
            cropped.region(2, 5, 59, 40, || false).unwrap(),
            whole.region(10, 18, 59, 40, || false).unwrap()
        );
        for args in [
            (0, 0, 0, 1),
            (0, 45, 1, 1),
            (1, 0, 61, 45),
            (u32::MAX, 0, 2, 1),
        ] {
            assert!(matches!(
                cropped.region(args.0, args.1, args.2, args.3, || false),
                Err(MediaError::InvalidMediaRequest)
            ));
        }
        let mut proportional = geometry;
        proportional.display_size.width *= 2;
        proportional.display_size.height *= 2;
        let native = LargeJpeg::open(bytes.clone(), Some(proportional)).unwrap();
        assert_eq!(native.dimensions(), (61, 45));
        let mut bad = geometry;
        bad.content_rect.x = u32::MAX;
        assert!(LargeJpeg::open(bytes.clone(), Some(bad)).is_err());
        bad = geometry;
        bad.display_size.height = 90;
        assert!(LargeJpeg::open(bytes, Some(bad)).is_err());
    }

    #[test]
    fn probe_and_window_limits_use_encoded_extent_without_full_allocation() {
        assert!(!LargeJpeg::needed(b"not a jpeg"));
        let mut bytes = sample(1);
        assert!(!LargeJpeg::needed(&bytes));
        let sof = bytes.windows(2).position(|m| m == [0xff, 0xc0]).unwrap();
        bytes[sof + 5..sof + 9].copy_from_slice(&[0x20, 0, 0x20, 0]);
        assert!(!LargeJpeg::needed(&bytes));
        bytes[sof + 8] = 1;
        assert!(LargeJpeg::needed(&bytes));
        let shared = Arc::new(bytes.clone());
        let source = LargeJpeg::open_shared(Arc::clone(&shared), None).unwrap();
        assert!(Arc::ptr_eq(&source.bytes, &shared));
        assert!(matches!(
            source.region(0, 0, 4097, 4096, || false),
            Err(MediaError::InvalidMediaRequest)
        ));
        bytes[sof + 7] = 0x40;
        assert!(LargeJpeg::open(bytes, None).is_err());
    }

    #[test]
    fn cancelled_and_truncated_scans_never_publish_partial_rows() {
        let mut bytes = sample(1);
        let source = LargeJpeg::open(bytes.clone(), None).unwrap();
        let polls = Cell::new(0);
        let result = source.region(0, 271, 32, 24, || {
            polls.set(polls.get() + 1);
            polls.get() == 4
        });
        assert!(matches!(result, Err(MediaError::Cancelled)));
        bytes.truncate(bytes.len() / 2);
        let incomplete = LargeJpeg::open(bytes, None).unwrap();
        assert!(incomplete.region(0, 260, 16, 37, || false).is_err());
    }

    #[test]
    #[ignore = "requires the five local GFX camera JPEGs"]
    fn gfx_split_preview_matches_the_original_filter_and_orientation() {
        for suffix in ["", "_ii", "rf", "s", "s_ii"] {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
                "../../tests/fixtures/cameras/fujifilm_gfx_100{suffix}.JPG"
            ));
            let source = LargeJpeg::open(std::fs::read(path).unwrap(), None).unwrap();
            let expected =
                super::super::preview_pixels_cancellable(&source.bytes, None, || false).unwrap();
            let actual = source.reduced_base(|| false).unwrap().unwrap();
            assert!(actual == expected, "GFX 100{suffix}");
            assert!(matches!(
                source.reduced_base(|| true),
                Some(Err(MediaError::Cancelled))
            ));
        }
    }

    #[test]
    #[ignore = "requires the five local GFX camera JPEGs"]
    fn gfx_interval_windows_match_sequential() {
        for suffix in ["", "_ii", "rf", "s", "s_ii"] {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
                "../../tests/fixtures/cameras/fujifilm_gfx_100{suffix}.JPG"
            ));
            let mut source = LargeJpeg::open(std::fs::read(path).unwrap(), None).unwrap();
            let rotated = matches!(suffix, "_ii" | "s");
            assert_eq!(source.orientation.to_exif(), if rotated { 8 } else { 1 });
            assert!(source.restarts.is_some(), "GFX 100{suffix}");

            // Use encoded coordinates for the 64-pixel restart intervals,
            // then map the half-open windows into upright display space.
            let (width, height) = (11648, 8736);
            let upright = |(x, y, w, h)| {
                if rotated {
                    (y, width - x - w, h, w)
                } else {
                    (x, y, w, h)
                }
            };
            let center = (width / 2 - 1, height / 2 - 1, 515, 137);
            let (x, y, w, h) = upright(center);
            let polls = Cell::new(0);
            let cancelled = source.region(x, y, w, h, || {
                polls.set(polls.get() + 1);
                polls.get() >= 4
            });
            assert!(matches!(cancelled, Err(MediaError::Cancelled)));

            // Retry the cancelled viewport first. Keep most seam probes near
            // the top so only two sequential reads need a long scanline skip.
            for window in [
                center,
                (0, 0, 65, 9),
                (64, 64, 64, 64),
                (127, 127, 131, 69),
                (width - 131, 191, 131, 17),
                (width - 129, height - 33, 129, 33),
            ] {
                let (x, y, w, h) = upright(window);
                let indexed = source.region(x, y, w, h, || false).unwrap();
                let restarts = source.restarts.take();
                let sequential = source.region(x, y, w, h, || false).unwrap();
                source.restarts = restarts;
                assert_eq!(indexed.dimensions(), (w, h));
                assert!(indexed == sequential, "GFX 100{suffix} at {window:?}");
            }
        }
    }
}
