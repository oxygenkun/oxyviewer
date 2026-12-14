//! Only registered roots are eligible for automatic restoration. An explicit
//! command-line path always wins over a saved location.
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct History {
    pub active: Option<PathBuf>,
    directories: BTreeMap<PathBuf, PathBuf>,
    pub portrait: BTreeMap<PathBuf, bool>,
}

impl History {
    pub fn visit(&mut self, root: &Path, directory: &Path) {
        self.active = Some(root.to_owned());
        self.directories
            .insert(root.to_owned(), directory.to_owned());
    }

    pub fn forget(&mut self, path: &Path) {
        self.directories.remove(path);
        self.portrait.remove(path);
        if self.active.as_deref() == Some(path) {
            self.active = None;
        }
    }

    pub fn destination(&self, roots: &[PathBuf]) -> Option<(PathBuf, PathBuf)> {
        let root = self
            .active
            .as_ref()
            .filter(|p| roots.contains(p))
            .or_else(|| roots.first())?;
        let directory = self
            .directories
            .get(root)
            .filter(|p| {
                p.starts_with(root) && !p.components().any(|v| v == std::path::Component::ParentDir)
            })
            .unwrap_or(root);
        Some((root.clone(), directory.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_registered_paths_are_restored_and_removal_forgets_orientation() {
        let mut h = History::default();
        let roots = [PathBuf::from("/one"), PathBuf::from("/two")];
        h.visit(&roots[0], Path::new("/one/../other"));
        h.visit(&roots[1], Path::new("/two/travel"));
        h.portrait.insert(roots[1].clone(), true);
        let mut h: History = serde_json::from_str(&serde_json::to_string(&h).unwrap()).unwrap();
        assert_eq!(h.destination(&roots).unwrap().1, Path::new("/two/travel"));
        assert_eq!(h.destination(&roots[..1]).unwrap().1, roots[0]);
        assert!(h.portrait[&roots[1]]);
        h.forget(&roots[1]);
        assert!(h.portrait.is_empty());
        assert_eq!(h.destination(&roots).unwrap().1, roots[0]);
        assert_eq!(h.destination(&[]), None);
    }
}
