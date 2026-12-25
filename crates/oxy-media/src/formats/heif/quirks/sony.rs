//! Sony SHIF's bounded embedded-JPEG extraction and orientation compatibility.
//! This is not a generic HEIF thumbnail extractor or a decoder backend.

mod geometry;

use super::{Layout, brand_box_end, matching_rule};
use crate::{
    ImageDimensions, MediaError,
    formats::heif::geometry::{METADATA_LIMIT, Metadata},
};
use image::GenericImageView;
use std::{io::Read, path::Path};

// Sony HIF stores its sidebar JPEG near the start of the BMFF file. Keep the
// scan bounded so a corrupt or unusual file cannot turn thumbnail discovery
// into a full-file read on the browsing path.
const SCAN_LIMIT: u64 = METADATA_LIMIT as u64;
const INITIAL_SCAN_LIMIT: u64 = 256 * 1024;
const MAX_EDGE: u32 = 512;

/// Display sharpening has only been compared against Sony's HIF decoder.
/// Require the SHIF file-type brand, not an extension or a payload string match.
pub(crate) fn display_sharpening(path: &Path, requested: bool) -> bool {
    requested && is_shif(path).unwrap_or(false)
}

pub(crate) fn shif_header_len(bytes: &[u8]) -> Option<usize> {
    brand_box_end(bytes, b"SHIF")
}

/// Check the major and compatible brands in a complete, bounded ftyp box.
pub fn is_shif(path: &Path) -> std::io::Result<bool> {
    crate::media_input::MediaInput::open(path).map(|input| shif_header_len(input.bytes()).is_some())
}

#[derive(Debug)]
pub struct EmbeddedJpeg {
    pub facts: crate::types::ArtifactFacts,
    pub geometry: Option<crate::types::PreviewGeometry>,
    pub rule: Option<&'static str>,
    pub bytes: Vec<u8>,
    pub color: SidebarColor,
}

#[derive(Debug)]
pub enum SidebarColor {
    Original,
    // Keep the pixels already decoded for the padding check.
    LimitedSrgb(image::DynamicImage),
    #[cfg(target_os = "macos")]
    Hlg,
}

fn sidebar_color(profile: Option<&[u8]>, jpeg: &[u8], image: image::DynamicImage) -> SidebarColor {
    // Only the untagged Sony sidebar layout has been verified. An ICC or
    // APP-tagged image must retain its own interpretation.
    if !jpeg.starts_with(&[0xff, 0xd8, 0xff, 0xdb])
        || jpeg
            .windows(2)
            .any(|marker| matches!(marker, [0xff, 0xe0..=0xef]))
    {
        return SidebarColor::Original;
    }
    match profile {
        Some([0, 1, 0, 13, 0, 5, 0]) => SidebarColor::LimitedSrgb(image),
        #[cfg(target_os = "macos")]
        Some([0, 9, 0, 18, 0, 9, 128]) => SidebarColor::Hlg,
        _ => SidebarColor::Original,
    }
}

impl EmbeddedJpeg {
    /// Preserve the uncropped image for inspection. If the borders could
    /// not be verified, only display it when it already fits the primary.
    pub(crate) fn matches_frame(&self) -> bool {
        let actual = self.facts.display_dimensions.0;
        let primary = self.facts.detail.reference_dimensions.0;
        self.geometry.is_some()
            || crate::preview_aspect_matches(
                (actual.width, actual.height),
                (primary.width, primary.height),
            )
    }
}

#[derive(Debug)]
pub struct Inspection {
    pub embedded_jpeg: Option<EmbeddedJpeg>,
}

/// Inspect only the bounded SHIF header area and retain a discovered fast
/// origin so planning and execution do not read the source twice.
pub fn inspect(
    path: &Path,
    display_size: Option<ImageDimensions>,
) -> Result<Inspection, MediaError> {
    inspect_reader(
        crate::media_input::MediaInput::open(path)?.reader(),
        display_size,
    )
}

