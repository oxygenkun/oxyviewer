//! File-format knowledge and narrowly scoped compatibility rules.

pub(crate) mod arw;
pub(crate) mod canon;
pub(crate) mod heif;
pub(crate) mod hsp;
pub(crate) mod jpeg;
pub(crate) mod nef;
pub(crate) mod raf;
mod raw_crop;
pub(crate) mod rw2;
pub(crate) mod tiff;
pub(crate) mod x3f;

pub(crate) use raw_crop::RawCrop;

pub(crate) fn is_hsp(path: &std::path::Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("hsp"))
}
