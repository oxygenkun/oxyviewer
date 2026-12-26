//! One serial reload worker per profile. No file I/O on either host's input path.
use super::{InputConfig, config};
use crate::{events::CoreEvent, runtime::CoreRuntime};
use parking_lot::RwLock;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

#[derive(Clone)]
pub struct InputConfigStore {
    path: PathBuf,
    current: Arc<RwLock<Arc<InputConfig>>>,
}

impl InputConfigStore {
    pub(crate) fn start(data_dir: &Path, runtime: &CoreRuntime) -> Result<Self, String> {
        let path = data_dir.join("input.toml");
        let mut observed = config::read(&path);
        let current = Arc::new(RwLock::new(Arc::new(InputConfig::candidate(
            &path, &observed,
        ))));
        let store = Self {
            path: path.clone(),
            current,
        };
        let target = Arc::clone(&store.current);
        let worker = runtime.clone();
        runtime
            .spawn_named("oxy-input-reload".into(), move || {
                // Compare bounded contents, not mtimes or inodes. Editors can replace
                // the file atomically, or rewrite it within one filesystem tick.
                while !worker.wait_for_stop(Duration::from_millis(500)) {
                    let source = config::read(&path);
                    if source == observed {
                        continue;
                    }
                    // Ignore transient truncation and rename gaps during a save.
                    if worker.wait_for_stop(Duration::from_millis(180)) {
                        break;
                    }
                    if config::read(&path) != source {
                        continue;
                    }
                    observed = source;
                    let mut next = InputConfig::candidate(&path, &observed);
                    let active = Arc::clone(&target.read());
                    if !next.issues.is_empty() {
                        next.bindings.clone_from(&active.bindings);
                    }
                    if next != *active && !worker.is_stopping() {
                        *target.write() = Arc::new(next);
                        let _ = worker.publish(CoreEvent::InputConfigChanged);
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(store)
    }

    /// Called from a blocking worker. The host never supplies a filesystem path.
    pub fn edit(&self) -> Result<(), String> {
        self.edit_with(crate::files::external_apps::open_text_editor)
    }

    fn edit_with(&self, open: impl FnOnce(&Path) -> std::io::Result<()>) -> Result<(), String> {
        crate::files::ensure_text_file(&self.path, include_str!("default.toml"))
            .and_then(|()| open(&self.path))
            .map_err(|error| format!("{}: {error}", self.path.display()))
    }

    pub fn snapshot(&self) -> Arc<InputConfig> {
        Arc::clone(&self.current.read())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::ViewerCommand;

    #[test]
    fn edit_seeds_only_missing_files_and_opens_the_real_profile_path() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("照片 2026");
        std::fs::create_dir(&directory).unwrap();
        let runtime = CoreRuntime::default();
        let config = InputConfigStore::start(&directory, &runtime).unwrap();
        let file = directory.join("input.toml");
        assert!(!file.exists());
        config
            .edit_with(|path| {
                assert_eq!(path, file);
                assert_eq!(std::fs::read_to_string(path)?, include_str!("default.toml"));
                Ok(())
            })
            .unwrap();
        let initial = InputConfig::load(&directory);
        assert!(initial.issues.is_empty() && initial.bindings.is_empty());
        for existing in ["", "[grid]\nx = 'grid.moveLeft'", "[invalid"] {
            std::fs::write(&file, existing).unwrap();
            config
                .edit_with(|path| {
                    assert_eq!(std::fs::read_to_string(path)?, existing);
                    Ok(())
                })
                .unwrap();
        }
        let error = config
            .edit_with(|_| Err(std::io::Error::other("launch failed")))
            .unwrap_err();
        assert!(error.contains("launch failed") && error.contains("input.toml"));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "[invalid");
        assert!(runtime.shutdown(Duration::from_secs(1)));
    }

    #[test]
    fn a_directory_in_place_of_the_config_never_launches_an_editor() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("input.toml")).unwrap();
        let runtime = CoreRuntime::default();
        let config = InputConfigStore::start(root.path(), &runtime).unwrap();
        let error = config
            .edit_with(|_| panic!("unexpected launch"))
            .unwrap_err();
        assert!(error.contains("regular file"));
        assert!(runtime.shutdown(Duration::from_secs(1)));
    }

    #[test]
    fn all_commented_template_bindings_can_be_enabled_together() {
        let enabled = include_str!("default.toml")
            .lines()
            .map(|line| {
                line.strip_prefix("# ")
                    .filter(|line| line.contains(" = "))
                    .unwrap_or(line)
            })
            .collect::<Vec<_>>()
            .join("\n");
        let config = InputConfig::candidate(Path::new("input.toml"), &Ok(Some(enabled)));
        assert!(config.issues.is_empty(), "{:?}", config.issues);
        // The 21 default bindings and six examples (including an unbound wheel).
        assert_eq!(config.bindings.len(), 27);
        assert!(config.bindings.iter().any(|b| b.input.key == "v"
            && b.commands
                == [
                    ViewerCommand::Rating5,
                    ViewerCommand::Accept,
                    ViewerCommand::Next
                ]));
    }

    #[test]
    fn reload_is_atomic_recovers_and_handles_removal() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("input.toml");
        let (runtime, events) = CoreRuntime::channel();
        let config = InputConfigStore::start(root.path(), &runtime).unwrap();
        let changed = || {
            assert!(matches!(
                events.recv_timeout(Duration::from_secs(5)),
                Ok(CoreEvent::InputConfigChanged)
            ));
            config.snapshot()
        };
        assert!(config.snapshot().bindings.is_empty());
        std::fs::write(&path, "[grid]\na = 'grid.moveLeft'").unwrap();
        let first = changed();
        assert_eq!(first.bindings[0].commands, [ViewerCommand::Left]);
        std::fs::write(
            &path,
            "[grid]\na = 'grid.moveRight'\nb = [\n  'ui.toggleInspector',\n  'typo'\n]",
        )
        .unwrap();
        let invalid = changed();
        assert_eq!(invalid.bindings, first.bindings);
        assert!(
            invalid.issues[0].starts_with("input.toml:5:3:"),
            "{:?}",
            invalid.issues
        );
        std::fs::write(&path, "[loupe]\na = ]").unwrap();
        let syntax = changed();
        assert_eq!(syntax.bindings, first.bindings);
        assert!(
            syntax.issues[0].starts_with("input.toml:2:5:"),
            "{:?}",
            syntax.issues
        );
        let replacement = root.path().join("new.toml");
        std::fs::write(&replacement, "[grid]\na = 'grid.moveRight'").unwrap();
        std::fs::rename(replacement, &path).unwrap();
        let recovered = changed();
        assert!(recovered.issues.is_empty());
        assert_eq!(recovered.bindings[0].commands, [ViewerCommand::Right]);
        std::fs::remove_file(&path).unwrap();
        let removed = changed();
        assert!(removed.issues.is_empty() && removed.bindings.is_empty());
        assert!(runtime.shutdown(Duration::from_secs(1)));
    }

    #[test]
    fn startup_does_not_apply_a_valid_subset_and_reports_the_bad_array_item() {
        let root = tempfile::tempdir().unwrap();
        let text =
            "[actions]\n'精选' = ['marking.accept', 'marking.reject']\n[grid]\nb = 'grid.moveUp'";
        std::fs::write(root.path().join("input.toml"), text).unwrap();
        let config = InputConfig::load(root.path());
        assert!(config.bindings.is_empty());
        assert!(
            config.issues[0].starts_with("input.toml:2:27:"),
            "{:?}",
            config.issues
        );
    }
}
