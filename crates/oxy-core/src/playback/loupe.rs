//! One explicitly opened local video. The host holds the session and the
//! worker owns the decoder, including its bounded shutdown on cancellation.
use super::{Latest, Playback, VideoAction, VideoAudio, VideoPreferences, VideoState};
use crate::runtime::CoreRuntime;
use oxy_media::video::{Control, OutputTarget, Presentation, Status, Transfer};
use parking_lot::Mutex;
use std::{
    collections::VecDeque,
    io,
    path::PathBuf,
    sync::{Arc, Weak, mpsc},
    time::Duration,
};

pub struct VideoSession {
    pub presentation: Arc<Presentation>,
    runtime: CoreRuntime,
    preferences: VideoPreferences,
    state: Arc<Mutex<Result<SessionState, String>>>,
    wake: mpsc::SyncSender<()>,
}

#[derive(Default)]
struct SessionState {
    video: VideoState,
    generation: u64,
    pending: VecDeque<Control>,
}

impl SessionState {
    fn set_audio(&mut self, audio: VideoAudio) {
        let old = self.video.audio;
        self.video.audio = audio;
        if audio.level != old.level {
            self.enqueue(Control::Volume(audio.level));
        }
        if audio.muted != old.muted {
            self.enqueue(Control::Mute(audio.muted));
        }
    }

    fn queue(&mut self, action: VideoAction) {
        let command = match action {
            VideoAction::Pause(value) => Control::Pause(value),
            VideoAction::Audio(audio) => return self.set_audio(audio),
            VideoAction::Seek(ms) => {
                self.seek(ms);
                Control::Seek {
                    generation: self.generation,
                    ms,
                }
            }
        };
        self.enqueue(command);
    }

    fn enqueue(&mut self, command: Control) {
        // Only unsent targets are replaceable. Each kind occupies at most
        // one slot. A volume drag must never unmute at the old level.
        self.pending
            .retain(|old| std::mem::discriminant(old) != std::mem::discriminant(&command));
        if matches!(command, Control::Volume(_))
            && let Some(index) = self
                .pending
                .iter()
                .position(|c| matches!(c, Control::Mute(false)))
        {
            self.pending.insert(index, command);
        } else {
            self.pending.push_back(command);
        }
    }

