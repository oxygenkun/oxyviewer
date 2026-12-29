//! Normal launches share Tauri's Core state. Workspace preferences stay GPUI-specific.
use crate::browsing::history::History;
use crate::{shell::bindings::Bindings, workspace::Layout};
use oxy_core::{AppPaths, settings::DATA_NAMESPACE};
use std::{
    io,
    path::{Path, PathBuf},
};
use tempfile::{NamedTempFile, TempDir};

const DESKTOP_ID: &str = "app.oxyviewer.desktop";

#[derive(serde::Serialize, serde::Deserialize)]
struct Preferences {
    #[serde(flatten)]
    layout: Layout,
    #[serde(default)]
    bindings: Bindings,
    #[serde(default)]
    history: History,
}

pub struct Profile {
    data: PathBuf,
    cache: PathBuf,
    workspace: PathBuf,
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
        Ok(Self::desktop(
            dirs::data_dir().ok_or("No data directory")?,
            dirs::cache_dir().ok_or("No cache directory")?,
            dirs::data_local_dir().ok_or("No local data directory")?,
        ))
    }

    fn desktop(data: PathBuf, cache: PathBuf, local_data: PathBuf) -> Self {
        Self {
            data: data.join(DESKTOP_ID),
            cache: cache.join(DESKTOP_ID),
            workspace: local_data.join("oxyviewer-gpui").join(DATA_NAMESPACE),
            temporary: None,
        }
    }

    pub fn under(dir: &Path) -> Self {
        Self {
            data: dir.join("data"),
            cache: dir.join("cache"),
            workspace: dir.join("data").join(DATA_NAMESPACE),
            temporary: None,
        }
    }

    pub fn paths(&self) -> AppPaths {
        AppPaths::from_roots(self.data.clone(), self.cache.clone())
    }

    fn file(&self) -> PathBuf {
        self.workspace.join("workspace-v1.json")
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
        std::fs::create_dir_all(&self.workspace)?;
        let mut temp = NamedTempFile::new_in(&self.workspace)?;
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
    use oxy_core::{OxyApp, contracts::CacheSettingsUpdate};
    use std::time::Duration;

    #[test]
    fn desktop_reopens_tauri_library_and_cache_with_separate_workspace() {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../../../desktop/src-tauri/tauri.conf.json"))
                .unwrap();
        assert!(config["app"]["appDirectoriesOverride"].is_null());
        let id = config["identifier"].as_str().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("roaming");
        let local = dir.path().join("local");
        let cache = dir.path().join("cache");
        let photos = dir.path().join("photos");
        std::fs::create_dir(&photos).unwrap();
        let photos = photos.canonicalize().unwrap();
        let tauri = AppPaths::from_roots(data.join(id), cache.join(id));
        let profile = Profile::desktop(data, cache, local.clone());
        assert_eq!(profile.paths().data_dir, tauri.data_dir);
        assert_eq!(profile.paths().preview_dir, tauri.preview_dir);
        let settings = {
            let (app, _) = OxyApp::open(tauri).unwrap();
            app.library_service.add_root(&photos).unwrap();
            let settings = app
                .cache
                .update(CacheSettingsUpdate {
                    custom_parent: Some(dir.path().to_owned()),
                    max_size_bytes: 2 * 1024 * 1024 * 1024,
                })
                .unwrap();
            assert!(app.shutdown(Duration::from_secs(3)));
            settings
        };
        let (app, _) = OxyApp::open(profile.paths()).unwrap();
        assert_eq!(app.library_service.roots().unwrap(), [photos]);
        assert_eq!(app.cache.preview_dir(), settings.location);
        assert_eq!(app.cache.max_size_bytes(), settings.max_size_bytes);
        assert!(app.shutdown(Duration::from_secs(3)));

        profile
            .save(Default::default(), Default::default(), Default::default())
            .unwrap();
        assert!(
            local
                .join("oxyviewer-gpui/core-v2/workspace-v1.json")
                .is_file()
        );
        assert!(!profile.paths().data_dir.join("workspace-v1.json").exists());
    }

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
        assert_eq!(layout.density, crate::ui::tokens::Density::Standard);
        layout.density = crate::ui::tokens::Density::Comfortable;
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
        assert_eq!(saved.density, crate::ui::tokens::Density::Comfortable);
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
