//! File-based video transport for native presentation and bounded poster extraction.
//! One process per clip, no resource registry or disk-cache entries.
#[cfg(target_os = "macos")]
pub mod apple;
#[cfg(target_os = "macos")]
pub use apple::Presentation;
#[cfg(not(target_os = "macos"))]
mod embedded;
#[cfg(not(target_os = "macos"))]
pub use embedded::Presentation;
mod extensions;

#[derive(Clone, Copy)]
pub enum OutputTarget {
    Pixels,
    Poster,
    #[cfg(target_os = "macos")]
    Surface,
    #[cfg(not(target_os = "macos"))]
    Window(std::num::NonZeroU32),
}
pub use extensions::{VIDEO_EXTENSIONS, is_video_candidate};
use serde::{Deserialize, Serialize};
use std::{
    io::{self, Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

pub const HEADER_BYTES: usize = 44;
const MAGIC: &[u8; 3] = b"OV2";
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

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Control {
    Pause(bool),
    Mute(bool),
    Volume(u8),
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

impl Status {
    pub fn write_frame(self, mut out: impl Write, pixels: &[u8]) -> io::Result<()> {
        if self.layout.byte_len()? != pixels.len() {
            return Err(invalid());
        }
        self.write_header(&mut out, false)?;
        out.write_all(pixels)?;
        out.flush()
    }
    pub fn write_header(self, mut out: impl Write, native: bool) -> io::Result<()> {
        let size = self.layout.byte_len()?;
        let flags = u8::from(self.paused)
            | (u8::from(self.muted) << 1)
            | (u8::from(self.ended) << 2)
            | (u8::from(self.hardware) << 3)
            | match self.transfer {
                Transfer::Other => 0,
                Transfer::Pq => 16,
                Transfer::Hlg => 32,
            };
        let mut header = [0; HEADER_BYTES];
        header[..3].copy_from_slice(if native { b"OVG" } else { MAGIC });
        header[3] = flags;
        header[4..8].copy_from_slice(&(size as u32).to_le_bytes());
        header[8..16].copy_from_slice(&self.generation.to_le_bytes());
        header[16..24].copy_from_slice(&self.position.to_le_bytes());
        header[24..32].copy_from_slice(&self.duration.to_le_bytes());
        header[32..36].copy_from_slice(&self.layout.width.to_le_bytes());
        header[36..40].copy_from_slice(&self.layout.height.to_le_bytes());
        header[40..44].copy_from_slice(&self.layout.aspect.to_le_bytes());
        out.write_all(&header)?;
        out.flush()
    }
}

impl Packet {
    pub fn read(input: impl Read) -> io::Result<Self> {
        Self::read_from(input, false)
    }
    fn read_from(input: impl Read, native: bool) -> io::Result<Self> {
        Self::read_bounded(input, native, false)
    }
    fn read_bounded(mut input: impl Read, native: bool, poster: bool) -> io::Result<Self> {
        let mut header = [0; HEADER_BYTES];
        input.read_exact(&mut header)?;
        let flags = header[3];
        let size = u32::from_le_bytes(header[4..8].try_into().unwrap()) as usize;
        let layout = Layout {
            width: u32::from_le_bytes(header[32..36].try_into().unwrap()),
            height: u32::from_le_bytes(header[36..40].try_into().unwrap()),
            aspect: f32::from_le_bytes(header[40..44].try_into().unwrap()),
        };
        if &header[..3] != if native { b"OVG" } else { MAGIC }
            || flags >= 48
            || (poster && layout.width.max(layout.height) > crate::delivery::THUMBNAIL_EDGE)
            || size != layout.byte_len()?
        {
            return Err(invalid());
        }
        let status = Status {
            generation: u64::from_le_bytes(header[8..16].try_into().unwrap()),
            position: u64::from_le_bytes(header[16..24].try_into().unwrap()),
            duration: u64::from_le_bytes(header[24..32].try_into().unwrap()),
            paused: flags & 1 != 0,
            muted: flags & 2 != 0,
            ended: flags & 4 != 0,
            hardware: flags & 8 != 0,
            transfer: match flags & 48 {
                16 => Transfer::Pq,
                32 => Transfer::Hlg,
                _ => Transfer::Other,
            },
            layout,
        };
        let mut pixels = vec![0; if native { 0 } else { size }];
        input.read_exact(&mut pixels)?;
        Ok(Self {
            status,
            pixels,
            #[cfg(target_os = "macos")]
            surface: None,
        })
    }
}

/// Own the subprocess independently of either pipe. Closing the window can
/// still stop a wedged decoder or a blocked pipe writer.
pub struct Process(Child);

impl Process {
    pub fn start(
        helper: &Path,
        source: &crate::source::FileObservation,
        commands: mpsc::Receiver<Control>,
        target: OutputTarget,
        mut publish: impl FnMut(io::Result<Packet>) + Send + 'static,
    ) -> io::Result<Self> {
        let mut command = Command::new(helper);
        let poster = matches!(target, OutputTarget::Poster);
        let native = !matches!(target, OutputTarget::Pixels | OutputTarget::Poster);
        command
            .env_remove("OXY_VIDEO_POSTER")
            .env_remove("OXY_VIDEO_WINDOW");
        if poster {
            command.env("OXY_VIDEO_POSTER", "1");
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        command.env_remove("OXY_VIDEO_PORT");
        #[cfg(target_os = "macos")]
        let channel = if native {
            let channel = apple::Channel::new()?;
            command.env("OXY_VIDEO_PORT", channel.name());
            Some(channel)
        } else {
            None
        };
        #[cfg(not(target_os = "macos"))]
        if let OutputTarget::Window(id) = target {
            command.env("OXY_VIDEO_WINDOW", id.to_string());
        }
        let mut process = Self(
            command
                .arg(&source.canonical_path)
                .arg(source.revision_id())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()?,
        );
        #[cfg(target_os = "macos")]
        let pid = process.0.id();
        let mut input = process.0.stdin.take().unwrap();
        let mut output = process.0.stdout.take().unwrap();
        thread::Builder::new()
            .name("video-control".into())
            .spawn(move || {
                for command in commands {
                    if serde_json::to_writer(&mut input, &command).is_err()
                        || input.write_all(b"\n").is_err()
                    {
                        break;
                    }
                }
            })?;
        thread::Builder::new()
            .name("video-reader".into())
            .spawn(move || {
                loop {
                    let packet = Packet::read_bounded(&mut output, native, poster);
                    #[cfg(target_os = "macos")]
                    let packet = packet.and_then(|mut packet| {
                        if let Some(port) = &channel {
                            packet.surface = Some(port.receive(pid, packet.status.layout)?);
                        }
                        Ok(packet)
                    });
                    let failed = packet.is_err();
                    publish(packet);
                    if failed || poster {
                        break;
                    }
                }
            })?;
        Ok(process)
    }
}

pub fn helper_path() -> io::Result<std::path::PathBuf> {
    let exe = std::env::current_exe()?;
    #[cfg(target_os = "macos")]
    if exe
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|name| name == "MacOS")
    {
        let bundled = exe.with_file_name("oxy-video-player");
        if bundled.is_file() {
            return Ok(bundled);
        }
    }
    let helper = exe.with_file_name(format!("oxy-video{}", std::env::consts::EXE_SUFFIX));
    if !helper.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "Missing oxy-video helper",
        ));
    }
    Ok(helper)
}

