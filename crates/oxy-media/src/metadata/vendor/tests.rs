use super::*;

#[test]
fn sony_location_cannot_override_another_maker_or_be_selected_by_xmp() {
    let mut tags = [
        Tag::new("EXIF", "Make", "  SONY Corporation "),
        Tag::new("XMP", "Make", "SONY"),
        Tag::new("MakerNotes", "FocusLocation", "6000 4000 1200 800"),
    ];
    assert!(super::focus(&tags, None).is_some());
    for make in ["Canon", "Panasonic", "NotSony"] {
        tags[0].value = make.into();
        assert!(super::focus(&tags, None).is_none());
    }
    tags[1].value = "Canon".into();
    assert!(super::focus(&tags[1..], None).is_some());
}

#[test]
fn real_panasonic_jpeg_raw_pair_has_matching_face_regions() {
    let Some(directory) = std::env::var_os("OXY_PANASONIC_PAIR_DIR") else {
        return;
    };
    let directory = std::path::Path::new(&directory);
    let read = |name| {
        let tags = oxy_metadata_parser::tags(directory.join(name)).unwrap();
        assert_eq!(
            value(&tags, "MakerNotes", "Face1Position"),
            Some("230 101 16 16")
        );
        super::focus(&tags, None).unwrap()
    };
    let jpeg = read("PANA5004.JPG");
    let raw = read("PANA5004.RW2");
    assert_eq!(jpeg, raw);
    assert_eq!(
        (jpeg.coordinate_width, jpeg.coordinate_height),
        (4000, 6000)
    );
    assert_eq!(jpeg.regions.len(), 1);
    let region = &jpeg.regions[0];
    assert_eq!((region.center_x, region.center_y), (1894, 1687));
    assert_eq!((region.width, region.height), (Some(300), Some(300)));
    eprintln!("PANA5004 JPG/RW2: {jpeg:?}");
}

#[test]
fn real_camera_focus_fixture() {
    for variable in ["OXY_CR3_FIXTURE", "OXY_RW2_FIXTURE"] {
        let Some(path) = std::env::var_os(variable) else {
            continue;
        };
        let tags = oxy_metadata_parser::tags(std::path::Path::new(&path)).unwrap();
        for tag in tags.iter().filter(|tag| {
            matches!(
                tag.name.as_str(),
                "Orientation"
                    | "AFImageWidth"
                    | "AFImageHeight"
                    | "AFAreaXPositions"
                    | "AFAreaYPositions"
                    | "AFPointsInFocus"
                    | "AFPointPosition"
                    | "PanasonicImageWidth"
                    | "PanasonicImageHeight"
                    | "NumFacePositions"
                    | "Face1Position"
                    | "ThumbnailImageWidth"
                    | "ThumbnailImageHeight"
            )
        }) {
            eprintln!(
                "{} {} {}",
                tag.group,
                tag.name,
                tag.value.chars().take(80).collect::<String>()
            );
        }
        let focus = super::focus(&tags, None);
        eprintln!("{variable}: {focus:?}");
        if variable == "OXY_CR3_FIXTURE" {
            assert!(
                !focus
                    .expect("Canon fixture has an AF position")
                    .regions
                    .is_empty()
            );
        } else {
            let position =
                value(&tags, "MakerNotes", "AFPointPosition").expect("Panasonic AF tag parsed");
            if position == "n/a" && positive(&tags, "NumFacePositions").is_some() {
                assert!(focus.as_ref().is_some_and(|info| !info.regions.is_empty()));
            } else if position == "n/a" {
                assert!(focus.is_none());
            } else {
                assert!(focus.is_some());
            }
        }
    }
}

