//! Qualify camera HEVC representations before requesting a native decode.
#[cfg(target_os = "macos")]
use super::cr3::pq;
use super::{RawFormat, nef::hlg};
use crate::{MediaError, media_input::MediaInput, types::EncodedDimensions};
use image::{DynamicImage, metadata::Orientation};
#[cfg(target_os = "macos")]
use oxy_metadata_parser::canon_pq;
use oxy_metadata_parser::nikon_hlg;
use std::path::Path;

#[derive(Clone, Copy)]
pub(crate) enum Picture {
    #[cfg(target_os = "macos")]
    CanonPreview,
    #[cfg(target_os = "macos")]
    CanonGrid,
    NikonPreview,
}

impl Picture {
    pub(crate) fn for_path(path: &Path, full: bool) -> Option<Self> {
        match (RawFormat::from_path(path)?, full) {
            #[cfg(target_os = "macos")]
            (RawFormat::Cr3, true) => Some(Self::CanonGrid),
            #[cfg(target_os = "macos")]
            (RawFormat::Cr3, false) => Some(Self::CanonPreview),
            (RawFormat::Nef, false) => Some(Self::NikonPreview),
            _ => None,
        }
    }

    pub(crate) fn probe(
        self,
        input: &MediaInput,
    ) -> Option<(&'static str, EncodedDimensions, Orientation)> {
        let data = input.bytes();
        let (id, size) = match self {
            #[cfg(target_os = "macos")]
            Picture::CanonPreview => ("canon-pq-preview", canon_pq::preview(data)?.active),
            #[cfg(target_os = "macos")]
            Picture::CanonGrid => ("canon-pq-grid", canon_pq::full(data)?.active),
            Picture::NikonPreview => {
                let f = nikon_hlg::probe(data)?;
                ("nikon-hlg-preview", (f.width, f.height))
            }
        };
        let tags = input.tags().ok()?;
        let number = |name| {
            let tag = tags.iter().find(|t| t.group == "EXIF" && t.name == name)?;
            tag.typed_value
                .as_ref()
                .and_then(oxy_metadata_parser::core::TagValue::to_u32)
                .or_else(|| tag.value.parse().ok())
        };
        let exif = u8::try_from(number("Orientation")?).ok()?;
        let orientation = Orientation::from_exif(exif)?;
        #[cfg(target_os = "macos")]
        if matches!(self, Picture::CanonGrid)
            && size != (number("ImageWidth")?, number("ImageHeight")?)
        {
            return None;
        }
        Some((id, EncodedDimensions(size.into()), orientation))
    }

    pub(crate) fn decode(
        self,
        data: &[u8],
        cancelled: impl Fn() -> bool,
    ) -> Result<DynamicImage, MediaError> {
        match self {
            #[cfg(target_os = "macos")]
            Picture::CanonPreview => pq::decode(data),
            #[cfg(target_os = "macos")]
            Picture::CanonGrid => pq::full(data, cancelled),
            Picture::NikonPreview => hlg::decode(data, cancelled),
        }
    }
}
