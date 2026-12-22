//! One explicitly opened local video. The host holds the session and the
//! worker owns the decoder, including its bounded shutdown on cancellation.
use super::{Playback, VideoAction, VideoState};
use crate::runtime::CoreRuntime;
use oxy_media::video::{OutputTarget, Presentation, Status, Transfer};
use parking_lot::Mutex;
use std::{
    io,
    path::PathBuf,
    sync::{Arc, Weak, mpsc},
    time::Duration,
};

pub struct VideoSession {
    pub presentation: Arc<Presentation>,
    runtime: CoreRuntime,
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
    pub fn open(runtime: &CoreRuntime, path: PathBuf) -> io::Result<Self> {
        Self::start(runtime, path, Input::Picked)
    }
    pub fn open_gallery(
        runtime: &CoreRuntime,
        path: PathBuf,
        root: PathBuf,
        bytes: u64,
        modified: u64,
    ) -> io::Result<Self> {
        Self::start(
            runtime,
            path,
            Input::Gallery {
                root,
                bytes,
                modified,
            },
        )
    }
    pub fn open_observed(
        runtime: &CoreRuntime,
        source: crate::files::FileObservation,
    ) -> io::Result<Self> {
        Self::start(
            runtime,
            source.canonical_path.clone(),
            Input::Observed(source),
        )
    }
    fn start(runtime: &CoreRuntime, path: PathBuf, source: Input) -> io::Result<Self> {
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
        let latest = Arc::clone(&state);
        let (actions, rx) = mpsc::sync_channel(16);
        let worker = runtime.clone();
        runtime.spawn_named("loupe-video".into(), move || {
            if let Err(error) = run(&worker, path, source, target, &latest, rx) {
                *latest.lock() = Err(error);
            }
        })?;
        Ok(Self {
            presentation,
            runtime: runtime.clone(),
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
        if self.runtime.is_stopping() {
            return Err("Video session closed".into());
        }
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
    runtime: &CoreRuntime,
    path: PathBuf,
    source: Input,
    target: Weak<Presentation>,
    latest: &Mutex<Result<SessionState, String>>,
    rx: mpsc::Receiver<VideoAction>,
) -> Result<(), String> {
    let cancelled = || runtime.is_stopping() || target.strong_count() == 0;
    if cancelled() {
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    let output = OutputTarget::Surface;
    #[cfg(not(target_os = "macos"))]
    let output = {
        let start = std::time::Instant::now();
        loop {
            let Some(view) = target.upgrade() else {
                return Ok(());
            };
            if let Some(window) = view.window()? {
                break OutputTarget::Window(window);
            }
            if start.elapsed() > Duration::from_secs(10) {
                return Err("Video stage unavailable".into());
            }
            drop(view);
            if runtime.wait_for_stop(Duration::from_millis(10)) {
                return Ok(());
            }
        }
    };
    let source = match source {
        Input::Observed(source) => source,
        Input::Gallery {
            root,
            bytes,
            modified,
        } => crate::files::checked_video_source(&root, &path, bytes, modified)
            .map_err(|e| e.to_string())?,
        Input::Picked => crate::files::video_source(&path).map_err(|e| e.to_string())?,
    };
    if cancelled() {
        return Ok(());
    }
    let player =
        Playback::from_source(&source, output, Some(runtime)).map_err(|e| e.to_string())?;
    while !cancelled() {
        #[cfg(not(target_os = "macos"))]
        if let Some(view) = target.upgrade() {
            view.window()?;
        }
        let action = rx.recv_timeout(Duration::from_millis(5));
        if cancelled() {
            break;
        }
        match action {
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
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shutdown_rejects_new_video_controllers() {
        let runtime = CoreRuntime::default();
        runtime.stop();
        let result = VideoSession::open(&runtime, "clip.mp4".into());
        assert_eq!(result.err().unwrap().kind(), io::ErrorKind::Interrupted);
        assert_eq!(runtime.active_workers(), 0);
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn shutdown_interrupts_the_wait_for_an_unmounted_stage() {
        let runtime = CoreRuntime::default();
        let session = VideoSession::open(&runtime, "clip.mp4".into()).unwrap();
        assert_eq!(runtime.active_workers(), 1);
        assert!(runtime.shutdown(Duration::from_secs(2)));
        assert!(session.control(VideoAction::Pause(false)).is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires a macOS GPU, libmpv and OXY_VIDEO_FIXTURE"]
    fn shutdown_stops_playback_while_the_host_retains_the_session() {
        let runtime = CoreRuntime::default();
        let path = std::env::var_os("OXY_VIDEO_FIXTURE").unwrap();
        let session = VideoSession::open(&runtime, path.into()).unwrap();
        let started = std::time::Instant::now();
        while session.state().unwrap().width == 0 {
            assert!(started.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(runtime.active_workers(), 2);
        assert!(runtime.shutdown(Duration::from_secs(2)));
        assert_eq!(runtime.active_workers(), 0);
        assert!(session.control(VideoAction::Pause(false)).is_err());
    }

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
