//! View Sigma Quattro X3F via its verified camera rendering. Foveon
//! development is not available in the bundled RAW backend.

use crate::types::DisplayDimensions;
use std::io::Cursor;

pub(crate) fn preview(bytes: &[u8]) -> Result<(&[u8], DisplayDimensions), String> {
    let jpeg = oxy_metadata_parser::x3f_jpeg(bytes)
        .ok_or("X3F lacks a supported full-size camera JPEG")?;
    let header = crate::formats::jpeg::probe(&mut Cursor::new(jpeg), jpeg.len() as u64, || false)
        .map_err(|error| error.to_string())?;
    let encoded = header.encoded_dimensions.ok_or("Missing X3F JPEG size")?;
    let orientation = header.exif.orientation.unwrap_or(1);
    if !header.complete || !(1..=8).contains(&orientation) {
        return Err("Invalid X3F JPEG header".into());
    }
    Ok((jpeg, encoded.to_display(orientation as u8)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media_input::{MediaInput, MediaReadScope};

    #[test]
    fn rejects_an_unrelated_jpeg_or_empty_container() {
        assert!(preview(b"\xff\xd8\xff\xd9").is_err());
        assert!(preview(b"FOVb").is_err());
    }

    #[test]
    #[ignore = "requires Sigma sd Quattro H X3F fixtures"]
    fn camera_rendering_and_metadata_share_one_input_and_display_geometry() {
        let root =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cameras");
        for (file, size) in [
            ("2494.X3F", (6192, 4128)),
            ("sigma_sd_quattro_h.X3F", (6192, 4128)),
            ("sigma_sd_quattro_h_29.X3F", (4128, 6192)),
        ] {
            let path = root.join(file);
            let scope = MediaReadScope::for_path(&path).unwrap();
            let input = MediaInput::open(&path).unwrap();
            let (_, actual) = preview(input.bytes()).unwrap();
            assert_eq!(actual.0, size.into());
            assert_eq!(crate::pipeline::raw::dimensions(&path).unwrap(), actual.0);
            assert!(
                input
                    .tags()
                    .unwrap()
                    .iter()
                    .any(|tag| tag.name == "Model" && tag.value == "sd Quattro H")
            );
            assert_eq!(scope.content_opens(), 1);
        }
    }
}