    fn flush(
        &mut self,
        commands: &mpsc::SyncSender<Control>,
        latest: &Mutex<Latest>,
    ) -> Result<(), String> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let mut latest = latest.lock();
        while let Some(command) = self.pending.pop_front() {
            match latest.try_send(commands, command) {
                Ok(()) => {}
                Err(mpsc::TrySendError::Full(command)) => {
                    self.pending.push_front(command);
                    break;
                }
                Err(mpsc::TrySendError::Disconnected(_)) => {
                    return Err(latest
                        .error
                        .clone()
                        .unwrap_or_else(|| "Video control unavailable".into()));
                }
            }
        }
        Ok(())
    }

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
    pub fn open(
        runtime: &CoreRuntime,
        preferences: &VideoPreferences,
        path: PathBuf,
    ) -> io::Result<Self> {
        Self::start(runtime, preferences, path, Input::Picked)
    }
    pub fn open_gallery(
        runtime: &CoreRuntime,
        preferences: &VideoPreferences,
        path: PathBuf,
        root: PathBuf,
        bytes: u64,
        modified: u64,
    ) -> io::Result<Self> {
        Self::start(
            runtime,
            preferences,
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
        preferences: &VideoPreferences,
        source: crate::files::FileObservation,
    ) -> io::Result<Self> {
        Self::start(
            runtime,
            preferences,
            source.canonical_path.clone(),
            Input::Observed(source),
        )
    }
    fn start(
        runtime: &CoreRuntime,
        preferences: &VideoPreferences,
        path: PathBuf,
        source: Input,
    ) -> io::Result<Self> {
        let presentation = Arc::new(Presentation::new()?);
        let target = Arc::downgrade(&presentation);
        let mut initial = SessionState {
            video: VideoState {
                name: path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                muted: true,
                ..Default::default()
            },
            ..Default::default()
        };
        initial.set_audio(preferences.current());
        let state = Arc::new(Mutex::new(Ok(initial)));
        let latest = Arc::clone(&state);
        let (wake, rx) = mpsc::sync_channel(1);
        let worker = runtime.clone();
        runtime.spawn_named("loupe-video".into(), move || {
            if let Err(error) = run(&worker, path, source, target, &latest, rx) {
                *latest.lock() = Err(error);
            }
        })?;
        Ok(Self {
            presentation,
            runtime: runtime.clone(),
            preferences: preferences.clone(),
            state,
            wake,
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
        if let VideoAction::Audio(audio) = action
            && !audio.valid()
        {
            return Err("Invalid video volume".into());
        }
        // A pending wake already covers this update. The worker reads the
        // targets under this same lock after receiving it.
        let mut latest = self.state.lock();
        let state = latest.as_mut().map_err(|e| e.clone())?;
        if let Err(mpsc::TrySendError::Disconnected(())) = self.wake.try_send(()) {
            return Err("Video control unavailable".into());
        }
        state.queue(action);
        if let VideoAction::Audio(audio) = action {
            self.preferences.remember(audio, &self.runtime);
        }
        #[cfg(target_os = "macos")]
        if matches!(action, VideoAction::Seek(_)) {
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
    rx: mpsc::Receiver<()>,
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
        if matches!(
            rx.recv_timeout(Duration::from_millis(5)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ) || cancelled()
        {
            break;
        }
        latest
            .lock()
            .as_mut()
            .map_err(|e| e.clone())?
            .flush(&player.commands, &player.latest)?;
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
    fn restored_audio_precedes_unmute_and_survives_late_status() {
        let mut state = SessionState::default();
        let audio = VideoAudio::default().with_volume(27);
        state.set_audio(audio);
        assert!(matches!(
            state.pending.pop_front(),
            Some(Control::Volume(27))
        ));
        assert!(matches!(
            state.pending.pop_front(),
            Some(Control::Mute(false))
        ));
        assert!(state.publish(Status {
            muted: true,
            ..Default::default()
        }));
        assert_eq!(state.video.audio.audible(), 27);
        state.set_audio(audio.with_volume(0));
        assert_eq!(state.video.audio.audible(), 0);
        assert_eq!(state.video.audio.level, 27);
        assert!(matches!(
            state.pending.pop_front(),
            Some(Control::Mute(true))
        ));
        assert!(state.pending.is_empty());
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn volume_follows_new_clips_and_flushes_on_immediate_shutdown() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("audio.json");
        std::fs::write(&path, br#"{"level":101,"muted":false}"#).unwrap();
        let preferences = VideoPreferences::load(path.clone());
        let runtime = CoreRuntime::default();
        let first = VideoSession::open(&runtime, &preferences, "one.mp4".into()).unwrap();
        assert_eq!(first.state().unwrap().audio, VideoAudio::default());
        for level in 1..=35 {
            first
                .control(VideoAction::Audio(VideoAudio::default().with_volume(level)))
                .unwrap();
        }
        drop(first);
        let second = VideoSession::open_gallery(
            &runtime,
            &preferences,
            "two.mov".into(),
            "gallery".into(),
            1,
            2,
        )
        .unwrap();
        let audio = second.state().unwrap().audio;
        assert_eq!(audio.audible(), 35);
        second
            .control(VideoAction::Audio(audio.with_volume(0)))
            .unwrap();
        assert!(
            second
                .control(VideoAction::Audio(VideoAudio {
                    level: 0,
                    muted: false
                }))
                .is_err()
        );
        assert!(runtime.shutdown(Duration::from_secs(2)));
        let restored = VideoPreferences::load(path).current();
        assert!(restored.muted);
        assert_eq!(restored.level, 35);
        let mut state = SessionState::default();
        state.set_audio(restored);
        assert!(matches!(
            state.pending.pop_front(),
            Some(Control::Volume(35))
        ));
        assert!(state.pending.is_empty());
        state.set_audio(restored.with_volume(restored.level));
        assert!(matches!(
            state.pending.pop_front(),
            Some(Control::Mute(false))
        ));
    }

    #[test]
    fn saturated_queues_keep_latest_seek_and_set_volume_before_unmuting() {
        let (wake, rx) = mpsc::sync_channel(1);
        let session = VideoSession {
            presentation: Arc::new(Presentation::new().unwrap()),
            runtime: CoreRuntime::default(),
            preferences: VideoPreferences::default(),
            state: Arc::new(Mutex::new(Ok(SessionState {
                video: VideoState {
                    duration_ms: 20_000,
                    ..Default::default()
                },
                ..Default::default()
            }))),
            wake,
        };
        session
            .control(VideoAction::Audio(VideoAudio::default().with_volume(90)))
            .unwrap();
        for ms in 1..=10_000 {
            session
                .control(VideoAction::Audio(
                    VideoAudio::default().with_volume((ms % 100 + 1) as u8),
                ))
                .unwrap();
            session.control(VideoAction::Seek(ms)).unwrap();
        }
        session.control(VideoAction::Pause(true)).unwrap();
        assert_eq!(rx.try_iter().count(), 1);
        assert_eq!(session.state().unwrap().position_ms, 10_000);

        let (commands, input) = mpsc::sync_channel(1);
        let latest = Mutex::new(Latest::default());
        let mut guard = session.state.lock();
        let state = guard.as_mut().unwrap();
        assert_eq!(state.pending.len(), 4);
        state.flush(&commands, &latest).unwrap();
        assert!(matches!(input.try_recv(), Ok(Control::Volume(1))));
        state.flush(&commands, &latest).unwrap();
        assert_eq!(latest.lock().generation, 0);
        assert!(matches!(input.try_recv(), Ok(Control::Mute(false))));
        state.queue(VideoAction::Seek(12_000));
        assert!(!state.publish(Status {
            generation: 10_000,
            ..Default::default()
        }));
        state.flush(&commands, &latest).unwrap();
        assert!(matches!(input.try_recv(), Ok(Control::Pause(true))));
        state.flush(&commands, &latest).unwrap();
        assert!(matches!(
            input.try_recv(),
            Ok(Control::Seek {
                generation: 10_001,
                ms: 12_000
            })
        ));
        assert_eq!(latest.lock().generation, 10_001);
        assert!(state.pending.is_empty());
        drop(input);
        state.queue(VideoAction::Pause(false));
        assert!(state.flush(&commands, &latest).is_err());
    }

    #[test]
    fn shutdown_rejects_new_video_controllers() {
        let runtime = CoreRuntime::default();
        runtime.stop();
        let result = VideoSession::open(&runtime, &VideoPreferences::default(), "clip.mp4".into());
        assert_eq!(result.err().unwrap().kind(), io::ErrorKind::Interrupted);
        assert_eq!(runtime.active_workers(), 0);
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn shutdown_interrupts_the_wait_for_an_unmounted_stage() {
        let runtime = CoreRuntime::default();
        let session =
            VideoSession::open(&runtime, &VideoPreferences::default(), "clip.mp4".into()).unwrap();
        assert_eq!(runtime.active_workers(), 1);
        assert!(runtime.shutdown(Duration::from_secs(2)));
        assert!(session.control(VideoAction::Pause(false)).is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires a macOS GPU, libmpv and OXY_VIDEO_FIXTURE longer than 2s"]
    fn rapid_controls_during_open_deliver_the_last_target() {
        let runtime = CoreRuntime::default();
        let path = std::env::var_os("OXY_VIDEO_FIXTURE").unwrap();
        let session =
            VideoSession::open(&runtime, &VideoPreferences::default(), path.into()).unwrap();
        session.control(VideoAction::Pause(true)).unwrap();
        for ms in 1..=1500 {
            session
                .control(VideoAction::Audio(
                    VideoAudio::default().with_volume((ms % 100) as u8),
                ))
                .unwrap();
            session.control(VideoAction::Seek(ms)).unwrap();
        }
        let started = std::time::Instant::now();
        loop {
            let state = session.state().unwrap();
            if state.paused && state.position_ms.abs_diff(1500) <= 100 {
                break;
            }
            assert!(started.elapsed() < Duration::from_secs(10), "{state:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(runtime.shutdown(Duration::from_secs(2)));
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires a macOS GPU, libmpv and OXY_VIDEO_FIXTURE"]
    fn shutdown_stops_playback_while_the_host_retains_the_session() {
        let runtime = CoreRuntime::default();
        let path = std::env::var_os("OXY_VIDEO_FIXTURE").unwrap();
        let session =
            VideoSession::open(&runtime, &VideoPreferences::default(), path.into()).unwrap();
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
