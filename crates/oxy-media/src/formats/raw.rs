//! RAW routing. The extension only selects a probe. The probe must verify
//! the file and the decoder grid before changing framing or native detail.
pub(crate) mod arw;
mod cr3;
mod geometry;
#[cfg(any(target_os = "macos", windows))]
pub(crate) mod hdr;
mod nef;
pub(crate) mod preview;
mod raf;
pub(crate) mod rw2;
pub(crate) mod x3f;

use crate::{
    MediaError, SourceRevision,
    media_input::MediaInput,
    types::{PixelDimensions, PreviewGeometry, RenderLevel},
};
use geometry::RawCrop;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RawFormat {
    Arw,
    Arq,
    Cr2,
    Cr3,
    Nef,
    Nrw,
    Dng,
    Raf,
    Rw2,
    Orf,
    X3f,
}

impl RawFormat {
    pub(crate) fn from_path(path: &Path) -> Option<Self> {
        Self::from_extension(path.extension()?.to_str()?)
    }

    pub(crate) fn from_extension(extension: &str) -> Option<Self> {
        // All admitted RAW suffixes are three ASCII bytes. No allocation on
        // discovery or when qualifying separate candidates for one request.
        let mut ext: [u8; 3] = extension.as_bytes().try_into().ok()?;
        ext.make_ascii_lowercase();
        Some(match &ext {
            b"arw" => Self::Arw,
            b"arq" => Self::Arq,
            b"cr2" => Self::Cr2,
            b"cr3" => Self::Cr3,
            b"nef" => Self::Nef,
            b"nrw" => Self::Nrw,
            b"dng" => Self::Dng,
            b"raf" => Self::Raf,
            b"rw2" => Self::Rw2,
            b"orf" => Self::Orf,
            b"x3f" => Self::X3f,
            _ => return None,
        })
    }
}

/// Keep file access lazy and bound to the revision used for publication.
pub(crate) struct RawSource<'a> {
    path: &'a Path,
    revision: &'a SourceRevision,
    format: Option<RawFormat>,
}

impl<'a> RawSource<'a> {
    pub(crate) fn new(path: &'a Path, revision: &'a SourceRevision) -> Self {
        Self {
            path,
            revision,
            format: RawFormat::from_path(path),
        }
    }

    fn open(&self) -> Result<MediaInput, MediaError> {
        MediaInput::open_for_revision(self.path, self.revision)
    }

    pub(crate) fn geometry(
        &self,
        display: PixelDimensions,
        developed: Option<PixelDimensions>,
    ) -> Result<Option<PreviewGeometry>, MediaError> {
        use RawFormat::*;
        let crop = match (self.format, developed) {
            (Some(Rw2), _) => {
                return Ok(rw2::crop(&mut self.open()?.reader())
                    .and_then(|crop| crop.geometry(display, developed)));
            }
            (Some(Cr3), _) => cr3::crop(&self.open()?),
            (Some(Arq), Some(grid)) => arw::pixel_shift_crop(self.open()?.bytes(), grid),
            (Some(Arw), Some(grid)) => arw::crop(self.open()?.bytes(), grid),
            (Some(Nef), Some(grid)) if nef::may_retain_margins(grid) => {
                nef::crop(&self.open()?, grid)
            }
            (Some(Raf), Some(grid)) if raf::may_retain_margins(grid) => {
                raf::crop(self.open()?.bytes(), grid)
            }
            _ => None,
        };
        Ok(crop.and_then(|crop| crop.geometry(display, developed)))
    }

    /// A complete IFD2 camera frame can be smaller than LibRaw's tiled canvas.
    pub(crate) fn embedded_frame(
        &self,
        canvas: PixelDimensions,
    ) -> Result<Option<PixelDimensions>, MediaError> {
        if self.format == Some(RawFormat::Arw)
            && canvas.width.is_multiple_of(512)
            && canvas.height.is_multiple_of(512)
        {
            return Ok(arw::tiled_frame(self.open()?.bytes(), canvas));
        }
        Ok(None)
    }

    /// A Nikon HLG RAW can expose only its padded IFD0 icon to LibRaw.
    pub(crate) fn padded_icon(
        &self,
        icon: PixelDimensions,
        canvas: PixelDimensions,
    ) -> Result<bool, MediaError> {
        Ok(self.format == Some(RawFormat::Nef)
            && nef::is_ifd_icon(icon)
            && nef::active_area(&self.open()?, canvas)
                .is_some_and(|area| nef::has_padding(icon, area)))
    }

    /// A developer may omit margins or apply the camera crop. Require an
    /// exact match before treating that output as a native resolution frame.
    pub(crate) fn developed_reference(
        &self,
        level: RenderLevel,
        canvas: PixelDimensions,
        output: PixelDimensions,
    ) -> Result<PixelDimensions, MediaError> {
        use RawFormat::*;
        if level == RenderLevel::Thumbnail || output == canvas {
            return Ok(canvas);
        }
        let area = match self.format {
            // A whole CinemaDNG frame may be smaller than the preview target.
            Some(Dng) => oxy_metadata_parser::cinema_dng::sigma_fp_crop(
                self.open()?.bytes(),
                (canvas.width, canvas.height),
            )
            .map(Into::into),
            _ if level != RenderLevel::Full => None,
            Some(Nef) => nef::active_area(&self.open()?, canvas),
            Some(Raf) => raf::native_area(self.open()?.bytes(), canvas),
            Some(Arw) => arw::native_area(self.open()?.bytes(), canvas),
            Some(Rw2) => rw2::crop(&mut self.open()?.reader())
                .and_then(|crop| crop.native_output(canvas, output)),
            _ => None,
        };
        Ok(if area == Some(output) { output } else { canvas })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unrelated_grids_and_origins_skip_probes_but_matching_ones_check_revision() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.NeF");
        std::fs::write(&path, b"before").unwrap();
        let revision = SourceRevision::observe(&path).unwrap();
        std::fs::write(&path, b"after").unwrap();
        let source = RawSource::new(&path, &revision);
        let grid = (4786, 3194).into();
        let small = (512, 341).into();
        assert_eq!(source.geometry(grid, None).unwrap(), None);
        assert_eq!(source.geometry(small, Some(small)).unwrap(), None);
        assert_eq!(
            source
                .developed_reference(RenderLevel::Preview, grid, small)
                .unwrap(),
            grid
        );
        assert!(!source.padded_icon(small, grid).unwrap());
        assert!(matches!(
            source.geometry(grid, Some(grid)),
            Err(MediaError::StaleSourceRevision)
        ));
        assert!(matches!(
            source.padded_icon((160, 120).into(), grid),
            Err(MediaError::StaleSourceRevision)
        ));
    }
}
