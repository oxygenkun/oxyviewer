//! In-process video playback and bounded poster extraction.
#[cfg(target_os = "macos")]
pub mod apple;
#[cfg(target_os = "macos")]
mod gpu;
#[cfg(target_os = "linux")]
#[path = "video/egl.rs"]
mod gpu;
#[cfg(windows)]
#[path = "video/d3d11.rs"]
mod gpu;
mod input;
mod lut;
pub use lut::{Cube3d, LutRequest, MAX_CUBE_BYTES};
mod mpv;
mod player;
mod render;
#[cfg(target_os = "macos")]
pub use apple::Presentation;
#[cfg(not(target_os = "macos"))]
mod embedded;
#[cfg(not(target_os = "macos"))]
pub use embedded::{Presentation, Window};
mod extensions;

#[derive(Clone)]
pub enum OutputTarget {
    Pixels,
    Poster,
    #[cfg(target_os = "macos")]
    Surface,
    #[cfg(not(target_os = "macos"))]
    Window(Window),
}
pub use extensions::{VIDEO_EXTENSIONS, is_video_candidate};
use std::{
    io,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

/// The opaque host toolbar is measured relative to the top left of the stage.
/// It changes only the native clip, never the movie's layout or aspect ratio.
pub const VIDEO_CONTROL_RADIUS: f64 = 12.;

/// Packaging probe using the same private loader and player options as thumbnails.
pub fn check_runtime() -> io::Result<()> {
    player::check_runtime()
}

fn control_region(stage: [f64; 4], controls: Option<[f64; 4]>) -> Option<[f64; 4]> {
    let [x, y, w, h] = controls?;
    (x >= 0. && y >= 0. && w > 0. && h > 0. && x + w <= stage[2] && y + h <= stage[3])
        .then_some([x, y, w, h])
}

const MAX_FRAME_BYTES: usize = 256 * 1024 * 1024;
const MAX_EDGE: u32 = 16384;

/// Accept filesystem inputs, including Windows shares selected in the viewer.
/// The decoder only receives the opened file through the private stream callback.
pub fn is_file_path(path: &Path) -> bool {
    let text = path.as_os_str().to_string_lossy();
    if text.contains("://") || text.starts_with("//") {
        return false;
    }
    #[cfg(windows)]
    if let Some(std::path::Component::Prefix(prefix)) = path.components().next() {
        use std::path::Prefix;
        return match prefix.kind() {
            Prefix::Disk(_) | Prefix::VerbatimDisk(_) => true,
            Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
                !server.is_empty()
                    && !share.is_empty()
                    && path.file_name().is_some()
                    && server != "."
                    && server != "?"
                    && !share.eq_ignore_ascii_case("pipe")
                    && !share.eq_ignore_ascii_case("mailslot")
                    && !text.contains(':')
            }
            _ => false,
        };
    }
    !text.starts_with(r"\\")
}

#[derive(Debug)]
pub enum Control {
    SetLut(LutRequest),
    Pause(bool),
    Mute(bool),
    Volume(u8),
    Speed(f64),
    Seek { generation: u64, ms: u64 },
}

/// Physical raster after orientation. Anamorphic pixels are corrected only
/// when the host lays out the final image, never by shrinking this raster.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Layout {
    pub width: u32,
    pub height: u32,
    pub aspect: f32,
}

