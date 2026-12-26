use crate::runtime::CoreRuntime;
use parking_lot::Mutex;
use std::{fs, io, path::PathBuf, sync::Arc, time::Duration};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "contracts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct VideoAudio {
    pub level: u8,
    pub muted: bool,
}

impl Default for VideoAudio {
    fn default() -> Self {
        Self {
            level: 100,
            muted: true,
        }
    }
}

impl VideoAudio {
    pub fn audible(self) -> u8 {
        if self.muted { 0 } else { self.level }
    }

    pub fn with_volume(self, value: u8) -> Self {
        Self {
            level: if value == 0 {
                self.level
            } else {
                value.min(100)
            },
            muted: value == 0,
        }
    }

    pub(super) fn valid(self) -> bool {
        (1..=100).contains(&self.level)
    }
}

#[derive(Default)]
struct State {
    audio: VideoAudio,
    saving: bool,
}

/// Shared by gallery and standalone sessions in one application profile.
#[derive(Clone, Default)]
pub struct VideoPreferences {
    pub luts: super::VideoLuts,
    path: Option<Arc<PathBuf>>,
    state: Arc<Mutex<State>>,
}

impl VideoPreferences {
    pub(crate) fn load(path: PathBuf) -> Self {
        let audio = fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<VideoAudio>(&bytes).ok())
            .filter(|audio| audio.valid())
            .unwrap_or_default();
        Self {
            luts: super::VideoLuts::new(path.with_file_name("video-luts-v1")),
            path: Some(Arc::new(path)),
            state: Arc::new(Mutex::new(State {
                audio,
                saving: false,
            })),
        }
    }

    pub(super) fn current(&self) -> VideoAudio {
        self.state.lock().audio
    }

    pub(super) fn remember(&self, audio: VideoAudio, runtime: &CoreRuntime) {
        let mut state = self.state.lock();
        if state.audio == audio {
            return;
        }
        state.audio = audio;
        let Some(path) = self.path.clone() else {
            return;
        };
        if state.saving {
            return;
        }
        state.saving = true;
        drop(state);
        let shared = Arc::clone(&self.state);
        let worker = runtime.clone();
        // Coalesce slider changes. Shutdown wakes the writer for a final flush.
        if let Err(error) = runtime.spawn_named("video-audio".into(), move || {
            loop {
                worker.wait_for_stop(Duration::from_millis(200));
                let audio = shared.lock().audio;
                if let Err(error) = save(&path, audio) {
                    eprintln!("Could not save video volume: {error}");
                }
                let mut state = shared.lock();
                if state.audio == audio {
                    state.saving = false;
                    break;
                }
            }
        }) {
            self.state.lock().saving = false;
            eprintln!("Could not start video volume writer: {error}");
        }
    }
}

fn save(path: &std::path::Path, audio: VideoAudio) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("Missing profile directory"))?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(&mut file, &audio)?;
    file.persist(path)?;
    Ok(())
}
