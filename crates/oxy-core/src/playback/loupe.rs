//! One explicitly opened local video. The host holds the session and the
//! worker owns the helper, including its bounded shutdown on cancellation.
use super::{Playback, VideoAction, VideoState};
use oxy_media::video::{OutputTarget, Presentation, Status, Transfer};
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
    state: Arc<Mutex<Result<SessionState, String>>>,
    actions: mpsc::SyncSender<VideoAction>,
}

#[derive(Default)]
struct SessionState {
    video: VideoState,
    generation: u64,
}

impl SessionState {
    fn seek(&mut self, ms: u64) {
        self.generation += 1;
        self.video.position_ms = ms.min(self.video.duration_ms);
        self.video.ended = false;
    }

    fn publish(&mut self, s: Status) -> bool {
        if s.generation != self.generation {
            return false;
        }
        let state = &mut self.video;
        state.width = s.layout.width;
        state.height = s.layout.height;
        state.hdr = s.transfer != Transfer::Other;
        state.hardware = s.hardware;
        state.position_ms = s.position;
        state.duration_ms = s.duration;
        state.ended = s.ended;
        state.paused = s.paused;
        state.muted = s.muted;
        true
    }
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
        let state = Arc::new(Mutex::new(Ok(SessionState {
            generation: 0,
            video: VideoState {
                name: path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                muted: true,
                ..Default::default()
            },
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
        self.state
            .lock()
            .as_ref()
            .map(|s| s.video.clone())
            .map_err(Clone::clone)
    }
    pub fn control(&self, action: VideoAction) -> Result<(), String> {
        // Serialize acceptance with frame publication. The worker forwards
        // each accepted seek to Playback in FIFO order, one generation each.
        let mut latest = self.state.lock();
        let state = latest.as_mut().map_err(|e| e.clone())?;
        self.actions
            .try_send(action)
            .map_err(|_| "Video control unavailable".to_string())?;
        if let VideoAction::Seek(ms) = action {
            state.seek(ms);
            #[cfg(target_os = "macos")]
            self.presentation.seek(state.generation);
        }
        Ok(())
    }
}

fn run(
    path: PathBuf,
    source: Input,
    target: Weak<Presentation>,
    latest: &Mutex<Result<SessionState, String>>,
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
                    VideoAction::Seek(ms) => player.seek(ms).is_some(),
                };
                if !accepted {
                    return Err("Video command queue full".into());
                }
            }
        }
        if let Some(frame) = player.take()? {
            let s = frame.status;
            if !latest.lock().as_mut().is_ok_and(|state| state.publish(s)) {
                continue;
            }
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
        }
    }
    player.mute(true);
    player.pause(true);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seek_target_survives_previous_frames_until_matching_playback() {
        let mut state = SessionState::default();
        let ended = Status {
            position: 4980,
            duration: 5000,
            paused: true,
            ended: true,
            ..Default::default()
        };
        assert!(state.publish(ended));
        state.seek(1500);
        state.seek(3200);
        assert!(!state.publish(ended));
        assert!(!state.publish(Status {
            generation: 1,
            position: 1500,
            ..ended
        }));
        assert_eq!(state.video.position_ms, 3200);
        assert!(state.video.paused && !state.video.ended);
        assert!(state.publish(Status {
            generation: 2,
            position: 3210,
            ended: false,
            ..ended
        }));
        assert_eq!(state.video.position_ms, 3210);
    }
}