fn inspect_reader(
    mut reader: impl Read,
    display_size: Option<ImageDimensions>,
) -> Result<Inspection, MediaError> {
    // Sony's sidebar JPEG normally fits in this prefix. Reading the full
    // 2 MiB for every 160px thumbnail needlessly competes with visible work
    // on SMB. Keep the original bounded fallback for later/incomplete JPEGs.
    let mut bytes = Vec::with_capacity(INITIAL_SCAN_LIMIT as usize);
    reader
        .by_ref()
        .take(INITIAL_SCAN_LIMIT)
        .read_to_end(&mut bytes)?;
    if shif_header_len(&bytes).is_none() {
        return Ok(Inspection {
            embedded_jpeg: None,
        });
    }
    let first = inspect_bytes(&bytes, display_size);
    if first.embedded_jpeg.is_some() || bytes.len() < INITIAL_SCAN_LIMIT as usize {
        return Ok(first);
    }
    reader
        .take(SCAN_LIMIT - INITIAL_SCAN_LIMIT)
        .read_to_end(&mut bytes)?;
    Ok(inspect_bytes(&bytes, display_size))
}

fn inspect_bytes(bytes: &[u8], display_size: Option<ImageDimensions>) -> Inspection {
    if shif_header_len(bytes).is_none() {
        return Inspection {
            embedded_jpeg: None,
        };
    }
    // Never infer orientation from the first irot or largest ispe in the
    // byte stream. They may refer to a different item.
    let Some(meta) = Metadata::parse(bytes) else {
        return Inspection {
            embedded_jpeg: None,
        };
    };
    let Some((size, turn)) = meta.primary() else {
        return Inspection {
            embedded_jpeg: None,
        };
    };
    let reference = if turn % 2 == 0 {
        (size.width, size.height).into()
    } else {
        (size.height, size.width).into()
    };
    if display_size.is_some_and(|expected| expected != reference) {
        return Inspection {
            embedded_jpeg: None,
        };
    }
    let mut best: Option<(u64, &[u8], image::DynamicImage)> = None;
    let mut cursor = 0;
    // Bound nested JPEG marker searches independently of the byte budget.
    // If the prefix is ambiguous, use the regular decoder.
    let mut attempts = 0;
    while let Some(relative_start) = find(&bytes[cursor..], &[0xff, 0xd8, 0xff]) {
        if attempts == 16 {
            return Inspection {
                embedded_jpeg: None,
            };
        }
        attempts += 1;
        let start = cursor + relative_start;
        let Some(relative_end) = find(&bytes[start + 3..], &[0xff, 0xd9]) else {
            cursor = start + 3;
            continue;
        };
        let end = start + 3 + relative_end + 2;
        let mut reader = image::ImageReader::with_format(
            std::io::Cursor::new(&bytes[start..end]),
            image::ImageFormat::Jpeg,
        );
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(MAX_EDGE);
        limits.max_image_height = Some(MAX_EDGE);
        limits.max_alloc = Some(8 * 1024 * 1024);
        reader.limits(limits);
        if let Ok(image) = reader.decode() {
            let (width, height) = image.dimensions();
            if width >= 32 && height >= 32 && width.max(height) <= MAX_EDGE {
                let area = u64::from(width) * u64::from(height);
                if best
                    .as_ref()
                    .is_none_or(|(best_area, _, _)| area > *best_area)
                {
                    best = Some((area, &bytes[start..end], image));
                }
            }
        }
        // Keep searching from the marker instead of the candidate end. EXIF
        // blobs may contain an outer JPEG-like marker range that encloses the
        // actual HEIF item; jumping to its EOI would skip the valid image.
        cursor = start + 3;
    }
    let Some((_, jpeg, image)) = best else {
        return Inspection {
            embedded_jpeg: None,
        };
    };
    let mut jpeg = jpeg.to_vec();
    let (width, height) = image.dimensions();
    let layout = matching_rule(bytes, Layout::CenteredJpeg(width, height));
    if layout.is_none() || size.width < size.height {
        return Inspection {
            embedded_jpeg: None,
        };
    }
    let geometry = geometry::detect(&image, size, turn);
    let color = sidebar_color(meta.grid_nclx(), &jpeg, image);
    // irot is counterclockwise. Apply it losslessly even when dark edges
    // prevent confirmation of the crop.
    let orientation = match turn {
        1 => 8,
        2 => 3,
        3 => 6,
        _ => 1,
    };
    use sha2::{Digest, Sha256};
    let candidate_id = format!("sony-jpeg:{}", hex::encode(Sha256::digest(&jpeg)));
    let encoded_dimensions = crate::types::EncodedDimensions((width, height).into());
    if orientation != 1 {
        jpeg = with_exif_orientation(jpeg, u16::from(orientation));
    }
    let mut facts = crate::media_source::source_facts(
        crate::types::ImageOrigin::EmbeddedPreview,
        candidate_id,
        encoded_dimensions,
        orientation,
        crate::types::DisplayDimensions(reference),
    );
    facts.byte_integrity = if orientation != 1 {
        facts
            .processing
            .push(crate::types::ImageOperation::MetadataEdit);
        crate::types::ByteIntegrity::MetadataAdjusted
    } else {
        crate::types::ByteIntegrity::SourcePayload
    };
    Inspection {
        embedded_jpeg: Some(EmbeddedJpeg {
            facts,
            geometry,
            rule: geometry.and(layout),
            bytes: jpeg,
            color,
        }),
    }
}

