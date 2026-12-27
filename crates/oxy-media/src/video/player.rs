//! Each clip owns one libmpv core, a command loop and, for the render API,
//! one scoped thread owning its context. No calls run on the host UI thread.
use super::{
    Control, Layout, OutputTarget, Packet, Status, Transfer, input,
    mpv::{Event, Mpv},
    render,
};
use std::{
    error::Error,
    ffi::CStr,
    io,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
type Publish<'a> = dyn FnMut(io::Result<Packet>) + Send + 'a;

fn player(file: Option<input::Stream>, target: &OutputTarget) -> Result<Mpv> {
    let native = !matches!(target, OutputTarget::Poster | OutputTarget::Pixels);
    let init = Mpv::new(file)?;
    init.set_option("hwdec-software-fallback", "yes")?;
    // One clip per core. Never drain the next clip's worth of buffered
    // audio on stop (notably AVFoundation when the demuxer is at EOF).
    init.set_option("gapless-audio", "no")?;
    // Muting alone still waits for the first audio packet. On camera MP4s
    // that can mean reading a full second of 4K video from a share first.
    init.set_option("audio", "no")?;
    init.set_option("demuxer-readahead-secs", "0.15")?;
    if matches!(target, OutputTarget::Poster) {
        init.set_option("pause", "yes")?;
        init.set_option("demuxer-max-bytes", "8MiB")?;
    }
    let window = !cfg!(target_os = "macos") && native;
    if native {
        for (name, value) in [
            ("target-prim", "bt.709"),
            ("target-trc", "srgb"),
            ("target-peak", "auto"),
            ("tone-mapping", "bt.2390"),
            ("hdr-compute-peak", "no"),
            ("dither-depth", "8"),
        ] {
            init.set_option(name, value)
                .inspect_err(|_| eprintln!("unsupported mpv option {name}"))?;
        }
    }
    for (name, value) in [
        ("config", "no"),
        ("input-default-bindings", "no"),
        ("osd-level", "0"),
        ("access-references", "no"),
        ("ordered-chapters", "no"),
        ("autoload-files", "no"),
        ("load-unsafe-playlists", "no"),
        // Probe the container from the custom byte stream. Keep mpv's
        // playlist/EDL handlers out and deny all nested AVIO protocols.
        ("demuxer", "lavf"),
        (
            "demuxer-lavf-o",
            "protocol_whitelist=oxy-none,enable_drefs=0,use_absolute_path=0",
        ),
        ("audio-display", "no"),
        ("sid", "no"),
        ("vo", "libmpv"),
        ("hwdec", if native { "auto" } else { "auto-copy" }),
        ("keepaspect", if window { "yes" } else { "no" }),
        // The SW renderer crops against the unrotated source. Apply the
        // decoder orientation ourselves after rendering its full raster.
        ("video-rotate", if native { "0" } else { "no" }),
        ("keep-open", "yes"),
        ("hr-seek", "yes"),
        ("mute", "yes"),
    ] {
        init.set_option(name, value)
            .inspect_err(|_| eprintln!("unsupported mpv option {name}"))?;
    }

    init.initialize()?;
    let config = init.string(c"mpv-configuration").unwrap_or_default();
    // The corresponding script options do not exist in this build.
    // Built-in scripts can run even when user configuration is disabled.
    let has = |flag: &str| config.split_ascii_whitespace().any(|arg| arg == flag);
    if !has("-Dgpl=false") || !has("-Dlua=disabled") {
        return Err("Expected an LGPL build of libmpv without Lua".into());
    }
    input::register(&init)?;
    Ok(init)
}

/// Initialize the installed libraries without opening a file, UI or database.
pub(super) fn check_runtime() -> io::Result<()> {
    player(None, &OutputTarget::Poster)
        .map(drop)
        .map_err(|e| io::Error::other(e.to_string()))
}

#[derive(Default)]
struct Output {
    status: Option<(Status, i64)>,
    redraw: bool,
    lut: Option<super::LutRequest>,
    stop: bool,
    failed: bool,
}

pub(super) fn play(
    source: &crate::source::FileObservation,
    commands: mpsc::Receiver<Control>,
    target: OutputTarget,
    cancelled: &Arc<AtomicBool>,
    publish: &mut Publish<'_>,
) -> Result<()> {
    let path = &source.canonical_path;
    if !path.is_absolute() || !super::is_file_path(path) || !path.is_file() {
        return Err("expected an absolute regular file".into());
    }
    let (file, opened) = crate::source::open_observed(path)?;
    if !file.metadata()?.is_file() || opened.revision_id() != source.revision_id() {
        return Err("source changed before playback".into());
    }
    if cancelled.load(Ordering::Acquire) {
        return Ok(());
    }
    let stream = input::Stream {
        file,
        size: opened.size_bytes,
        cancelled: Arc::clone(cancelled),
    };
    let mpv = player(Some(stream), &target)?;
    let session = Session {
        mpv: &mpv,
        commands,
        cancelled,
        output: Mutex::default(),
        poster: matches!(target, OutputTarget::Poster),
        opening_timeout: opening_timeout(path),
    };
    thread::scope(|scope| -> Result<()> {
        let (ready, started) = mpsc::channel();
        let output = &session.output;
        let handle = scope.spawn(|| {
            let result = draw(&mpv, output, ready, target, publish);
            if result.is_err() {
                output.lock().unwrap().failed = true;
            }
            result
        });
        let result = match started.recv() {
            Ok(signal) => {
                let result = session.run(&signal);
                output.lock().unwrap().stop = true;
                let _ = signal.try_send(());
                result
            }
            Err(_) => Err("render thread did not start".into()),
        };
        handle.join().map_err(|_| "render thread failed")??;
        result
    })
}

fn draw(
    player: &Mpv,
    output: &Mutex<Output>,
    ready: mpsc::Sender<mpsc::SyncSender<()>>,
    target: OutputTarget,
    publish: &mut Publish<'_>,
) -> std::result::Result<(), String> {
    // Coalesce wakes independently of the thread park token, which can
    // also be consumed by blocking channel operations in this loop.
    let (signal, wake) = mpsc::sync_channel(1);
    let mut renderer = render::Renderer::new(player, signal.clone(), &target)?;
    ready.send(signal.clone()).map_err(|e| e.to_string())?;
    let mut poster_sent = false;
    let mut lut = super::lut::Binding::default();
    loop {
        #[cfg(not(target_os = "macos"))]
        let resized = if let Some(gpu) = &mut renderer.gpu {
            let _ = wake.recv_timeout(Duration::from_millis(40));
            gpu.resized()?
        } else {
            wake.recv().map_err(|e| e.to_string())?;
            false
        };
        #[cfg(target_os = "macos")]
        let resized = {
            wake.recv().map_err(|e| e.to_string())?;
            false
        };
        let changed = renderer.changed();
        let (status, redraw, request) = {
            let mut next = output.lock().unwrap();
            if next.stop {
                return Ok(());
            }
            let request = if next.status.is_some() {
                next.lut.take()
            } else {
                None
            };
            (next.status, std::mem::take(&mut next.redraw), request)
        };
        if !changed && !redraw && !resized && request.is_none() {
            continue;
        }
        // Keep consuming libmpv updates while opening/seeking, but publish
        // only after playback has restarted with the requested timeline.
        if poster_sent {
            renderer.skip();
            continue;
        }
        if let Some((mut status, rotation)) = status {
            let ctx = renderer.ctx;
            lut.prepare(player.api, ctx, request);
            #[cfg(target_os = "macos")]
            let (layout, generation) = (status.layout, status.generation);
            let mut accept = || {
                if lut.accept(player.api, ctx, &mut status) {
                    return true;
                }
                output.lock().unwrap().redraw = true;
                let _ = signal.try_send(());
                false
            };
            #[cfg(target_os = "macos")]
            if let Some(gpu) = &mut renderer.gpu {
                let Some(surface) = gpu.render(player.api, renderer.ctx, layout, || {
                    let next = output.lock().unwrap();
                    next.stop
                        || next
                            .status
                            .is_none_or(|(s, _)| s.generation != generation || s.layout != layout)
                })?
                else {
                    renderer.skip();
                    continue;
                };
                if !accept() {
                    continue;
                }
                publish(Ok(Packet {
                    status,
                    pixels: Vec::new(),
                    surface: Some(surface),
                }));
                continue;
            }
            #[cfg(not(target_os = "macos"))]
            if let Some(gpu) = &mut renderer.gpu {
                if !gpu.render(player.api, renderer.ctx, &mut accept)? {
                    continue;
                }
                publish(Ok(Packet {
                    status,
                    pixels: Vec::new(),
                }));
                continue;
            }
            let mut pixels = Vec::new();
            let start = renderer.frame(status.layout, rotation, &mut pixels)?;
            if start != 0 {
                pixels.copy_within(start.., 0);
                pixels.truncate(pixels.len() - start);
            }
            poster_sent = matches!(target, OutputTarget::Poster);
            publish(Ok(Packet {
                status,
                pixels,
                #[cfg(target_os = "macos")]
                surface: None,
            }));
        } else {
            renderer.skip();
        }
    }
}

fn millis(mpv: &Mpv, key: &CStr) -> u64 {
    (mpv.number(key).unwrap_or_default() * 1000.).round() as u64
}

fn configure_video(mpv: &Mpv, status: &mut Status, poster: bool) -> Result<i64> {
    let width = u32::try_from(mpv.integer(c"video-out-params/w")?)?;
    let height = u32::try_from(mpv.integer(c"video-out-params/h")?)?;
    let par = mpv.number(c"video-out-params/par").unwrap_or(1.);
    let rotation = mpv
        .integer(c"video-dec-params/rotate")
        .unwrap_or(0)
        .rem_euclid(360);
    let aspect = (width as f64 * par / height as f64) as f32;
    status.layout = match rotation {
        0 | 180 => Layout {
            width,
            height,
            aspect,
        },
        90 | 270 => Layout {
            width: height,
            height: width,
            aspect: aspect.recip(),
        },
        _ => return Err("unsupported rotation".into()),
    };
    status.layout.byte_len()?;
    if poster {
        let aspect = status.layout.aspect;
        let edge = status.layout.width.max(status.layout.height).min(512);
        if aspect >= 1. {
            status.layout.width = edge;
            status.layout.height = (edge as f32 / aspect).round().max(1.) as u32;
        } else {
            status.layout.height = edge;
            status.layout.width = (edge as f32 * aspect).round().max(1.) as u32;
        }
    }
    status.transfer = match mpv.string(c"video-params/gamma").as_deref() {
        Some("pq") => Transfer::Pq,
        Some("hlg") => Transfer::Hlg,
        _ => Transfer::Other,
    };
    let hw = mpv.string(c"hwdec-current").unwrap_or_default();
    status.hardware = !hw.is_empty() && hw != "no";
    Ok(rotation)
}

// libmpv does not tag restarts with request IDs. A replacement can
// interrupt decoding once the previous seek has started. Ignore any
// queued restart until we see the replacement's own Seek event.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Timeline {
    Opening,
    Playing,
    AwaitingSeek,
    Seeking,
}

