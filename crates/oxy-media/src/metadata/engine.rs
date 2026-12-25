use crate::media_input::MediaInput;
use crate::metadata::{
    MetadataReadError, is_rejected_xmp_rating, normalize_color_label, parse_pick_label,
    parse_xmp_rating, xmp_value,
};
use crate::types::{CaptureMetadata, EditableMetadata, FocusInfo};
use libheif_rs::{Chroma, ColorSpace, HeifContext};
use oxy_metadata_parser::{Tag, core::TagValue};
use sha2::{Digest, Sha256};
use std::path::Path;

mod heif_xmp;

/// A format-neutral metadata tag retained alongside OxyViewer's normalized
/// fields. Unknown tags remain available when the application data model does
/// not yet have a dedicated field for them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawMetadataTag {
    pub namespace: String,
    pub name: String,
    pub value: String,
}

/// The complete result of one metadata read, independent of the source file's
/// container and metadata standards.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MetadataDocument {
    pub editable: EditableMetadata,
    pub embedded_editable: EditableMetadata,
    pub capture: CaptureMetadata,
    pub focus: Option<FocusInfo>,
    pub raw: Vec<RawMetadataTag>,
    pub diagnostics: Vec<String>,
}

/// Stable boundary implemented by native or compatibility readers.
pub trait MetadataReader: Send + Sync {
    fn read(
        &self,
        path: &Path,
        display_dimensions: Option<(u32, u32)>,
    ) -> Result<MetadataDocument, MetadataReadError>;
}

/// OxyViewer's in-process reader. The vendored parser handles the common
/// image/RAW containers, while libheif supplies authoritative BMFF metadata
/// items for HEIF/HIF/AVIF instead of relying on byte-pattern scans.
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeMetadataReader;

impl MetadataReader for NativeMetadataReader {
    fn read(
        &self,
        path: &Path,
        display_dimensions: Option<(u32, u32)>,
    ) -> Result<MetadataDocument, MetadataReadError> {
        let input = MediaInput::open(path)?;
        let heif = crate::metadata::capture::is_heif_path(path).then(|| heif_info(input.bytes()));
        read_document(&input, path, display_dimensions, heif)
    }
}

fn read_document(
    input: &MediaInput,
    path: &Path,
    display_dimensions: Option<(u32, u32)>,
    heif: Option<HeifInfo>,
) -> Result<MetadataDocument, MetadataReadError> {
    let mut document = document_from_tags(input.tags()?, path, display_dimensions);
    if let Some(heif) = heif {
        match heif.metadata {
            Ok((xmp, chroma_subsampling)) => {
                if let Some(chroma_subsampling) = chroma_subsampling {
                    document.capture.chroma_subsampling = Some(chroma_subsampling);
                }
                if let Some(xmp) = xmp {
                    overlay_document_xmp(&mut document, &xmp);
                }
            }
            Err(error) => {
                document.diagnostics.push(error.to_string());
                if let Some(xmp) = read_bounded_xmp_fallback(input.bytes())? {
                    overlay_document_xmp(&mut document, &xmp);
                }
            }
        }
    }

    document.embedded_editable = document.editable.clone();
    Ok(document)
}

/// The dimensions and the document are independent results. In particular a
/// camera unsupported by LibRaw can still provide EXIF and focus information.
pub fn read_with_dimensions(
    path: &Path,
    kind: crate::types::AssetKind,
) -> (
    Option<(u32, u32)>,
    Result<MetadataDocument, MetadataReadError>,
) {
    let input = match MediaInput::open(path) {
        Ok(input) => input,
        Err(error) => return (None, Err(error.into())),
    };
    use crate::types::AssetKind;
    let heif = (kind == AssetKind::Heif).then(|| heif_info(input.bytes()));
    let dimensions = match kind {
        AssetKind::Raw => input.raw_dimensions().ok().map(|d| (d.width, d.height)),
        AssetKind::Heif => heif.as_ref().and_then(|info| info.dimensions),
        AssetKind::Tiff if crate::formats::is_hsp(path) => {
            crate::formats::hsp::probe(input.bytes()).map(|frame| {
                let size = frame.encoded.to_display(frame.orientation).0;
                (size.width, size.height)
            })
        }
        _ => raster_dimensions(input.bytes()),
    };
    (dimensions, read_document(&input, path, dimensions, heif))
}