#[test]
fn canon_rotates_only_in_focus_regions_and_preserves_signed_coordinates() {
    let tags = vec![
        Tag::new("EXIF", "Make", "Canon"),
        Tag::new("EXIF", "Model", "Canon EOS R6 Mark II"),
        Tag::new("MakerNotes", "AFImageWidth", "6000"),
        Tag::new("MakerNotes", "AFImageHeight", "4000"),
        Tag::new("MakerNotes", "ValidAFPoints", "3"),
        Tag::new("MakerNotes", "AFAreaXPositions", "-1200 100 300"),
        Tag::new("MakerNotes", "AFAreaYPositions", "400 -200 100"),
        Tag::new("MakerNotes", "AFAreaWidths", "100 200 300"),
        Tag::new("MakerNotes", "AFAreaHeights", "50 60 70"),
        Tag::new("MakerNotes", "AFPointsInFocus", "0,2,99"),
    ];
    let focus = super::focus(&tags, Some((4000, 6000))).unwrap();
    assert_eq!(
        (focus.coordinate_width, focus.coordinate_height),
        (4000, 6000)
    );
    assert_eq!(focus.regions.len(), 2);
    assert_eq!(
        (focus.regions[0].center_x, focus.regions[0].center_y),
        (2400, 1800)
    );
    assert_eq!(
        (focus.regions[0].width, focus.regions[0].height),
        (Some(50), Some(100))
    );
    let mut no_focus = tags;
    no_focus.last_mut().unwrap().value = "(none)".into();
    assert_eq!(super::focus(&no_focus, None), None);
}

#[test]
fn panasonic_faces_ignore_thumbnail_padding_and_yield_to_valid_af() {
    let mut tags = vec![
        Tag::new("EXIF", "Make", "Panasonic"),
        Tag::with_typed(
            "EXIF",
            "Orientation",
            "Rotate 270 CW",
            oxy_metadata_parser::core::TagValue::U16(8),
        ),
        Tag::new("EXIF", "ThumbnailImageWidth", "160"),
        Tag::new("EXIF", "ThumbnailImageHeight", "106"),
        Tag::new("MakerNotes", "PanasonicImageWidth", "6000"),
        Tag::new("MakerNotes", "PanasonicImageHeight", "4000"),
        Tag::new("MakerNotes", "NumFacePositions", "3"),
        Tag::new("MakerNotes", "Face1Position", "213 76 13 13"),
        Tag::new("MakerNotes", "Face2Position", "100 50 20 10"),
        Tag::new("MakerNotes", "Face3Position", "65535 65535 0 0"),
        Tag::new("MakerNotes", "AFPointPosition", "n/a"),
    ];
    let info = super::focus(&tags, None).unwrap();
    assert_eq!(
        (info.coordinate_width, info.coordinate_height),
        (4000, 6000)
    );
    assert_eq!(info.regions.len(), 2);
    let region = &info.regions[0];
    assert_eq!((region.center_x, region.center_y), (1425, 2006));
    assert_eq!((region.width, region.height), (Some(244), Some(244)));

    // Companion JPEG has padding absent from the RAW thumbnail. Neither
    // that padding nor a missing thumbnail changes camera coordinates.
    tags[3].value = "120".into();
    assert_eq!(super::focus(&tags, None), Some(info.clone()));
    tags[2].name = "UnusedWidth".into();
    tags[3].name = "UnusedHeight".into();
    assert_eq!(super::focus(&tags, None), Some(info));

    tags.last_mut().unwrap().value = "0.5 0.5".into();
    let info = super::focus(&tags, None).unwrap();
    assert_eq!(info.regions.len(), 1);
    assert_eq!(
        (info.regions[0].center_x, info.regions[0].center_y),
        (2000, 3000)
    );
    tags.last_mut().unwrap().value = "n/a".into();
    tags[6].value = "0".into();
    assert!(super::focus(&tags, None).is_none());
}

#[test]
fn panasonic_preserves_fractional_position_and_rejects_invalid_sentinels() {
    let mut tags = vec![
        Tag::new("EXIF", "Make", "Panasonic"),
        Tag::new("MakerNotes", "PanasonicImageWidth", "6000"),
        Tag::new("MakerNotes", "PanasonicImageHeight", "4000"),
        Tag::new("MakerNotes", "AFPointPosition", "0.3125 0.625"),
    ];
    let focus = super::focus(&tags, Some((4000, 6000))).unwrap();
    assert_eq!(
        (focus.regions[0].center_x, focus.regions[0].center_y),
        (1500, 1875)
    );
    assert_eq!(focus.regions[0].width, None);
    for invalid in ["n/a", "none", "16777216 16777216", "NaN 0.5", "-0.1 0.5"] {
        tags.last_mut().unwrap().value = invalid.into();
        assert_eq!(super::focus(&tags, None), None);
    }
}