impl Timeline {
    fn begin_seek(&mut self, pending: &mut Option<(u64, u64)>) -> Option<(u64, u64)> {
        if !matches!(self, Self::Playing | Self::Seeking) {
            return None;
        }
        let target = pending.take()?;
        *self = Self::AwaitingSeek;
        Some(target)
    }

    fn restarted(&mut self, event: &Event) -> bool {
        match event {
            Event::Seek if *self == Self::AwaitingSeek => *self = Self::Seeking,
            Event::PlaybackRestart if *self != Self::AwaitingSeek => {
                *self = Self::Playing;
                return true;
            }
            _ => {}
        }
        false
    }
}

const PLAYBACK_TIMEOUT: Duration = Duration::from_secs(10);

fn opening_timeout(path: &std::path::Path) -> Duration {
    // A large MP4 on SMB may need several remote reads before the first frame.
    // The host still enforces its own cancellation and poster deadlines.
    if cfg!(windows) && path.as_os_str().to_string_lossy().starts_with(r"\\?\UNC\") {
        Duration::from_secs(30)
    } else {
        PLAYBACK_TIMEOUT
    }
}

struct Session<'a> {
    mpv: &'a Mpv,
    commands: mpsc::Receiver<Control>,
    cancelled: &'a AtomicBool,
    output: Mutex<Output>,
    poster: bool,
    opening_timeout: Duration,
}