const JPEG_DIMENSION_PREFIX: usize = 256 * 1024;

fn raster_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let dimensions = |data: &[u8]| {
        image::ImageReader::new(std::io::Cursor::new(data))
            .with_guessed_format()
            .ok()?
            .into_dimensions()
            .ok()
    };
    // image buffers its entire JPEG input even though dimensions only need
    // the header through SOS. Retry the same decoder for longer headers.
    if bytes.len() > JPEG_DIMENSION_PREFIX
        && bytes.starts_with(&[0xff, 0xd8, 0xff])
        && let Some(size) = dimensions(&bytes[..JPEG_DIMENSION_PREFIX])
    {
        return Some(size);
    }
    dimensions(bytes)
}

fn document_from_tags(
    tags: &[Tag],
    path: &Path,
    display_dimensions: Option<(u32, u32)>,
) -> MetadataDocument {
    let editable = editable_from_tags(tags);
    let capture = crate::metadata::capture::from_tags(tags, path);

    MetadataDocument {
        embedded_editable: editable.clone(),
        editable,
        capture,
        focus: focus_from_tags(tags, display_dimensions),
        raw: tags
            .iter()
            .map(|tag| RawMetadataTag {
                namespace: tag.group.to_owned(),
                name: tag.name.clone(),
                value: tag.value.clone(),
            })
            .collect(),
        diagnostics: Vec::new(),
    }
}

fn editable_from_tags(tags: &[Tag]) -> EditableMetadata {
    let value = |group: &str, name: &str| {
        tags.iter()
            .find(|tag| tag.group == group && tag.name == name)
            .map(|tag| tag.value.as_str())
    };

    let rating_value = value("XMP", "Rating");
    EditableMetadata {
        rating: rating_value.and_then(parse_xmp_rating),
        color_label: value("XMP", "Label")
            .map(str::to_owned)
            .and_then(normalize_color_label),
        pick_label: value("XMP", "PickLabel")
            .and_then(parse_pick_label)
            .or_else(|| {
                rating_value
                    .filter(|value| is_rejected_xmp_rating(value))
                    .map(|_| crate::types::PickLabel::Rejected)
            }),
        title: value("XMP", "Title").map(str::to_owned),
        description: value("XMP", "Description").map(str::to_owned),
        creator: value("XMP", "Creator").map(str::to_owned),
        copyright: value("XMP", "Rights")
            .or_else(|| value("XMP", "Copyright"))
            .map(str::to_owned),
        keywords: xmp_list(tags, "Subject"),
        hierarchical_keywords: xmp_list(tags, "HierarchicalSubject"),
    }
}

fn focus_from_tags(tags: &[Tag], display_dimensions: Option<(u32, u32)>) -> Option<FocusInfo> {
    sony_focus_from_tags(tags, display_dimensions)
        .or_else(|| focus::from_tags(tags, display_dimensions))
}

mod focus;

fn sony_focus_from_tags(tags: &[Tag], display_dimensions: Option<(u32, u32)>) -> Option<FocusInfo> {
    let location = tags
        .iter()
        .find(|tag| tag.group == "MakerNotes" && tag.name == "FocusLocation")?;
    let values = unsigned_values(location);
    let [width, height, center_x, center_y, ..] = values.as_slice() else {
        return None;
    };
    if *width == 0 || *height == 0 || center_x > width || center_y > height {
        return None;
    }

    let frame_size = tags
        .iter()
        .find(|tag| tag.group == "MakerNotes" && tag.name == "FocusFrameSize")
        .and_then(parse_frame_size);
    let orientation = focus_orientation(tags, *width, *height, display_dimensions);

    Some(crate::metadata::orient_focus_info(
        *width,
        *height,
        *center_x,
        *center_y,
        frame_size,
        orientation,
    ))
}

