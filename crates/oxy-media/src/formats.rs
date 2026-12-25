//! File-format knowledge and narrowly scoped compatibility rules.

pub(crate) mod heif;
pub(crate) mod hsp;
pub(crate) mod jpeg;
pub(crate) mod raw;
pub(crate) mod tiff;

pub(crate) fn is_hsp(path: &std::path::Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("hsp"))
}