#[cfg(test)]
fn extract(path: &Path, display_size: ImageDimensions) -> Result<EmbeddedJpeg, MediaError> {
    let inspection = inspect(path, Some(display_size))?;
    inspection
        .embedded_jpeg
        .ok_or_else(|| MediaError::NativeDecode {
            backend: "embedded JPEG",
            message: format!("{} has no small embedded JPEG", path.display()),
        })
}

fn with_exif_orientation(jpeg: Vec<u8>, orientation: u16) -> Vec<u8> {
    // Minimal little-endian TIFF containing only EXIF Orientation. Browsers
    // apply it during JPEG decode, giving us lossless rotation without paying
    // for a decode/re-encode cycle on every scrolling thumbnail.
    const PREFIX: [u8; 24] = [
        0xff, 0xe1, 0x00, 0x22, b'E', b'x', b'i', b'f', 0, 0, b'I', b'I', 0x2a, 0, 8, 0, 0, 0, 1,
        0, 0x12, 0x01, 3, 0,
    ];
    let mut result = Vec::with_capacity(jpeg.len() + 36);
    result.extend_from_slice(&jpeg[..2]);
    result.extend_from_slice(&PREFIX);
    result.extend_from_slice(&[1, 0, 0, 0]);
    result.extend_from_slice(&orientation.to_le_bytes());
    result.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
    result.extend_from_slice(&jpeg[2..]);
    result
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn expand_only_untagged_studio_range_srgb_sidebars() {
        let image = || image::DynamicImage::new_rgb8(160, 120);
        let mut profile = [0, 1, 0, 13, 0, 5, 0];
        let jpeg = [0xff, 0xd8, 0xff, 0xdb];
        assert!(matches!(
            sidebar_color(Some(&profile), &jpeg, image()),
            SidebarColor::LimitedSrgb(_)
        ));
        let tagged = [0xff, 0xd8, 0xff, 0xdb, 0xff, 0xe2];
        assert!(matches!(
            sidebar_color(Some(&profile), &tagged, image()),
            SidebarColor::Original
        ));
        profile[6] = 128;
        assert!(matches!(
            sidebar_color(Some(&profile), &jpeg, image()),
            SidebarColor::Original
        ));
    }

    fn header_with_jpeg(offset: usize) -> Vec<u8> {
        header_with_metadata(offset, 0, 3)
    }

    fn header_with_metadata(offset: usize, gap: usize, turn: u8) -> Vec<u8> {
        let mut jpeg = Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(160, 120)
            .write_to(&mut jpeg, image::ImageFormat::Jpeg)
            .unwrap();
        let mut bytes = vec![0; SCAN_LIMIT as usize + 1];
        bytes[..20].copy_from_slice(b"\0\0\0\x14ftypheic\0\0\0\0SHIF");
        let mut meta = Vec::from(*b"\0\0\0\0meta\0\0\0\0");
        if gap > 0 {
            meta.extend_from_slice(&u32::try_from(gap).unwrap().to_be_bytes());
            meta.extend_from_slice(b"free");
            meta.resize(12 + gap, 0);
        }
        meta.extend_from_slice(b"\0\0\0\x0epitm\0\0\0\0\0\x01");
        meta.extend_from_slice(b"\0\0\0\x42iprp\0\0\0\x25ipco");
        meta.extend_from_slice(b"\0\0\0\x14ispe\0\0\0\0\0\0\x1b\x60\0\0\x12\x40");
        meta.extend_from_slice(b"\0\0\0\x09irot");
        meta.push(turn);
        meta.extend_from_slice(b"\0\0\0\x15ipma\0\0\0\0\0\0\0\x01\0\x01\x02\x01\x02");
        let length = u32::try_from(meta.len()).unwrap();
        meta[..4].copy_from_slice(&length.to_be_bytes());
        bytes[20..20 + meta.len()].copy_from_slice(&meta);
        let jpeg = jpeg.into_inner();
        bytes[offset..offset + jpeg.len()].copy_from_slice(&jpeg);
        bytes
    }

    #[test]
    fn stops_reading_after_a_valid_jpeg_in_the_small_prefix() {
        let mut reader = Cursor::new(header_with_jpeg(155_648));
        let image = inspect_reader(&mut reader, None)
            .unwrap()
            .embedded_jpeg
            .unwrap();
        assert_eq!(reader.position(), INITIAL_SCAN_LIMIT);
        assert_eq!(
            (
                image.facts.display_dimensions.0.width,
                image.facts.display_dimensions.0.height
            ),
            (120, 160)
        );
        assert_eq!(&image.bytes[30..32], &[6, 0]);
    }

    #[test]
    fn incomplete_or_later_jpeg_extends_the_read_to_the_original_bound() {
        for offset in [INITIAL_SCAN_LIMIT as usize - 3, 512 * 1024] {
            let mut reader = Cursor::new(header_with_jpeg(offset));
            let image = inspect_reader(&mut reader, None)
                .unwrap()
                .embedded_jpeg
                .unwrap();
            assert_eq!(reader.position(), SCAN_LIMIT);
            assert_eq!(
                (
                    image.facts.display_dimensions.0.width,
                    image.facts.display_dimensions.0.height
                ),
                (120, 160)
            );
        }
    }

    #[test]
    fn incomplete_metadata_extends_the_read_even_when_jpeg_is_already_present() {
        let bytes = header_with_metadata(155_648, 400_000, 3);
        let mut reader = Cursor::new(bytes);
        let image = inspect_reader(&mut reader, None)
            .unwrap()
            .embedded_jpeg
            .unwrap();
        assert_eq!(reader.position(), SCAN_LIMIT);
        assert_eq!(
            (
                image.facts.display_dimensions.0.width,
                image.facts.display_dimensions.0.height
            ),
            (120, 160)
        );
    }

    #[test]
    fn unassociated_properties_or_conflicting_dimensions_cannot_authorize_rotation() {
        let mut bytes = header_with_jpeg(155_648);
        assert!(
            inspect_bytes(&bytes, Some((7008, 4672).into()))
                .embedded_jpeg
                .is_none()
        );
        bytes[36..40].copy_from_slice(b"free"); // Missing primary item.
        assert!(inspect_bytes(&bytes, None).embedded_jpeg.is_none());
    }

    #[test]
    fn maps_associated_heif_rotation_to_exif_even_when_crop_is_unverified() {
        for (turn, expected) in [(0, 1), (1, 8), (2, 3), (3, 6)] {
            let bytes = header_with_metadata(155_648, 0, turn);
            let image = inspect_bytes(&bytes, None).embedded_jpeg.unwrap();
            assert!(image.geometry.is_none());
            assert!(image.rule.is_none());
            assert!(!image.matches_frame());
            if turn != 0 {
                assert_eq!(&image.bytes[30..32], &[expected, 0]);
            } else {
                assert_eq!(&image.bytes[..4], &bytes[155_648..155_652]);
            }
        }
    }

    #[test]
    fn unpadded_sidebar_can_match_the_primary_without_visible_edge_transitions() {
        let mut bytes = header_with_jpeg(155_648);
        let start = find(&bytes, b"ispe").unwrap() + 8;
        bytes[start..start + 4].copy_from_slice(&6400u32.to_be_bytes());
        bytes[start + 4..start + 8].copy_from_slice(&4800u32.to_be_bytes());
        let image = inspect_bytes(&bytes, None).embedded_jpeg.unwrap();
        assert!(image.matches_frame());
    }

    #[test]
    fn display_sharpening_requires_a_validated_sony_file_type() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("camera.hif");
        for bytes in [
            b"\0\0\0\x14ftypheic\0\0\0\0mif1SHIF".as_slice(),
            b"\0\0\0\x14ftypheicSHIFmif1".as_slice(),
            b"\0\0\0\x14ftypheic\0\0\0\0SHI".as_slice(),
            b"\x7f\xff\xff\xffftypSHIF".as_slice(),
        ] {
            std::fs::write(&path, bytes).unwrap();
            assert!(!display_sharpening(&path, true));
        }
        std::fs::write(&path, b"\0\0\0\x14ftypheic\0\0\0\0SHIF").unwrap();
        assert!(display_sharpening(&path, true));
        assert!(!display_sharpening(&path, false));
        if let Some(path) = crate::sony_hif_fixture() {
            assert!(display_sharpening(&path, true));
        }
    }

    #[test]
    fn a_payload_brand_and_jpeg_cannot_trigger_the_sidebar_rule() {
        let mut bytes = header_with_jpeg(155_648);
        bytes[16..20].copy_from_slice(b"mif1");
        bytes[100..104].copy_from_slice(b"SHIF");
        let mut reader = Cursor::new(bytes);
        assert!(
            inspect_reader(&mut reader, None)
                .unwrap()
                .embedded_jpeg
                .is_none()
        );
        assert_eq!(reader.position(), INITIAL_SCAN_LIMIT);
    }

    #[test]
    fn rejects_files_without_sony_signature() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("generic.hif");
        std::fs::write(&path, b"not a Sony container").unwrap();
        let inspection = inspect(&path, None).unwrap();
        assert!(inspection.embedded_jpeg.is_none());
    }

    #[test]
    fn excessive_nested_markers_fall_back_without_inventing_an_origin() {
        let mut bytes = header_with_jpeg(155_648);
        for chunk in bytes[200..248].as_chunks_mut::<3>().0 {
            chunk.copy_from_slice(&[0xff, 0xd8, 0xff]);
        }
        assert!(
            inspect_bytes(&bytes[..INITIAL_SCAN_LIMIT as usize], None)
                .embedded_jpeg
                .is_none()
        );
    }

    #[test]
    fn inspection_does_not_scan_past_the_bounded_header_window() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("late-shif.heic");
        let mut bytes = vec![0; SCAN_LIMIT as usize + 4];
        bytes[SCAN_LIMIT as usize..].copy_from_slice(b"SHIF");
        std::fs::write(&path, bytes).unwrap();

        let inspection = inspect(&path, None).unwrap();
        assert!(inspection.embedded_jpeg.is_none());
    }

    #[test]
    fn sony_signature_without_jpeg_is_not_a_preview() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("empty.hif");
        std::fs::write(&path, b"SHIF").unwrap();
        let error = extract(
            &path,
            ImageDimensions {
                width: 160,
                height: 120,
            },
        )
        .expect_err("signature alone cannot supply a preview");
        assert!(matches!(error, MediaError::NativeDecode { message, .. }
            if message.contains("no small embedded JPEG")));
    }

    #[test]
    fn extracts_repository_sony_sidebar_jpeg() {
        let Some(path) = crate::sony_hif_fixture() else {
            eprintln!("skipping: Sony HIF fixture unavailable (set OXY_HIF_FIXTURE)");
            return;
        };
        let image = extract(
            &path,
            ImageDimensions {
                width: 4_672,
                height: 7_008,
            },
        )
        .unwrap();
        let mut full_prefix = Vec::new();
        std::fs::File::open(&path)
            .unwrap()
            .take(SCAN_LIMIT)
            .read_to_end(&mut full_prefix)
            .unwrap();
        let full_scan = inspect_bytes(
            &full_prefix,
            Some(ImageDimensions {
                width: 4_672,
                height: 7_008,
            }),
        )
        .embedded_jpeg
        .unwrap();
        assert!(image.matches_frame());
        assert_eq!(image.rule, Some("sony-shif-jpeg-centered-160x120"));
        assert_eq!(image.bytes, full_scan.bytes);
        assert_eq!(
            (
                image.facts.display_dimensions.0.width,
                image.facts.display_dimensions.0.height
            ),
            (120, 160)
        );
        assert_eq!(&image.bytes[..2], &[0xff, 0xd8]);
        assert_eq!(&image.bytes[2..4], &[0xff, 0xe1]);
        assert_eq!(&image.bytes[30..32], &[6, 0]);
    }
}