impl Layout {
    pub fn byte_len(self) -> io::Result<usize> {
        if !(1..=MAX_EDGE).contains(&self.width)
            || !(1..=MAX_EDGE).contains(&self.height)
            || !self.aspect.is_finite()
            || self.aspect <= 0.
        {
            return Err(invalid());
        }
        (self.width as usize)
            .checked_mul(self.height as usize)
            .and_then(|pixels| pixels.checked_mul(4))
            .filter(|&len| len <= MAX_FRAME_BYTES)
            .ok_or_else(invalid)
    }
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid or unsupported native video frame",
    )
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Transfer {
    #[default]
    Other,
    Pq,
    Hlg,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Status {
    pub lut_revision: u64,
    pub lut_failed: bool,
    pub generation: u64,
    pub position: u64,
    pub duration: u64,
    pub paused: bool,
    pub muted: bool,
    pub ended: bool,
    pub hardware: bool,
    pub transfer: Transfer,
    pub layout: Layout,
}

pub struct Packet {
    pub status: Status,
    pub pixels: Vec<u8>,
    #[cfg(target_os = "macos")]
    pub surface: Option<apple::Surface>,
}

/// The owning worker stops accepting commands on cancellation. Never free a
/// context underneath native code, even when a network file read stalls.
pub struct Decoder {
    cancel: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Decoder {
    pub fn start(
        source: &crate::source::FileObservation,
        commands: mpsc::Receiver<Control>,
        target: OutputTarget,
        mut publish: impl FnMut(io::Result<Packet>) + Send + 'static,
    ) -> io::Result<Self> {
        let source = source.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&cancel);
        let worker = thread::Builder::new()
            .name("libmpv".into())
            .spawn(move || {
                if let Err(error) = player::play(&source, commands, target, &stopped, &mut publish)
                    && !stopped.load(Ordering::Acquire)
                {
                    publish(Err(io::Error::other(error.to_string())));
                }
            })?;
        Ok(Self {
            cancel,
            worker: Some(worker),
        })
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        let worker = self.worker.take().unwrap();
        let until = Instant::now() + Duration::from_millis(350);
        while !worker.is_finished() {
            if Instant::now() >= until {
                eprintln!("Video shutdown timed out. Native worker still owns its resources.");
                return;
            }
            thread::sleep(Duration::from_millis(2));
        }
        let _ = worker.join();
    }
}

pub(crate) fn poster(
    source: &crate::source::FileObservation,
    priority: crate::decode_control::DecodePriority,
    cancelled: impl Fn() -> bool,
) -> Result<Packet, crate::MediaError> {
    if !is_file_path(&source.canonical_path) || !is_video_candidate(&source.canonical_path) {
        return Err(crate::MediaError::InvalidMediaRequest);
    }
    let permit = crate::decode_control::acquire_poster(priority, &cancelled)?;
    let (commands, input) = mpsc::channel();
    let (tx, rx) = mpsc::sync_channel(1);
    let decoder = Decoder::start(source, input, OutputTarget::Poster, move |frame| {
        // A stalled native read can outlive the caller's shutdown deadline.
        // Hold its capacity until the worker actually releases the decoder.
        let _keep_alive = &permit;
        let _ = tx.try_send(frame);
    })?;
    let start = Instant::now();
    let result = loop {
        if cancelled() {
            break Err(crate::MediaError::Cancelled);
        }
        match rx.recv_timeout(Duration::from_millis(15)) {
            Ok(frame) => break frame.map_err(Into::into),
            Err(mpsc::RecvTimeoutError::Timeout) if start.elapsed() < Duration::from_secs(8) => {}
            Err(_) => break Err(crate::MediaError::NativeDecoderUnavailable),
        }
    };
    drop(commands);
    drop(decoder);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls_must_fit_the_stage_in_local_coordinates() {
        let stage = [90., 35., 720., 400.];
        let bar = [12., 310., 696., 78.];
        assert_eq!(control_region(stage, Some(bar)), Some(bar));
        assert_eq!(control_region(stage, None), None);
        assert_eq!(control_region([0.; 4], Some(bar)), None);
        assert_eq!(control_region(stage, Some([0., 0., f64::NAN, 24.])), None);
        assert_eq!(control_region(stage, Some([40., 350., 696., 78.])), None);
    }

    #[cfg(windows)]
    #[test]
    fn video_accepts_windows_disk_and_share_files_but_not_urls_or_devices() {
        for path in [
            r"C:\clips\01.mp4",
            r"\\?\C:\clips\01.mp4",
            r"\\nas.local\photo\现场 clip\01 奇跡.mp4",
            r"\\?\UNC\nas.local\photo\现场 clip\01 奇跡.mp4",
        ] {
            assert!(is_file_path(Path::new(path)), "{path}");
        }
        for path in [
            "https://host/video.mp4",
            "smb://nas/share/video.mp4",
            "file://nas/share/video.mp4",
            "//nas/share/video.mp4",
            r"\\nas\share.mp4",
            r"\\?\UNC\nas\share.mp4",
            r"\\.\pipe\video.mp4",
            r"\\?\GLOBALROOT\Device\video.mp4",
            r"\\nas\PIPE\video.mp4",
            r"\\?\UNC\nas\mailslot\video.mp4",
            r"\\nas\share\file:stream.mp4",
        ] {
            assert!(!is_file_path(Path::new(path)), "{path}");
        }
    }

    #[test]
    fn native_geometry_validated_before_allocating() {
        let mut layout = Layout {
            width: 7680,
            height: 4320,
            aspect: 16. / 9.,
        };
        assert_eq!(layout.byte_len().unwrap(), 132710400);
        for (w, h) in [(0, 1), (1, 0), (u32::MAX, 1), (16384, 16384)] {
            layout.width = w;
            layout.height = h;
            assert!(layout.byte_len().is_err());
        }
    }
}

#[cfg(test)]
mod runtime_tests;