fn focus_orientation(
    tags: &[Tag],
    width: u32,
    height: u32,
    display_dimensions: Option<(u32, u32)>,
) -> u16 {
    tags.iter()
        .find(|tag| tag.group == "EXIF" && tag.name == "Orientation")
        .and_then(|tag| tag.typed_value.as_ref())
        .and_then(TagValue::to_u32)
        .and_then(|value| u16::try_from(value).ok())
        .filter(|value| (1..=8).contains(value))
        .or_else(|| {
            tags.iter()
                .find(|tag| tag.group == "HEIF" && tag.name == "Rotation")
                .and_then(|tag| tag.value.parse::<u16>().ok())
                .and_then(|rotation| match rotation {
                    0 => Some(1),
                    90 => Some(6),
                    180 => Some(3),
                    270 => Some(8),
                    _ => None,
                })
        })
        .unwrap_or_else(|| {
            display_dimensions
                .filter(|(display_width, display_height)| {
                    (width > height) != (*display_width > *display_height)
                })
                .map_or(1, |_| 6)
        })
}

fn unsigned_values(tag: &Tag) -> Vec<u32> {
    match tag.typed_value.as_ref() {
        Some(TagValue::U16Array(values)) => values.iter().map(|value| u32::from(*value)).collect(),
        Some(TagValue::U32Array(values)) => values.clone(),
        _ => tag
            .value
            .split(|character: char| !character.is_ascii_digit())
            .filter(|value| !value.is_empty())
            .filter_map(|value| value.parse().ok())
            .collect(),
    }
}

fn parse_frame_size(tag: &Tag) -> Option<(u32, u32)> {
    let values = unsigned_values(tag);
    match values.as_slice() {
        [width, height, valid, ..] if *width > 0 && *height > 0 && *valid != 0 => {
            Some((*width, *height))
        }
        [width, height] if *width > 0 && *height > 0 => Some((*width, *height)),
        _ => None,
    }
}

fn read_heif_xmp(input: &MediaInput) -> Result<Option<String>, MetadataReadError> {
    heif_info(input.bytes()).metadata.map(|(xmp, _)| xmp)
}

struct HeifInfo {
    dimensions: Option<(u32, u32)>,
    metadata: Result<(Option<String>, Option<String>), MetadataReadError>,
}

fn heif_info(bytes: &[u8]) -> HeifInfo {
    // Invalid XMP must not discard valid geometry. Keep the context alive
    // through both reads and never store native handles in a shared slot.
    let mut dimensions = None;
    let metadata = HeifContext::read_from_bytes(bytes)
        .and_then(|context| {
            let handle = context.primary_image_handle()?;
            dimensions = Some((handle.width(), handle.height()));
            Ok(read_heif_container_metadata(&handle))
        })
        .map_err(|error| MetadataReadError::Read(error.to_string()))
        .and_then(|metadata| metadata);
    HeifInfo {
        dimensions,
        metadata,
    }
}

fn read_heif_container_metadata(
    handle: &libheif_rs::ImageHandle,
) -> Result<(Option<String>, Option<String>), MetadataReadError> {
    let chroma_subsampling = handle
        .preferred_decoding_colorspace()
        .ok()
        .and_then(|color_space| match color_space {
            ColorSpace::YCbCr(Chroma::C420) => Some("4:2:0".to_owned()),
            ColorSpace::YCbCr(Chroma::C422) => Some("4:2:2".to_owned()),
            ColorSpace::YCbCr(Chroma::C444) => Some("4:4:4".to_owned()),
            ColorSpace::Monochrome => Some("4:0:0".to_owned()),
            _ => None,
        });
    for item in handle.all_metadata() {
        if item.content_type == "application/rdf+xml" {
            return String::from_utf8(item.raw_data)
                .map(|xmp| (Some(xmp), chroma_subsampling))
                .map_err(|error| MetadataReadError::Read(format!("invalid HEIF XMP: {error}")));
        }
    }
    Ok((None, chroma_subsampling))
}

pub fn heif_metadata_digest(path: &Path) -> Option<u64> {
    heif_summary_xmp(path).0
}

/// Returns the revision digest and the original packet when the container
/// supports direct XMP reads. Other layouts use the full reader.
pub fn heif_summary_xmp(path: &Path) -> (Option<u64>, Option<String>) {
    let Ok(input) = MediaInput::open(path) else {
        return (None, None);
    };
    if let Some(xmp) = heif_xmp::read_shif(input.bytes()) {
        return (Some(xmp_digest(&xmp)), Some(xmp));
    }
    let digest = read_heif_xmp(&input)
        .ok()
        .flatten()
        .or_else(|| read_bounded_xmp_fallback(input.bytes()).ok().flatten())
        .as_deref()
        .map(xmp_digest);
    (digest, None)
}

