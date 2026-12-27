//! Local single-file playback. No database, index or photo jobs.
use crate::{files, runtime::CoreRuntime};
use oxy_media::video::{Control, Decoder, OutputTarget, Packet};
use parking_lot::Mutex;
use std::{
    io,
    path::Path,
    sync::{Arc, mpsc},
    time::Instant,
};

#[derive(Default)]
struct Latest {
    generation: u64,
    frame: Option<Packet>,
    error: Option<String>,
    received: usize,
    skipped: usize,
}

impl Latest {
    // Serialize seek admission with frame publication. A coalesced seek
    // can jump directly to a later generation, but a full queue changes none.
    fn try_send(
        &mut self,
        commands: &mpsc::SyncSender<Control>,
        command: Control,
    ) -> Result<(), mpsc::TrySendError<Control>> {
        if let Control::Seek { generation, .. } = command {
            commands.try_send(command)?;
            self.generation = generation;
            self.frame = None;
            Ok(())
        } else {
            commands.try_send(command)
        }
    }

    fn publisher(
        latest: Arc<Mutex<Self>>,
        runtime: Option<&CoreRuntime>,
    ) -> io::Result<impl FnMut(io::Result<Packet>) + Send + use<>> {
        let native = runtime.map(CoreRuntime::track_native_work).transpose()?;
        Ok(move |result| {
            // The decoder owns this callback until libmpv and the renderer
            // unwind, including when Decoder::drop reaches its timeout.
            let _keep_alive = &native;
            latest.lock().publish(result);
        })
    }

    fn publish(&mut self, result: io::Result<Packet>) {
        match result {
            Ok(frame) if frame.status.generation == self.generation => {
                self.received += 1;
                self.skipped += usize::from(self.frame.replace(frame).is_some());
            }
            Ok(_) => {}
            Err(error) => self.error = Some(format!("Video playback stopped: {error}")),
        }
    }
}

/// Create before entering the host event loop. Drop after the loop exits.
pub struct Playback {
    commands: mpsc::SyncSender<Control>,
    latest: Arc<Mutex<Latest>>,
    _decoder: Decoder,
    started: Instant,
}

impl Playback {
    pub fn from_example_args() -> io::Result<Self> {
        let clip = std::env::args_os()
            .nth(1)
            .ok_or_else(|| io::Error::other("expected a clip path"))?;
        Self::open(Path::new(&clip))
    }

    pub fn open(clip: &Path) -> io::Result<Self> {
        Self::start(clip, OutputTarget::Pixels)
    }
    #[cfg(target_os = "macos")]
    pub fn open_native(clip: &Path) -> io::Result<Self> {
        Self::start(clip, OutputTarget::Surface)
    }
    fn start(clip: &Path, target: OutputTarget) -> io::Result<Self> {
        let source = files::video_source(clip)?;
        Self::from_source(&source, target, None)
    }

    fn from_source(
        source: &files::FileObservation,
        target: OutputTarget,
        runtime: Option<&CoreRuntime>,
    ) -> io::Result<Self> {
        let latest = Arc::new(Mutex::new(Latest::default()));
        let publish = Latest::publisher(Arc::clone(&latest), runtime)?;
        let (commands, rx) = mpsc::sync_channel(16);
        let started = Instant::now();
        let decoder = Decoder::start(source, rx, target, publish)?;
        Ok(Self {
            commands,
            latest,
            _decoder: decoder,
            started,
        })
    }

    pub fn take(&self) -> Result<Option<Packet>, String> {
        let mut latest = self.latest.lock();
        if let Some(error) = &latest.error {
            return Err(error.clone());
        }
        Ok(latest.frame.take())
    }

