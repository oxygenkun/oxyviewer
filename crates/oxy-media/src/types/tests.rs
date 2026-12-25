use super::AssetKind;
use std::path::Path;

#[test]
fn asset_kind_classifies_supported_paths_case_insensitively() {
    for (name, expected) in [
        ("photo.ARW", AssetKind::Raw),
        ("photo.ARQ", AssetKind::Raw),
        ("photo.Cr2", AssetKind::Raw),
        ("photo.cr3", AssetKind::Raw),
        ("photo.NeF", AssetKind::Raw),
        ("photo.Nrw", AssetKind::Raw),
        ("photo.DnG", AssetKind::Raw),
        ("photo.RAF", AssetKind::Raw),
        ("photo.rW2", AssetKind::Raw),
        ("photo.oRf", AssetKind::Raw),
        ("photo.X3f", AssetKind::Raw),
        ("photo.JPEG", AssetKind::Jpeg),
        ("photo.HIF", AssetKind::Heif),
        ("photo.png", AssetKind::Png),
        ("photo.TIFF", AssetKind::Tiff),
        ("photo.HSP", AssetKind::Tiff),
        ("photo.webp", AssetKind::Webp),
    ] {
        assert_eq!(AssetKind::from_path(Path::new(name)), Some(expected));
    }
    // RWL remains a decoder compatibility hint, outside folder discovery.
    assert_eq!(AssetKind::from_path(Path::new("photo.RWL")), None);
    assert_eq!(AssetKind::from_path(Path::new("photo.txt")), None);
    assert_eq!(AssetKind::from_path(Path::new("photo")), None);
}