fn xmp_digest(xmp: &str) -> u64 {
    let digest = Sha256::digest(xmp.as_bytes());
    u64::from_be_bytes(
        digest[..8]
            .try_into()
            .expect("SHA-256 prefix is eight bytes"),
    )
}

pub fn editable_from_embedded_xmp(xmp: &str) -> EditableMetadata {
    let tags = oxy_metadata_parser::xmp_tags(xmp).unwrap_or_default();
    let mut editable = editable_from_tags(&tags);
    overlay_xmp(&mut editable, xmp);
    editable
}

/// Compatibility path for damaged and synthetic BMFF files that libheif
/// refuses to open. Valid HEIF/HIF files always take the item-table path.
fn read_bounded_xmp_fallback(bytes: &[u8]) -> Result<Option<String>, MetadataReadError> {
    let bytes = &bytes[..bytes.len().min(1024 * 1024)];
    let start = bytes
        .windows(b"<x:xmpmeta".len())
        .position(|window| window == b"<x:xmpmeta");
    let Some(start) = start else {
        return Ok(None);
    };
    let close = b"</x:xmpmeta>";
    let Some(relative_end) = bytes[start..]
        .windows(close.len())
        .position(|window| window == close)
    else {
        return Ok(None);
    };
    let end = start + relative_end + close.len();
    std::str::from_utf8(&bytes[start..end])
        .map(|xml| Some(xml.to_owned()))
        .map_err(|error| MetadataReadError::Read(format!("invalid embedded XMP: {error}")))
}

fn overlay_document_xmp(document: &mut MetadataDocument, xml: &str) {
    overlay_xmp(&mut document.editable, xml);
    append_xmp_raw_tags(&mut document.raw, xml);
    match oxy_metadata_parser::xmp_tags(xml) {
        Ok(tags) => crate::metadata::capture::overlay_xmp(&mut document.capture, &tags),
        Err(error) => document.diagnostics.push(error.to_string()),
    }
}

fn overlay_xmp(metadata: &mut EditableMetadata, xml: &str) {
    let rating_value = xmp_value(xml, "Rating");
    if let Some(value) = rating_value.as_deref() {
        metadata.rating = parse_xmp_rating(value);
    }
    if let Some(value) = xmp_value(xml, "Label") {
        // An explicit Sony/Imaging Edge `None` is a clear operation, so it
        // must override a label discovered by the generic container parser.
        metadata.color_label = normalize_color_label(value);
    }
    metadata.pick_label = crate::metadata::xmp_prefixed_value(xml, "digiKam", "PickLabel")
        .as_deref()
        .and_then(parse_pick_label)
        .or_else(|| {
            rating_value
                .as_deref()
                .filter(|value| is_rejected_xmp_rating(value))
                .map(|_| crate::types::PickLabel::Rejected)
        })
        .or(metadata.pick_label);
    let keywords = crate::metadata::xmp_array_values(xml, "dc", "subject");
    if !keywords.is_empty() || xml.contains("<dc:subject") {
        metadata.keywords = keywords;
    }
    let hierarchical = crate::metadata::xmp_array_values(xml, "lr", "hierarchicalSubject");
    if !hierarchical.is_empty() || xml.contains("<lr:hierarchicalSubject") {
        metadata.hierarchical_keywords = hierarchical;
    }
}

fn append_xmp_raw_tags(tags: &mut Vec<RawMetadataTag>, xml: &str) {
    for name in ["Rating", "Label"] {
        if let Some(value) = xmp_value(xml, name) {
            if let Some(existing) = tags
                .iter_mut()
                .find(|tag| tag.namespace == "XMP" && tag.name == name)
            {
                existing.value = value;
            } else {
                tags.push(RawMetadataTag {
                    namespace: "XMP".to_owned(),
                    name: name.to_owned(),
                    value,
                });
            }
        }
    }
    if let Some(value) = crate::metadata::xmp_prefixed_value(xml, "digiKam", "PickLabel") {
        if let Some(existing) = tags
            .iter_mut()
            .find(|tag| tag.namespace == "XMP" && tag.name == "PickLabel")
        {
            existing.value = value;
        } else {
            tags.push(RawMetadataTag {
                namespace: "XMP".to_owned(),
                name: "PickLabel".to_owned(),
                value,
            });
        }
    }
}

