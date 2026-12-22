//! Reuse an immediate child listing only when asset discovery saw every
//! directory unambiguously. Never resolve symlinks or descend for this hint.
use super::{DirectorySummary, FsCatalog, migration, sort_directories};
use std::{ffi::OsStr, path::Path, sync::atomic::Ordering};

/// Bound the work on the first-page path for folders dominated by subfolders.
/// The normal tree loader handles larger listings off the critical path.
const MAX_CHILDREN: usize = 256;

pub(crate) enum ScanContext {
    Background,
    Foreground {
        generation: u64,
        entries: Option<Vec<DirectorySummary>>,
    },
}

impl ScanContext {
    pub(crate) fn begin(catalog: &FsCatalog) -> Self {
        Self::Foreground {
            generation: catalog.directory_cache_generation.load(Ordering::Acquire),
            entries: Some(Vec::new()),
        }
    }

    pub(super) fn add(&mut self, root: &Path, name: &OsStr) {
        let Self::Foreground {
            entries: Some(entries),
            ..
        } = self
        else {
            return;
        };
        if migration::is_workspace_entry(name) {
            return;
        }
        let Some(name) = name.to_str() else { return };
        if entries.len() == MAX_CHILDREN {
            self.discard();
            return;
        }
        entries.push(DirectorySummary {
            path: root.join(name),
            name: name.to_owned(),
            has_children: true,
        });
    }

    pub(crate) fn discard(&mut self) {
        if let Self::Foreground { entries, .. } = self {
            *entries = None;
        }
    }

    pub(crate) fn publish(self, catalog: &FsCatalog, directory: &Path) {
        if let Self::Foreground {
            generation,
            entries: Some(mut entries),
        } = self
        {
            sort_directories(&mut entries);
            catalog.cache_directories(directory, generation, entries.into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::{list_directories, scan_assets_portable_cancellable};
    use std::fs;

    #[test]
    fn portable_listing_is_bounded_and_matches_tree_rules() {
        let volume = tempfile::tempdir().unwrap();
        let root = volume.path();
        for name in ["Zoo", "alps.jpg", ".oxyviewer-migration-32.partial"] {
            fs::create_dir(root.join(name)).unwrap();
        }
        let catalog = FsCatalog::default();
        let mut children = ScanContext::begin(&catalog);
        let photos =
            scan_assets_portable_cancellable(root, |_| {}, || false, &mut children).unwrap();
        assert!(photos.is_empty());
        children.publish(&catalog, root);
        let expected = list_directories(root).unwrap();
        assert_eq!(expected.len(), 2);
        assert_eq!(catalog.directory_cache.read()[root].as_ref(), &expected);

        let mut children = ScanContext::begin(&catalog);
        for i in 0..=MAX_CHILDREN {
            children.add(root, OsStr::new(&format!("child-{i}")));
        }
        assert!(matches!(
            children,
            ScanContext::Foreground { entries: None, .. }
        ));
    }

    #[test]
    fn refresh_and_newer_cache_entries_win_against_a_late_asset_scan() {
        let volume = tempfile::tempdir().unwrap();
        let root = volume.path();
        let catalog = FsCatalog::default();
        let stale = ScanContext::begin(&catalog);
        catalog.invalidate_directory(root);
        stale.publish(&catalog, root);
        assert!(!catalog.directory_cache.read().contains_key(root));

        let late = ScanContext::begin(&catalog);
        fs::create_dir(root.join("new")).unwrap();
        let current = catalog.cached_directories(root).unwrap();
        late.publish(&catalog, root);
        assert_eq!(catalog.directory_cache.read()[root], current);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_requires_the_tree_loader_to_check_its_target() {
        let volume = tempfile::tempdir().unwrap();
        let root = volume.path();
        fs::create_dir(root.join("nested")).unwrap();
        std::os::unix::fs::symlink(root.join("nested"), root.join("alias")).unwrap();
        let catalog = FsCatalog::default();
        let mut children = ScanContext::begin(&catalog);
        crate::files::scan_assets_with_context(root, |_| {}, || false, &mut children).unwrap();
        children.publish(&catalog, root);
        assert!(!catalog.directory_cache.read().contains_key(root));
        assert_eq!(catalog.cached_directories(root).unwrap().len(), 2);
    }
}
