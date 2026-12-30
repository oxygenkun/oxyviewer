//! CR3 AspectInfo uses coordinates within the uncropped CMT1 image.
//! Sensor borders include optical black pixels and have a different origin.
#[cfg(any(target_os = "macos", windows))]
pub(crate) mod pq;
use super::RawCrop;
use crate::{media_input::MediaInput, types::PreviewContentRect};
use oxy_metadata_parser::{Tag, core::TagValue};

pub(crate) fn crop(input: &MediaInput) -> Option<RawCrop> {
    from_tags(input.tags().ok()?)
}

fn from_tags(tags: &[Tag]) -> Option<RawCrop> {
    let dimension = |group: &str, name: &str| {
        let tag = tags
            .iter()
            .find(|tag| tag.group == group && tag.name == name)?;
        tag.typed_value
            .as_ref()
            .and_then(TagValue::to_u32)
            .or_else(|| tag.value.parse::<u32>().ok())
    };
    let aspect = |name| dimension("MakerNotes", name);
    let selected = PreviewContentRect {
        x: aspect("CroppedImageLeft")?,
        y: aspect("CroppedImageTop")?,
        width: aspect("CroppedImageWidth")?,
        height: aspect("CroppedImageHeight")?,
    };
    let active = PreviewContentRect {
        x: 0,
        y: 0,
        width: dimension("EXIF", "ImageWidth")?,
        height: dimension("EXIF", "ImageHeight")?,
    };
    let orientation = u8::try_from(dimension("EXIF", "Orientation").unwrap_or(1)).ok()?;
    RawCrop::new(active, selected, orientation)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aspect_info_uses_original_coordinates_and_exif_orientation() {
        let mut tags = [
            Tag::new("EXIF", "ImageWidth", "6000"),
            Tag::new("EXIF", "ImageHeight", "4000"),
            Tag::with_typed("EXIF", "Orientation", "Rotate 90 CW", TagValue::U16(6)),
            Tag::new("MakerNotes", "CroppedImageLeft", "1000"),
            Tag::new("MakerNotes", "CroppedImageTop", "0"),
            Tag::new("MakerNotes", "CroppedImageWidth", "4000"),
            Tag::new("MakerNotes", "CroppedImageHeight", "4000"),
        ];
        assert!(from_tags(&tags).is_some());
        assert!(from_tags(&tags[..6]).is_none());
        tags[3].value = "2001".into();
        assert!(from_tags(&tags).is_none());
        tags[3].value = "4294967295".into();
        assert!(from_tags(&tags).is_none());
        tags[3] = Tag::new("XMP", "CroppedImageLeft", "1000");
        assert!(from_tags(&tags).is_none());
    }
}
