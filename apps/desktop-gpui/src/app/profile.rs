//! The GPUI frontend has its own database and cache. Smoke runs never open them.
use crate::browsing::history::History;
use crate::{shell::bindings::Bindings, workspace::Layout};
#[derive(serde::Serialize, serde::Deserialize)]
struct Preferences {
    #[serde(flatten)]
    layout: Layout,
    #[serde(default)]
    bindings: Bindings,
    #[serde(default)]
    history: History,
}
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

    pub fn preferences(&self) -> io::Result<(Layout, Bindings, History)> {
        match std::fs::File::open(self.file()) {
            Ok(file) => {
                let p: Preferences = serde_json::from_reader(file)?;
                Ok((p.layout.validated(), p.bindings, p.history))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Default::default()),
            Err(e) => Err(e),
        }
    }

    pub fn save(&self, layout: Layout, bindings: Bindings, history: History) -> io::Result<()> {
        if self.temporary.is_some() {
            return Ok(());
        }
        let mut temp = NamedTempFile::new_in(self.paths().data_dir)?;
        serde_json::to_writer(
            &mut temp,
            &Preferences {
                layout,
                bindings,
                history,
            },
        )?;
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
        std::fs::write(
            profile.file(),
            br#"{"sidebar":false,"prefetch":1000,"fontPercent":4}"#,
        )
        .unwrap();
        let mut layout = profile.preferences().unwrap().0;
        assert!(!layout.sidebar);
        assert_eq!(layout.prefetch, 20);
        assert_eq!(layout.font_percent, 80);
        assert!(layout.chinese);
        layout.chinese = false;
        layout.portrait = true;
        layout.sidebar = true;
        layout.resize(Panel::Sidebar, 1200., 310.);
        layout.inspector = false;
        layout.guide = crate::shell::guidance::Guide::Done;
        profile
            .save(layout, Default::default(), Default::default())
            .unwrap();
        let saved = Profile::under(dir.path()).preferences().unwrap().0;
        assert!(
            !std::fs::read_to_string(profile.file())
                .unwrap()
                .contains("\"drag\"")
        );
        assert!(!saved.inspector);
        assert!(!saved.chinese);
        assert!(saved.portrait);
        assert_eq!(saved.guide, crate::shell::guidance::Guide::Done);
        assert_eq!(saved.columns(1200.).left, 310.);
        std::fs::write(profile.file(), b"invalid").unwrap();
        assert!(profile.preferences().is_err());
        assert_eq!(std::fs::read(profile.file()).unwrap(), b"invalid");
    }
}