fn split_list(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .collect()
}

fn xmp_list(tags: &[Tag], name: &str) -> Vec<String> {
    tags.iter()
        .find(|tag| tag.group == "XMP" && tag.name == name)
        .map_or_default(|tag| match &tag.typed_value {
            Some(TagValue::StringArray(values)) => values.clone(),
            _ => split_list(&tag.value),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_xmp_arrays_preserve_commas_unicode_and_duplicate_members() {
        let tags = oxy_metadata_parser::xmp_tags(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
<rdf:Description xmlns:dc="http://purl.org/dc/elements/1.1/"
 xmlns:lr="http://ns.adobe.com/lightroom/1.0/">
<dc:subject><rdf:Bag><rdf:li>中文,标签</rdf:li><rdf:li>alpha</rdf:li><rdf:li>中文,标签</rdf:li></rdf:Bag></dc:subject>
<lr:hierarchicalSubject><rdf:Seq><rdf:li>People|Last, First</rdf:li><rdf:li>人物|甲</rdf:li></rdf:Seq></lr:hierarchicalSubject>
</rdf:Description></rdf:RDF></x:xmpmeta>"#,
        )
        .unwrap();
        let document = document_from_tags(&tags, Path::new("photo.jpg"), None);
        assert_eq!(
            document.editable.keywords,
            ["中文,标签", "alpha", "中文,标签"]
        );
        assert_eq!(
            document.editable.hierarchical_keywords,
            ["People|Last, First", "人物|甲"]
        );
    }

    #[test]
    fn heif_counter_clockwise_rotation_orients_focus_coordinates() {
        let tags = [
            Tag::new("MakerNotes", "FocusLocation", "7008 4672 1204 2277"),
            Tag::new("MakerNotes", "FocusFrameSize", "219 217 1"),
            Tag::new("HEIF", "Rotation", "270"),
        ];

        let focus = focus_from_tags(&tags, Some((4_672, 7_008))).unwrap();
        assert_eq!(
            (focus.coordinate_width, focus.coordinate_height),
            (4_672, 7_008)
        );
        assert_eq!(focus.regions[0].center_x, 2_277);
        assert_eq!(focus.regions[0].center_y, 5_804);
        assert_eq!(focus.regions[0].width, Some(217));
        assert_eq!(focus.regions[0].height, Some(219));
    }

    #[test]
    fn normalizes_a_format_neutral_tag_document() {
        let tags = vec![
            Tag::new("EXIF", "Make", "SONY"),
            Tag::new("EXIF", "FNumber", "28/10"),
            Tag::new("XMP", "Rating", "4"),
            Tag::new("XMP", "Label", "red"),
            Tag::new("XMP", "PickLabel", "3"),
        ];
        let document = document_from_tags(&tags, Path::new("photo.jpg"), None);
        assert_eq!(document.capture.camera_make.as_deref(), Some("SONY"));
        assert_eq!(document.capture.aperture.as_deref(), Some("f/2.8"));
        assert_eq!(document.editable.rating, Some(4));
        assert_eq!(document.editable.color_label.as_deref(), Some("Red"));
        assert_eq!(
            document.editable.pick_label,
            Some(crate::types::PickLabel::Accepted)
        );
        assert_eq!(document.raw.len(), 5);
    }

    #[test]
    fn embedded_none_label_clears_an_earlier_color_projection() {
        let mut metadata = EditableMetadata {
            color_label: Some("Red".into()),
            ..EditableMetadata::default()
        };

        overlay_xmp(&mut metadata, "<rdf:Description xmp:Label='None' />");

        assert_eq!(metadata.color_label, None);
    }

    #[test]
    fn prefers_structural_chroma_subsampling_and_normalizes_exif_values() {
        let tags = vec![
            Tag::new("EXIF", "YCbCrSubSampling", "2 1"),
            Tag::new("JPEG", "ChromaSubsampling", "4:2:0"),
        ];
        let document = document_from_tags(&tags, Path::new("photo.jpg"), None);
        assert_eq!(
            document.capture.chroma_subsampling.as_deref(),
            Some("4:2:0")
        );

        let exif_only = document_from_tags(
            &[Tag::new("EXIF", "YCbCrSubSampling", "2, 1")],
            Path::new("photo.jpg"),
            None,
        );
        assert_eq!(
            exif_only.capture.chroma_subsampling.as_deref(),
            Some("4:2:2")
        );
    }

    #[test]
    fn sony_hif_editable_summary_matches_full_read() {
        let Some(path) = crate::metadata::sony_hif_fixture() else {
            return;
        };
        let (digest, xmp) = heif_summary_xmp(&path);
        let xmp = xmp.expect("Sony fixture should use the direct XMP reader");
        assert_eq!(
            Some(xmp.as_str()),
            read_heif_xmp(&MediaInput::open(&path).unwrap())
                .unwrap()
                .as_deref()
        );
        assert_eq!(digest, Some(xmp_digest(&xmp)));
        assert_eq!(
            editable_from_embedded_xmp(&xmp),
            NativeMetadataReader.read(&path, None).unwrap().editable
        );
    }

    #[test]
    fn reads_chroma_subsampling_from_repository_hif() {
        let Some(path) = crate::metadata::sony_hif_fixture() else {
            eprintln!("skipping: Sony HIF fixture unavailable (set OXY_HIF_FIXTURE)");
            return;
        };
        let document = NativeMetadataReader.read(&path, None).unwrap();
        assert_eq!(
            document.capture.chroma_subsampling.as_deref(),
            Some("4:2:2")
        );
        assert_eq!(document.capture.color_temperature.as_deref(), Some("Auto"));
        assert_eq!(document.capture.tint.as_deref(), Some("0"));
        assert_eq!(
            document.capture.dynamic_range_optimizer.as_deref(),
            Some("Lv5")
        );
    }

    #[test]
    fn jpeg_dimensions_handle_short_and_oversized_headers() {
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut jpeg)
            .encode_image(&image::DynamicImage::new_rgb8(19, 13))
            .unwrap();
        let mut normal = jpeg.clone();
        normal.resize(JPEG_DIMENSION_PREFIX + 1, 0);
        assert_eq!(raster_dimensions(&normal), Some((19, 13)));

        // Insert APP15 segments before SOF. The first attempt ends inside
        // the last APP15, so only the original decoder input can succeed.
        let mut extended = vec![0xff, 0xd8];
        while extended.len() < JPEG_DIMENSION_PREFIX {
            extended.extend_from_slice(&[0xff, 0xef, 0xff, 0xff]);
            extended.resize(extended.len() + 65_533, 0);
        }
        assert_eq!(raster_dimensions(&extended[..JPEG_DIMENSION_PREFIX]), None);
        extended.extend_from_slice(&jpeg[2..]);
        assert_eq!(raster_dimensions(&extended), Some((19, 13)));
    }

    #[test]
    fn jpeg_dimensions_reject_a_frame_without_a_valid_scan_header() {
        let mut jpeg = vec![
            0xff, 0xd8, 0xff, 0xc0, 0, 11, 8, 0, 13, 0, 19, 1, 1, 0x11, 0, 0xff, 0xd9,
        ];
        jpeg.resize(JPEG_DIMENSION_PREFIX + 1, 0);
        assert_eq!(raster_dimensions(&jpeg), None);
    }

    #[test]
    fn reads_chroma_subsampling_from_jpeg_frame() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("photo.jpg");
        let sof = [8, 0, 16, 0, 16, 3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1];
        let mut jpeg = vec![0xff, 0xd8, 0xff, 0xc0];
        jpeg.extend_from_slice(&u16::try_from(sof.len() + 2).unwrap().to_be_bytes());
        jpeg.extend_from_slice(&sof);
        jpeg.extend_from_slice(&[0xff, 0xd9]);
        std::fs::write(&path, jpeg).unwrap();

        let document = NativeMetadataReader.read(&path, None).unwrap();
        assert_eq!(
            document.capture.chroma_subsampling.as_deref(),
            Some("4:2:0")
        );
    }
}