    pub fn pause(&self, paused: bool) -> bool {
        self.commands.try_send(Control::Pause(paused)).is_ok()
    }
    pub fn mute(&self, muted: bool) -> bool {
        self.commands.try_send(Control::Mute(muted)).is_ok()
    }
    pub fn speed(&self, speed: VideoSpeed) -> bool {
        self.commands
            .try_send(Control::Speed(speed.multiplier()))
            .is_ok()
    }
    pub fn volume(&self, volume: u8) -> bool {
        self.commands
            .try_send(Control::Volume(volume.min(100)))
            .is_ok()
    }

    pub fn seek(&self, ms: u64) -> Option<u64> {
        let mut latest = self.latest.lock();
        let generation = latest.generation + 1;
        latest
            .try_send(&self.commands, Control::Seek { generation, ms })
            .ok()?;
        Some(generation)
    }

    pub fn elapsed_ms(&self) -> u128 {
        self.started.elapsed().as_millis()
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        let state = self.latest.lock();
        eprintln!(
            "video probe: {} ms, {} received, {} replaced before consumption",
            self.elapsed_ms(),
            state.received,
            state.skipped
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxy_media::video::Status;

    #[test]
    fn shutdown_waits_for_decoder_callback_even_after_controller_exit() {
        let runtime = CoreRuntime::default();
        let latest = Arc::new(Mutex::new(Latest::default()));
        let callback = Latest::publisher(Arc::clone(&latest), Some(&runtime)).unwrap();
        assert!(!runtime.shutdown(std::time::Duration::ZERO));
        assert!(Latest::publisher(latest, Some(&runtime)).is_err());
        drop(callback);
        assert!(runtime.shutdown(std::time::Duration::ZERO));
    }

    #[test]
    fn old_frames_cannot_replace_a_seek_result() {
        let mut latest = Latest {
            generation: 2,
            ..Default::default()
        };
        for (generation, position) in [(1, 100), (2, 500), (2, 550), (1, 120)] {
            latest.publish(Ok(Packet {
                status: Status {
                    generation,
                    position,
                    ..Default::default()
                },
                pixels: vec![],
                #[cfg(target_os = "macos")]
                surface: None,
            }));
        }
        assert_eq!(latest.frame.unwrap().status.position, 550);
        assert_eq!((latest.received, latest.skipped), (2, 1));
    }
}

mod luts;
pub use luts::{VideoLut, VideoLutIssue, VideoLutState, VideoLuts};
mod audio;
pub use audio::{VideoAudio, VideoPreferences};
mod loupe;
pub use loupe::VideoSession;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "contracts", derive(ts_rs::TS))]
#[repr(u8)]
pub enum VideoSpeed {
    #[serde(rename = "0.3")]
    X03 = 3,
    #[serde(rename = "0.5")]
    X05 = 5,
    #[serde(rename = "0.7")]
    X07 = 7,
    #[default]
    #[serde(rename = "1")]
    Normal = 10,
    #[serde(rename = "1.5")]
    X15 = 15,
    #[serde(rename = "2")]
    X2 = 20,
    #[serde(rename = "4")]
    X4 = 40,
}

impl VideoSpeed {
    pub const ALL: [Self; 7] = [
        Self::X03,
        Self::X05,
        Self::X07,
        Self::Normal,
        Self::X15,
        Self::X2,
        Self::X4,
    ];

    pub fn multiplier(self) -> f64 {
        f64::from(self as u8) / 10.
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "contracts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct VideoState {
    pub lut: VideoLutState,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub hardware: bool,
    pub hdr: bool,
    /// Requested audio survives late decoder reports and includes the unmute level.
    pub audio: VideoAudio,
    pub speed: VideoSpeed,
    /// Actual decoder status, which may lag behind the controls.
    pub muted: bool,
    pub paused: bool,
    pub ended: bool,
}

#[derive(Clone, Debug, serde::Deserialize)]
#[cfg_attr(feature = "contracts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub enum VideoAction {
    SetLut(Option<String>),
    Pause(bool),
    Audio(VideoAudio),
    Speed(VideoSpeed),
    Seek(u64),
}
