//! Local libmpv sidecar. stdin carries bounded controls and stdout carries
//! OVG status for native presentation or OV2 pixels for previews and probes.
#[cfg(target_os = "macos")]
#[path = "oxy-video/gpu.rs"]
mod gpu;
#[path = "oxy-video/input.rs"]
mod input;
#[path = "oxy-video/render.rs"]
mod render;

use libmpv2::{Mpv, events::Event};
use oxy_media::video::{Control, Layout, Status, Transfer};
use std::{
    error::Error,
    io::{self, BufRead},
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn poster() -> bool {
    std::env::var_os("OXY_VIDEO_POSTER").is_some()
}

fn player(window: Option<std::num::NonZeroU32>) -> Result<Mpv> {
    let native = window.is_some()
        || cfg!(target_os = "macos") && std::env::var_os("OXY_VIDEO_PORT").is_some();
    Ok(Mpv::with_initializer(|init| {
        // Ubuntu 24.04 ships mpv 0.37 with the previous option name.
        match init.set_option("hwdec-software-fallback", "yes") {
            Err(libmpv2::Error::Raw(libmpv2::mpv_error::OptionNotFound)) => {
                init.set_option("vd-lavc-software-fallback", "yes")?;
            }
            result => result?,
        }
        if poster() {
            init.set_option("audio", "no")?;
            init.set_option("pause", "yes")?;
            init.set_option("demuxer-max-bytes", "8MiB")?;
        }
        if let Some(id) = window {
            init.set_option("wid", i64::from(id.get()))?;
            init.set_option("input-vo-keyboard", "no")?;
            init.set_option("input-cursor", "no")?;
            // Allow Mesa software rasterization on X11 without a GPU.
            init.set_option("gpu-sw", "yes")?;
            init.set_option(
                "gpu-context",
                if cfg!(windows) { "d3d11" } else { "x11egl" },
            )?;
        }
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
            ("load-scripts", "no"),
            ("ytdl", "no"),
            ("input-default-bindings", "no"),
            ("osc", "no"),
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
            (
                "vo",
                if window.is_some() {
                    "gpu-next,gpu"
                } else {
                    "libmpv"
                },
            ),
            ("hwdec", if native { "auto" } else { "auto-copy" }),
            ("keepaspect", if window.is_some() { "yes" } else { "no" }),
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
        Ok(())
    })?)
}

#[derive(Default)]
struct Output {
    status: Option<(Status, i64)>,
    redraw: bool,
    stop: bool,
    failed: bool,
}

struct Frame {
    status: Status,
    storage: Vec<u8>,
    start: usize,
}

fn write_frames(frames: mpsc::Receiver<Frame>, free: mpsc::SyncSender<Vec<u8>>) -> io::Result<()> {
    let mut out = io::stdout();
    for frame in frames {
        frame
            .status
            .write_frame(&mut out, &frame.storage[frame.start..])?;
        if free.send(frame.storage).is_err() {
            break;
        }
    }
    Ok(())
}

fn draw(
    player: &Mpv,
    output: &Mutex<Output>,
    ready: mpsc::Sender<mpsc::SyncSender<()>>,
    buffers: mpsc::Receiver<Vec<u8>>,
    frames: mpsc::SyncSender<Frame>,
) -> std::result::Result<(), String> {
    // Coalesce wakes independently of the thread park token, which can
    // also be consumed by blocking channel operations in this loop.
    let (signal, wake) = mpsc::sync_channel(1);
    let mut renderer = render::Renderer::new(player, signal.clone())?;
    ready.send(signal).map_err(|e| e.to_string())?;
    let mut poster_sent = false;
    loop {
        wake.recv().map_err(|e| e.to_string())?;
        let changed = renderer.changed();
        let (status, redraw) = {
            let mut next = output.lock().unwrap();
            if next.stop {
                return Ok(());
            }
            (next.status, std::mem::take(&mut next.redraw))
        };
        if !changed && !redraw {
            continue;
        }
        // Keep consuming libmpv updates while opening/seeking, but publish
        // only after playback has restarted with the requested timeline.
        if poster_sent {
            renderer.skip();
            continue;
        }
        if let Some((status, rotation)) = status {
            #[cfg(target_os = "macos")]
            if let Some(gpu) = &mut renderer.gpu {
                if !gpu.render(renderer.ctx, status.layout, || {
                    let next = output.lock().unwrap();
                    next.stop
                        || next.status.is_none_or(|(s, _)| {
                            s.generation != status.generation || s.layout != status.layout
                        })
                })? {
                    renderer.skip();
                    continue;
                }
                status
                    .write_header(io::stdout().lock(), true)
                    .map_err(|e| e.to_string())?;
                continue;
            }
            let mut storage = buffers.recv().map_err(|_| "frame writer stopped")?;
            let start = renderer.frame(status.layout, rotation, &mut storage)?;
            frames
                .send(Frame {
                    status,
                    storage,
                    start,
                })
                .map_err(|_| "frame writer stopped")?;
            poster_sent = poster();
        } else {
            renderer.skip();
        }
    }
}

fn millis(mpv: &Mpv, key: &str) -> u64 {
    (mpv.get_property::<f64>(key).unwrap_or_default() * 1000.).round() as u64
}

fn configure_video(mpv: &Mpv, status: &mut Status) -> Result<i64> {
    let width = u32::try_from(mpv.get_property::<i64>("video-out-params/w")?)?;
    let height = u32::try_from(mpv.get_property::<i64>("video-out-params/h")?)?;
    let par = mpv
        .get_property::<f64>("video-out-params/par")
        .unwrap_or(1.);
    let rotation = mpv
        .get_property::<i64>("video-dec-params/rotate")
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
    if poster() {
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
    status.transfer = match mpv.get_property::<String>("video-params/gamma").as_deref() {
        Ok("pq") => Transfer::Pq,
        Ok("hlg") => Transfer::Hlg,
        _ => Transfer::Other,
    };
    let hw = mpv
        .get_property::<String>("hwdec-current")
        .unwrap_or_else(|_| "no".into());
    status.hardware = !hw.is_empty() && hw != "no";
    eprintln!(
        "native {width}x{height} rotation={rotation} par={par} hwdec={hw} transfer={:?}",
        status.transfer
    );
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

    fn restarted(&mut self, event: &Event<'_>) -> bool {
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

fn run(
    mpv: &Arc<Mpv>,
    output: &Mutex<Output>,
    renderer: Option<&mpsc::SyncSender<()>>,
    opening_timeout: Duration,
) -> Result<()> {
    const COMMAND_CAPACITY: usize = 8;
    let (send, commands) = mpsc::sync_channel(COMMAND_CAPACITY);
    let wake = Arc::downgrade(mpv);
    thread::spawn(move || {
        for line in io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            let Ok(control) = serde_json::from_str::<Control>(&line) else {
                break;
            };
            if send.send(control).is_err() {
                break;
            }
            let Some(player) = wake.upgrade() else { break };
            // SAFETY: the strong reference keeps the handle alive for this
            // thread-safe wakeup. Never retain it while blocked on stdin.
            unsafe { libmpv2_sys::mpv_wakeup(player.ctx.as_ptr()) };
        }
    });
    mpv.command("loadfile", &[input::URL, "replace"])?;
    let mut rotation = 0;
    let mut status = Status {
        muted: true,
        ..Default::default()
    };
    let mut timeline = Timeline::Opening;
    let mut timeout = opening_timeout;
    let mut started = Instant::now();
    let mut published = Instant::now();
    let mut pending = None;
    let mut redraw = false;
    loop {
        // Collapse queued targets without starving playback events.
        for _ in 0..COMMAND_CAPACITY {
            match commands.try_recv() {
                Ok(Control::Seek { generation, ms }) => pending = Some((generation, ms)),
                Ok(Control::Pause(value)) => {
                    mpv.set_property("pause", value)?;
                    redraw = true;
                }
                Ok(Control::Mute(value)) => {
                    mpv.set_property("mute", value)?;
                    redraw = true;
                }
                Ok(Control::Volume(value)) => {
                    mpv.set_property("volume", i64::from(value.min(100)))?;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    // Stop before tearing down the render context. In particular,
                    // do not drain queued audio after the host closed its window.
                    mpv.set_property("pause", true)?;
                    mpv.command("stop", &[])?;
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
            mpv.set_property("time-pos", ms as f64 / 1000.)?;
            started = Instant::now();
        }
        if let Some(event) = mpv.wait_event(0.01) {
            match event? {
                Event::Shutdown | Event::EndFile(_) => return Err("playback stopped".into()),
                Event::VideoReconfig if timeline == Timeline::Playing => {
                    output.lock().unwrap().status = None;
                    if mpv.get_property::<i64>("video-out-params/w").is_err() {
                        timeline = Timeline::Opening;
                        started = Instant::now();
                        continue;
                    }
                    rotation = configure_video(mpv, &mut status)?;
                    redraw = true;
                }
                event if timeline.restarted(&event) => {
                    timeout = PLAYBACK_TIMEOUT;
                    rotation = configure_video(mpv, &mut status)?;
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
        status.position = millis(mpv, "time-pos");
        status.duration = millis(mpv, "duration");
        let flag = |key| {
            mpv.get_property::<String>(key)
                .is_ok_and(|value| value == "yes")
        };
        status.paused = flag("pause");
        status.muted = flag("mute");
        let ended = flag("eof-reached");
        redraw |= status.ended != ended;
        status.ended = ended;
        let Some(renderer) = renderer else {
            // mpv owns the swapchain. Never send decoded frames to the host.
            if redraw || (!status.paused && published.elapsed() >= Duration::from_millis(80)) {
                use std::io::Write;
                let mut pipe = io::stdout().lock();
                status.write_header(&mut pipe, true)?;
                pipe.flush()?;
                published = Instant::now();
                redraw = false;
            }
            continue;
        };
        let mut next = output.lock().unwrap();
        if next.failed {
            return Err("render thread stopped".into());
        }
        next.status = Some((status, rotation));
        if redraw {
            next.redraw = true;
            redraw = false;
            let _ = renderer.try_send(());
        }
    }
}

fn main() -> Result<()> {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--check-runtime")
    {
        // Packaging test: initialize the actual dynamic library with the
        // production option set. Do not open any input or create a window.
        let window = if cfg!(any(windows, target_os = "linux")) {
            std::num::NonZeroU32::new(1)
        } else {
            None
        };
        let mpv = player(window)?;
        println!("oxy-video {}", mpv.get_property::<String>("mpv-version")?);
        return Ok(());
    }
    let path = PathBuf::from(std::env::args_os().nth(1).ok_or("expected a video file")?);
    if !path.is_absolute() || !oxy_media::video::is_file_path(&path) || !path.is_file() {
        return Err("expected an absolute regular file".into());
    }
    let (file, source) = oxy_media::source::open_observed(&path)?;
    if !file.metadata()?.is_file()
        || std::env::args_os().nth(2).as_deref()
            != Some(std::ffi::OsStr::new(&source.revision_id()))
    {
        return Err("source changed before playback".into());
    }
    let window = if cfg!(any(windows, target_os = "linux")) && !poster() {
        std::env::var("OXY_VIDEO_WINDOW")
            .ok()
            .map(|s| s.parse::<std::num::NonZeroU32>())
            .transpose()?
    } else {
        None
    };
    #[cfg(windows)]
    if let Some(id) = window {
        use windows_sys::Win32::UI::HiDpi::{
            GetWindowDpiAwarenessContext, SetProcessDpiAwarenessContext,
        };
        // Match the host before libmpv creates its rendering thread and HWND.
        // SAFETY: the stage ID is an HWND, validated by User32. No borrowed pointers.
        unsafe {
            let context = GetWindowDpiAwarenessContext(id.get() as usize as _);
            if !context.is_null() {
                SetProcessDpiAwarenessContext(context);
            }
        }
    }
    let mpv = Arc::new(player(window)?);
    input::register(&mpv, file)?;
    let output = Mutex::new(Output::default());
    let timeout = opening_timeout(&source.canonical_path);
    if window.is_some() {
        return run(&mpv, &output, None, timeout);
    }
    thread::scope(|scope| -> Result<()> {
        // One buffer in the renderer and one in the writer. The rendezvous
        // channel cannot queue extra frames when the host slows down.
        let (free, buffers) = mpsc::sync_channel(2);
        free.send(Vec::new())?;
        free.send(Vec::new())?;
        let (frames, incoming) = mpsc::sync_channel(0);
        let writer = scope.spawn(|| write_frames(incoming, free));
        let (ready, started) = mpsc::channel();
        let handle = scope.spawn(|| {
            let result = draw(&mpv, &output, ready, buffers, frames);
            if result.is_err() {
                output.lock().unwrap().failed = true;
            }
            result
        });
        let result = match started.recv() {
            Ok(renderer) => {
                let result = run(&mpv, &output, Some(&renderer), timeout);
                output.lock().unwrap().stop = true;
                let _ = renderer.try_send(());
                result
            }
            Err(_) => Err("render thread did not start".into()),
        };
        handle.join().map_err(|_| "render thread failed")??;
        writer.join().map_err(|_| "frame writer failed")??;
        result
    })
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
