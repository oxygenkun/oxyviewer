//! The GPUI frontend has its own database and cache. Smoke runs never open them.
use crate::workspace::Layout;
use oxy_core::AppPaths;
use std::{
    io,
    path::{Path, PathBuf},
};
use tempfile::{NamedTempFile, TempDir};

pub struct Profile {
    data: PathBuf,
    cache: PathBuf,
    temporary: Option<TempDir>,
}

impl Profile {
    pub fn new(temporary: bool) -> Result<Self, String> {
        if temporary {
            let root = tempfile::Builder::new()
                .prefix("oxy-gpui-")
                .tempdir()
                .map_err(|e| e.to_string())?;
            let mut profile = Self::under(root.path());
            profile.temporary = Some(root);
            return Ok(profile);
        }
        if let Some(dir) = std::env::var_os("OXY_GPUI_HOME") {
            let dir = PathBuf::from(dir);
            if !dir.is_absolute() {
                return Err("OXY_GPUI_HOME must be an absolute directory".into());
            }
            return Ok(Self::under(&dir));
        }
        Ok(Self {
            data: dirs::data_local_dir()
                .ok_or("No local data directory")?
                .join("oxyviewer-gpui"),
            cache: dirs::cache_dir()
                .ok_or("No cache directory")?
                .join("oxyviewer-gpui"),
            temporary: None,
        })
    }

    pub fn under(dir: &Path) -> Self {
        Self {
            data: dir.join("data"),
            cache: dir.join("cache"),
            temporary: None,
        }
    }

    pub fn paths(&self) -> AppPaths {
        AppPaths::from_roots(self.data.clone(), self.cache.clone())
    }

    fn file(&self) -> PathBuf {
        self.paths().data_dir.join("workspace-v1.json")
    }

    pub fn layout(&self) -> io::Result<Layout> {
        match std::fs::File::open(self.file()) {
            Ok(file) => Ok(serde_json::from_reader::<_, Layout>(file)?.validated()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Layout::default()),
            Err(e) => Err(e),
        }
    }

    pub fn save(&self, layout: Layout) -> io::Result<()> {
        if self.temporary.is_some() {
            return Ok(());
        }
        let mut temp = NamedTempFile::new_in(self.paths().data_dir)?;
        serde_json::to_writer(&mut temp, &layout)?;
        temp.persist(self.file())?;
        Ok(())
    }

    pub fn retain(self) {
        if let Some(dir) = self.temporary {
            eprintln!("Retained temporary state at {}", dir.keep().display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::Panel;

    #[test]
    fn reopen_restores_preferences_without_transient_drag_state() {
        let dir = tempfile::tempdir().unwrap();
        let profile = Profile::under(dir.path());
        std::fs::create_dir_all(profile.paths().data_dir).unwrap();
        let mut layout = profile.layout().unwrap();
        layout.drag = Some(Panel::Sidebar);
        layout.resize(1200., 310.);
        layout.inspector = false;
        profile.save(layout).unwrap();
        let saved = Profile::under(dir.path()).layout().unwrap();
        assert_eq!(saved.drag, None);
        assert!(!saved.inspector);
        assert_eq!(saved.columns(1200.).left, 310.);
        std::fs::write(profile.file(), b"invalid").unwrap();
        assert!(profile.layout().is_err());
        assert_eq!(std::fs::read(profile.file()).unwrap(), b"invalid");
    }
}
