//! Local single-file playback. No database, index or photo jobs.
use crate::files;
use oxy_media::video::{Control, OutputTarget, Packet, Process};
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
    fn publish(&mut self, result: io::Result<Packet>) {
        match result {
            Ok(frame) if frame.status.generation == self.generation => {
                self.received += 1;
                self.skipped += usize::from(self.frame.replace(frame).is_some());
            }
            Ok(_) => {}
            Err(error) => self.error = Some(format!("Video helper stopped: {error}")),
        }
    }
}

/// Create before entering the host event loop. Drop after the loop exits.
pub struct Playback {
    commands: mpsc::SyncSender<Control>,
    latest: Arc<Mutex<Latest>>,
    _process: Process,
    started: Instant,
}

impl Playback {
    /// Cargo puts the two standalone example hosts in <profile>/examples.
    pub fn from_example_args() -> io::Result<Self> {
        let clip = std::env::args_os()
            .nth(1)
            .ok_or_else(|| io::Error::other("expected a clip path"))?;
        let program = std::env::current_exe()?;
        let profile = program
            .parent()
            .and_then(Path::parent)
            .ok_or_else(|| io::Error::other("missing profile directory"))?;
        let helper = profile.join(format!("oxy-video{}", std::env::consts::EXE_SUFFIX));
        Self::open(&helper, Path::new(&clip))
    }

    pub fn open(helper: &Path, clip: &Path) -> io::Result<Self> {
        Self::start(helper, clip, OutputTarget::Pixels)
    }
    #[cfg(target_os = "macos")]
    pub fn open_native(helper: &Path, clip: &Path) -> io::Result<Self> {
        Self::start(helper, clip, OutputTarget::Surface)
    }
    fn start(helper: &Path, clip: &Path, target: OutputTarget) -> io::Result<Self> {
        let source = files::video_source(clip)?;
        Self::from_source(helper, &source, target)
    }

    fn from_source(
        helper: &Path,
        source: &files::FileObservation,
        target: OutputTarget,
    ) -> io::Result<Self> {
        let latest = Arc::new(Mutex::new(Latest::default()));
        let state = Arc::clone(&latest);
        let (commands, rx) = mpsc::sync_channel(16);
        let started = Instant::now();
        let process = Process::start(helper, source, rx, target, move |result| {
            state.lock().publish(result);
        })?;
        Ok(Self {
            commands,
            latest,
            _process: process,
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
    pub fn volume(&self, volume: u8) -> bool {
        self.commands
            .try_send(Control::Volume(volume.min(100)))
            .is_ok()
    }

    pub fn seek(&self, ms: u64) -> Option<u64> {
        let mut latest = self.latest.lock();
        let generation = latest.generation + 1;
        self.commands
            .try_send(Control::Seek { generation, ms })
            .ok()?;
        latest.generation = generation;
        latest.frame = None;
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

mod loupe;
pub use loupe::VideoSession;

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "contracts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct VideoState {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub hardware: bool,
    pub hdr: bool,
    pub muted: bool,
    pub paused: bool,
    pub ended: bool,
}

#[derive(Clone, Copy, Debug, serde::Deserialize)]
#[cfg_attr(feature = "contracts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub enum VideoAction {
    Pause(bool),
    Mute(bool),
    Volume(u8),
    Seek(u64),
}