impl Session<'_> {
    fn run(&self, renderer: &mpsc::SyncSender<()>) -> Result<()> {
        const COMMAND_CAPACITY: usize = 16;
        let commands = &self.commands;
        let output = &self.output;
        let mpv = self.mpv;
        let poster = self.poster;
        if self.cancelled.load(Ordering::Acquire) {
            return Ok(());
        }
        mpv.command(&[c"loadfile", input::URL, c"replace"])?;
        let mut rotation = 0;
        let mut status = Status {
            muted: true,
            ..Default::default()
        };
        let mut timeline = Timeline::Opening;
        let mut timeout = self.opening_timeout;
        let mut started = Instant::now();
        let mut pending = None;
        let mut redraw = false;
        let mut audio_requested = false;
        let mut starting = true;
        loop {
            if self.cancelled.load(Ordering::Acquire) {
                mpv.set_flag(c"mute", 1)?;
                mpv.command(&[c"stop"])?;
                return Ok(());
            }
            if output.lock().unwrap().failed {
                return Err("render thread stopped".into());
            }
            // Collapse queued targets without starving playback events.
            for _ in 0..COMMAND_CAPACITY {
                match commands.try_recv() {
                    Ok(Control::SetLut(request)) => {
                        output.lock().unwrap().lut = Some(request);
                        redraw = true;
                    }
                    Ok(Control::Seek { generation, ms }) => pending = Some((generation, ms)),
                    Ok(Control::Pause(value)) => {
                        mpv.set_flag(c"pause", value.into())?;
                        redraw = true;
                    }
                    Ok(Control::Mute(value)) => {
                        if !value && !audio_requested && !poster {
                            // Let mpv select and sync its default track once. Later
                            // mute toggles keep the audio clock and device alive.
                            mpv.command(&[c"set", c"aid", c"auto"])?;
                            audio_requested = true;
                        }
                        mpv.set_flag(c"mute", value.into())?;
                        redraw = true;
                    }
                    Ok(Control::Speed(value)) => {
                        mpv.set_number(c"speed", value)?;
                    }
                    Ok(Control::Volume(value)) => {
                        mpv.set_integer(c"volume", i64::from(value.min(100)))?;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => {
                        // Stop before tearing down the render context. In particular,
                        // do not drain queued audio after the host closed its window.
                        mpv.set_flag(c"mute", 1)?;
                        mpv.command(&[c"stop"])?;
                        return Ok(());
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                }
            }
            if let Some((generation, ms)) = timeline.begin_seek(&mut pending) {
                output.lock().unwrap().status = None;
                status.generation = generation;
                // With hr-seek enabled this remains frame-accurate. Writing
                // time-pos avoids the interactive seek command's repeat delay.
                mpv.set_number(c"time-pos", ms as f64 / 1000.)?;
                started = Instant::now();
            }
            {
                match mpv.wait_event() {
                    Event::Shutdown | Event::EndFile => return Err("playback stopped".into()),
                    Event::VideoReconfig if timeline == Timeline::Playing => {
                        output.lock().unwrap().status = None;
                        if mpv.integer(c"video-out-params/w").is_err() {
                            timeline = Timeline::Opening;
                            started = Instant::now();
                            continue;
                        }
                        rotation = configure_video(mpv, &mut status, poster)?;
                        redraw = true;
                    }
                    event if timeline.restarted(&event) => {
                        if starting && !poster {
                            // Restore mpv's normal cushion for sustained playback.
                            mpv.command(&[c"set", c"demuxer-readahead-secs", c"1"])?;
                            starting = false;
                        }
                        timeout = PLAYBACK_TIMEOUT;
                        rotation = configure_video(mpv, &mut status, poster)?;
                        redraw = true;
                    }
                    _ => {}
                }
            }
            if timeline != Timeline::Playing {
                if started.elapsed() > timeout {
                    return Err("playback timed out".into());
                }
                continue;
            }
            status.position = millis(mpv, c"time-pos");
            status.duration = millis(mpv, c"duration");
            status.paused = mpv.flag(c"pause").unwrap_or_default() != 0;
            status.muted = mpv.flag(c"mute").unwrap_or_default() != 0;
            let ended = mpv.flag(c"eof-reached").unwrap_or_default() != 0;
            redraw |= status.ended != ended;
            status.ended = ended;
            let mut next = output.lock().unwrap();
            next.status = Some((status, rotation));
            if redraw {
                next.redraw = true;
                redraw = false;
                let _ = renderer.try_send(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn only_canonical_share_files_get_a_longer_opening_deadline() {
        use std::path::Path;
        assert_eq!(
            opening_timeout(Path::new(r"\\?\C:\clip.mp4")),
            PLAYBACK_TIMEOUT
        );
        assert_eq!(
            opening_timeout(Path::new(r"\\?\UNC\nas\photo\clip.mp4")),
            Duration::from_secs(30)
        );
    }

    #[test]
    fn replacement_seek_interrupts_decode_and_rejects_a_queued_restart() {
        let mut timeline = Timeline::Opening;
        let mut pending = Some((1, 1800));
        assert_eq!(timeline.begin_seek(&mut pending), None);
        assert!(timeline.restarted(&Event::PlaybackRestart));
        assert_eq!(timeline.begin_seek(&mut pending), Some((1, 1800)));
        pending = Some((2, 400));
        assert_eq!(timeline.begin_seek(&mut pending), None);
        assert!(!timeline.restarted(&Event::Seek));
        assert_eq!(timeline.begin_seek(&mut pending), Some((2, 400)));
        assert!(!timeline.restarted(&Event::PlaybackRestart));
        assert!(!timeline.restarted(&Event::Seek));
        assert!(timeline.restarted(&Event::PlaybackRestart));
    }
}