pub(crate) fn poster(
    helper: &Path,
    source: &crate::source::FileObservation,
    cancelled: impl Fn() -> bool,
) -> Result<Packet, crate::MediaError> {
    if !is_file_path(&source.canonical_path) || !is_video_candidate(&source.canonical_path) {
        return Err(crate::MediaError::InvalidMediaRequest);
    }
    let (commands, input) = mpsc::channel();
    let (tx, rx) = mpsc::sync_channel(1);
    let process = Process::start(helper, source, input, OutputTarget::Poster, move |frame| {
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
    drop(process);
    result
}

impl Drop for Process {
    fn drop(&mut self) {
        let until = Instant::now() + Duration::from_millis(350);
        while Instant::now() < until {
            if matches!(self.0.try_wait(), Ok(Some(_))) {
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn native_status_has_no_pixel_payload_and_posters_are_bounded() {
        let status = Status {
            layout: Layout {
                width: 7680,
                height: 4320,
                aspect: 16. / 9.,
            },
            ..Default::default()
        };
        let mut data = Vec::new();
        status.write_header(&mut data, true).unwrap();
        assert_eq!(data.len(), HEADER_BYTES);
        let packet = Packet::read_bounded(&data[..], true, false).unwrap();
        assert!(packet.pixels.is_empty());
        data[..3].copy_from_slice(MAGIC);
        assert_eq!(
            Packet::read_bounded(&data[..], false, true)
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::InvalidData
        );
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

    #[test]
    fn validates_each_frame_after_a_size_change() {
        let mut out = Vec::new();
        let mut status = Status {
            generation: 12,
            paused: true,
            muted: true,
            hardware: true,
            transfer: Transfer::Pq,
            layout: Layout {
                width: 3,
                height: 2,
                aspect: 16. / 9.,
            },
            ..Default::default()
        };
        status.write_frame(&mut out, &[1; 24]).unwrap();
        status.layout.width = 1;
        status.write_frame(&mut out, &[2; 8]).unwrap();
        let mut input = &out[..];
        assert_eq!(Packet::read(&mut input).unwrap().pixels, [1; 24]);
        assert_eq!(Packet::read(&mut input).unwrap().status, status);
        assert!(status.write_frame(Vec::new(), &[0; 7]).is_err());
        assert!(Packet::read(&out[..HEADER_BYTES + 23]).is_err());
        for (at, value) in [(0, 0), (3, 48), (4, 0), (32, 0), (36, 0)] {
            let mut bad = out.clone();
            bad[at] = value;
            assert!(Packet::read(&bad[..]).is_err());
        }
        out[40..44].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(Packet::read(&out[..]).is_err());
    }
}

#[cfg(test)]
mod runtime_tests;
