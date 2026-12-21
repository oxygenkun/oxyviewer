//! One explicitly opened local video. The host holds the session and the
//! worker owns the helper, including its bounded shutdown on cancellation.
use super::{Playback, VideoAction, VideoState};
use oxy_media::video::{OutputTarget, Presentation, Transfer};
use parking_lot::Mutex;
use std::{
    io,
    path::PathBuf,
    sync::{Arc, Weak, mpsc},
    thread,
    time::Duration,
};

pub struct VideoSession {
    pub presentation: Arc<Presentation>,
    state: Arc<Mutex<Result<VideoState, String>>>,
    actions: mpsc::SyncSender<VideoAction>,
}

enum Input {
    Picked,
    Gallery {
        root: PathBuf,
        bytes: u64,
        modified: u64,
    },
    Observed(crate::files::FileObservation),
}

impl VideoSession {
    pub fn open(path: PathBuf) -> io::Result<Self> {
        Self::start(path, Input::Picked)
    }
    pub fn open_gallery(
        path: PathBuf,
        root: PathBuf,
        bytes: u64,
        modified: u64,
    ) -> io::Result<Self> {
        Self::start(
            path,
            Input::Gallery {
                root,
                bytes,
                modified,
            },
        )
    }
    pub fn open_observed(source: crate::files::FileObservation) -> io::Result<Self> {
        Self::start(source.canonical_path.clone(), Input::Observed(source))
    }
    fn start(path: PathBuf, source: Input) -> io::Result<Self> {
        let presentation = Arc::new(Presentation::new()?);
        let target = Arc::downgrade(&presentation);
        let state = Arc::new(Mutex::new(Ok(VideoState {
            name: path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            muted: true,
            ..Default::default()
        })));
        let latest = state.clone();
        let (actions, rx) = mpsc::sync_channel(16);
        thread::Builder::new()
            .name("loupe-video".into())
            .spawn(move || {
                if let Err(error) = run(path, source, target, &latest, rx) {
                    *latest.lock() = Err(error);
                }
            })?;
        Ok(Self {
            presentation,
            state,
            actions,
        })
    }
    pub fn state(&self) -> Result<VideoState, String> {
        self.state.lock().clone()
    }
    pub fn control(&self, action: VideoAction) -> Result<(), String> {
        self.actions
            .try_send(action)
            .map_err(|_| "Video control unavailable".to_string())
    }
}

fn run(
    path: PathBuf,
    source: Input,
    target: Weak<Presentation>,
    latest: &Mutex<Result<VideoState, String>>,
    rx: mpsc::Receiver<VideoAction>,
) -> Result<(), String> {
    let helper = oxy_media::video::helper_path().map_err(|e| e.to_string())?;
    #[cfg(target_os = "macos")]
    let output = OutputTarget::Surface;
    #[cfg(not(target_os = "macos"))]
    let output = {
        let start = std::time::Instant::now();
        loop {
            let Some(view) = target.upgrade() else {
                return Ok(());
            };
            if let Some(id) = view.window_id()? {
                break OutputTarget::Window(id);
            }
            if start.elapsed() > Duration::from_secs(10) {
                return Err("Video stage unavailable".into());
            }
            drop(view);
            thread::sleep(Duration::from_millis(10));
        }
    };
    let player = match source {
        Input::Observed(source) => Playback::from_source(&helper, &source, output),
        Input::Gallery {
            root,
            bytes,
            modified,
        } => {
            let source = crate::files::checked_video_source(&root, &path, bytes, modified)
                .map_err(|e| e.to_string())?;
            Playback::from_source(&helper, &source, output)
        }
        Input::Picked => Playback::start(&helper, &path, output),
    }
    .map_err(|e| e.to_string())?;
    loop {
        if target.strong_count() == 0 {
            break;
        }
        #[cfg(not(target_os = "macos"))]
        if let Some(view) = target.upgrade() {
            view.window_id()?;
        }
        match rx.recv_timeout(Duration::from_millis(5)) {
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Ok(action) => {
                let accepted = match action {
                    VideoAction::Pause(value) => player.pause(value),
                    VideoAction::Mute(value) => player.mute(value),
                    VideoAction::Volume(value) => player.volume(value),
                    VideoAction::Seek(ms) => {
                        if let Some(_generation) = player.seek(ms) {
                            #[cfg(target_os = "macos")]
                            if let Some(presentation) = target.upgrade() {
                                presentation.seek(_generation);
                            }
                            true
                        } else {
                            false
                        }
                    }
                };
                if !accepted {
                    return Err("Video command queue full".into());
                }
            }
        }
        if let Some(frame) = player.take()? {
            let s = frame.status;
            #[cfg(target_os = "macos")]
            {
                let Some(presentation) = target.upgrade() else {
                    break;
                };
                let surface = frame
                    .surface
                    .as_ref()
                    .ok_or("Missing native video surface")?;
                presentation.present(surface, s);
            }
            if let Ok(state) = latest.lock().as_mut() {
                state.width = s.layout.width;
                state.height = s.layout.height;
                state.hdr = s.transfer != Transfer::Other;
                state.hardware = s.hardware;
                state.position_ms = s.position;
                state.duration_ms = s.duration;
                state.ended = s.ended;
                state.paused = s.paused;
                state.muted = s.muted;
            }
        }
    }
    player.mute(true);
    player.pause(true);
    Ok(())
}
