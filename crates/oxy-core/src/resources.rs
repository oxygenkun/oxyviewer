pub mod cache;
pub mod diagnostics;
pub(crate) mod embedded_metadata;
pub(crate) mod metadata;
pub mod motion;
pub mod neighbors;
pub(crate) mod preview;
pub(crate) mod projections;
pub(crate) mod repo;
pub(crate) mod schema;
pub mod service;
pub mod thumbnails;
pub mod types;

/// Scheduling boundary for the currently displayed folder or search tree.
/// The browse session supplies the base, independent of the tree selection.
#[derive(Clone)]
pub(crate) struct MediaScope {
    pub base: std::path::PathBuf,
    pub recursive: bool,
}

impl MediaScope {
    pub fn contains(&self, path: &std::path::Path) -> bool {
        path.parent().is_some_and(|parent| {
            parent == self.base
                || self.recursive
                    && parent.strip_prefix(&self.base).is_ok_and(|tail| {
                        tail.components()
                            .all(|part| matches!(part, std::path::Component::Normal(_)))
                    })
        })
    }
}
