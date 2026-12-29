//! GPU readback is intentionally confined to this test target.
use super::*;
use crate::video::{Decoder, Packet, Transfer};
use std::{
    path::PathBuf,
    sync::mpsc,
    time::{Duration, Instant},
};

unsafe extern "C" {
    fn IOSurfaceGetAllocSize(surface: *mut c_void) -> usize;
    fn IOSurfaceLock(surface: *mut c_void, options: u32, seed: *mut u32) -> i32;
    fn IOSurfaceGetBaseAddress(surface: *mut c_void) -> *const u8;
    fn IOSurfaceGetBytesPerRow(surface: *mut c_void) -> usize;
    fn IOSurfaceUnlock(surface: *mut c_void, options: u32, seed: *mut u32) -> i32;
}

fn read_pixels<T>(packet: &Packet, inspect: impl FnOnce(&[u8], usize) -> T) -> T {
    let layout = packet.status.layout;
    let raw = packet.surface.as_ref().unwrap().0.as_ptr();
    // SAFETY: the packet retains the validated, single-plane BGRA surface.
    // Borrow only within the allocation and within the read-only lock.
    unsafe {
        assert_eq!(IOSurfaceLock(raw, 1, std::ptr::null_mut()), 0);
        let stride = IOSurfaceGetBytesPerRow(raw);
        let base = IOSurfaceGetBaseAddress(raw);
        assert!(!base.is_null() && stride >= layout.width as usize * 4);
        let length = stride.checked_mul(layout.height as usize).unwrap();
        assert!(length <= IOSurfaceGetAllocSize(raw));
        let result = inspect(std::slice::from_raw_parts(base, length), stride);
        assert_eq!(IOSurfaceUnlock(raw, 1, std::ptr::null_mut()), 0);
        result
    }
}

fn play(file: &str, mut inspect: impl FnMut(&Packet)) {
    let root = PathBuf::from(std::env::var_os("OXY_VIDEO_FIXTURES").unwrap());
    let source = crate::source::observe_file(&root.join(file)).unwrap();
    let (commands, input) = mpsc::channel();
    let (tx, rx) = mpsc::sync_channel(2);
    let start = Instant::now();
    let decoder = Decoder::start(
        &source,
        input,
        crate::video::OutputTarget::Surface,
        move |result| {
            let _ = tx.send(result);
        },
    )
    .unwrap();
    let mut count = 0;
    loop {
        let packet = rx.recv_timeout(Duration::from_secs(10)).unwrap().unwrap();
        assert!(packet.pixels.is_empty());
        assert!(packet.surface.is_some());
        inspect(&packet);
        count += 1;
        if count == 1 {
            eprintln!("{file} first {:?} {:?}", start.elapsed(), packet.status);
        }
        if packet.status.ended {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(25));
    }
    eprintln!(
        "{file} {count} surface deliveries over {:?}",
        start.elapsed()
    );
    assert!(count > 1);
    drop(commands);
    drop(rx);
    drop(decoder);
}

#[test]
#[ignore = "requires macOS GPU, local libmpv and video-fixtures.sh"]
fn native_hdr_mapping() {
    let mut samples = [[0; 9]; 3];
    for (i, (file, transfer)) in [
        ("ramp-bt709.mp4", Transfer::Other),
        ("ramp-smpte2084.mp4", Transfer::Pq),
        ("ramp-arib-std-b67.mp4", Transfer::Hlg),
    ]
    .into_iter()
    .enumerate()
    {
        play(file, |frame| {
            assert_eq!(frame.status.transfer, transfer);
            if frame.status.ended {
                // Green channel at the centre of each 64-pixel bar.
                let layout = frame.status.layout;
                assert_eq!((layout.width, layout.height), (576, 96));
                samples[i] = read_pixels(frame, |pixels, stride| {
                    std::array::from_fn(|i| pixels[stride * 48 + 4 * (32 + i * 64) + 1])
                });
            }
        });
        let ramp = samples[i];
        eprintln!("{file} {ramp:?}");
        assert!(ramp[0] < 6 && ramp[8] > 245 && ramp.windows(2).all(|v| v[0] <= v[1]));
    }
    // Distinguish actual tone mapping from relabelling identical samples.
    let [sdr, pq, hlg] = samples;
    assert!((108..=139).contains(&sdr[4]));
    assert!(pq[4] > sdr[4] + 12 && hlg[4] > sdr[4] + 5 && pq[4].abs_diff(hlg[4]) > 5);
}

#[test]
#[ignore = "requires macOS GPU, local libmpv and video-fixtures.sh"]
fn native_surface_matrix() {
    for (name, w, h) in [
        ("4k60.mkv", 3840, 2160),
        ("8k.mp4", 7680, 4320),
        ("main10.mp4", 1920, 1080),
        ("av1.webm", 1280, 720),
        ("prores.mov", 1920, 1080),
        ("portrait.mp4", 360, 640),
        ("wide.avi", 720, 576),
    ] {
        let mut last = Vec::new();
        let mut pictures = 0;
        play(name, |packet| {
            let layout = packet.status.layout;
            assert_eq!((layout.width, layout.height), (w, h));
            let aspect = if w < h { 9. / 16. } else { 16. / 9. };
            assert!((layout.aspect - aspect).abs() < 0.001);
            // Same sparse sampling as the OV2 test, excluding row padding.
            let sample = read_pixels(packet, |pixels, stride| {
                (0..w as usize * h as usize)
                    .step_by(1009)
                    .map(|i| {
                        let offset = i / w as usize * stride + i % w as usize * 4;
                        <[u8; 4]>::try_from(&pixels[offset..offset + 4]).unwrap()
                    })
                    .collect::<Vec<_>>()
            });
            if sample != last {
                pictures += 1;
                last = sample;
            }
        });
        eprintln!("{name} {pictures} changing images");
        assert!(pictures > 1);
    }
    let mut widths = Vec::new();
    play("resize.ts", |packet| {
        widths.push(packet.status.layout.width);
    });
    widths.dedup();
    assert_eq!(widths, [640, 1280]);
}

#[test]
#[ignore = "requires macOS GPU and local libmpv"]
fn first_surface_after_playing_seek_contains_the_requested_frame() {
    use crate::video::{Control, OutputTarget};
    use std::io::Write;

    // Encode the frame number as eight luma bars. A status timestamp can
    // precede the IOSurface by a frame, so inspect the first surface itself.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("numbered.y4m");
    let mut video = std::fs::File::create(&path).unwrap();
    writeln!(video, "YUV4MPEG2 W320 H180 F24:1 Ip A1:1 C420jpeg").unwrap();
    let mut frame = vec![128; 320 * 270];
    for index in 0..96 {
        for row in frame[..320 * 180].as_chunks_mut::<320>().0 {
            for (bit, bar) in row.as_chunks_mut::<40>().0.iter_mut().enumerate() {
                bar.fill(if index & (1 << bit) == 0 { 16 } else { 235 });
            }
        }
        writeln!(video, "FRAME").unwrap();
        video.write_all(&frame).unwrap();
    }
    drop(video);
    let source = crate::source::observe_file(&path).unwrap();
    let (commands, input) = mpsc::channel();
    let (tx, rx) = mpsc::channel();
    let _decoder = Decoder::start(&source, input, OutputTarget::Surface, move |result| {
        let _ = tx.send(result);
    })
    .unwrap();
    let first = |generation| {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let packet = rx
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap()
                .unwrap();
            if packet.status.generation == generation {
                return packet;
            }
        }
    };
    drop(first(0));
    for (i, ms) in [471, 1258, 347, 1824, 250, 1037, 2045, 347]
        .into_iter()
        .enumerate()
    {
        let generation = i as u64 + 1;
        commands.send(Control::Seek { generation, ms }).unwrap();
        let packet = first(generation);
        assert!(!packet.status.paused && !packet.status.ended);
        let index = read_pixels(&packet, |pixels, stride| {
            let mut index = 0_u64;
            for bit in 0..8 {
                let green = pixels[90 * stride + (40 * bit + 20) * 4 + 1];
                assert!(!(48..208).contains(&green));
                index |= u64::from(green >= 128) << bit;
            }
            index
        });
        let actual = (index * 1000 + 12) / 24;
        assert!(
            actual.abs_diff(ms) < 110,
            "{ms} ms → frame {index} at {actual} ms"
        );
    }
}

#[test]
#[ignore = "requires macOS GPU, local libmpv and video-fixtures.sh"]
fn leased_surfaces_block_reuse_and_resume_after_release() {
    let root = PathBuf::from(std::env::var_os("OXY_VIDEO_FIXTURES").unwrap());
    let source = crate::source::observe_file(&root.join("portrait.mp4")).unwrap();
    let (commands, input) = mpsc::channel();
    let (tx, rx) = mpsc::channel();
    let decoder = Decoder::start(
        &source,
        input,
        crate::video::OutputTarget::Surface,
        move |result| {
            let _ = tx.send(result);
        },
    )
    .unwrap();
    let next = || rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
    let held = [next(), next(), next()];
    assert!(matches!(
        rx.recv_timeout(Duration::from_millis(600)),
        Err(mpsc::RecvTimeoutError::Timeout)
    ));
    drop(held);
    assert!(next().surface.is_some());
    drop(commands);
    drop(rx);
    drop(decoder);
}

#[test]
#[ignore = "requires packaged GPU runtime and OXY_VIDEO_FIXTURES"]
fn paused_lut_changes_pixels_and_none_restores_them() {
    use crate::video::{Control, Cube3d, LutRequest, OutputTarget};
    use std::sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    };
    let root = PathBuf::from(std::env::var_os("OXY_VIDEO_FIXTURES").unwrap());
    for file in [
        "ramp-bt709.mp4",
        "ramp-smpte2084.mp4",
        "ramp-arib-std-b67.mp4",
    ] {
        let source = crate::source::observe_file(&root.join(file)).unwrap();
        let (commands, input) = mpsc::channel();
        let (tx, rx) = mpsc::channel();
        commands.send(Control::Pause(true)).unwrap();
        let _decoder = Decoder::start(&source, input, OutputTarget::Surface, move |result| {
            let _ = tx.send(result);
        })
        .unwrap();
        let sample = |revision| {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let packet = rx
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .unwrap()
                    .unwrap();
                if !packet.status.paused || packet.status.lut_revision != revision {
                    continue;
                }
                assert!(!packet.status.lut_failed);
                let bars: [[u8; 3]; 9] = read_pixels(&packet, |bytes, stride| {
                    std::array::from_fn(|i| {
                        let start = stride * 48 + 4 * (32 + i * 64);
                        bytes[start..start + 3].try_into().unwrap()
                    })
                });
                return (packet.status.position, bars);
            }
        };
        let (pos, baseline) = sample(0);
        let latest = Arc::new(AtomicU64::new(0));
        let apply = |revision, bytes: Option<&[u8]>| {
            let cube = bytes.map(|s| Arc::new(Cube3d::parse(s).unwrap()));
            latest.store(revision, Ordering::Release);
            let start = Instant::now();
            commands
                .send(Control::SetLut(LutRequest {
                    revision,
                    latest: Arc::clone(&latest),
                    cube,
                }))
                .unwrap();
            let (position, bars) = sample(revision);
            assert_eq!(pos, position);
            eprintln!(
                "{file} rev {revision}: {:?}, center BGR {:?}",
                start.elapsed(),
                bars[4]
            );
            bars
        };
        let red = format!("LUT_3D_SIZE 2\n{}", "1 0 0\n".repeat(8));
        let colored = apply(1, Some(red.as_bytes()));
        assert!(
            colored
                .iter()
                .all(|&[b, g, r]| r >= 252 && g <= 2 && b <= 2)
        );
        // An identity lattice with different per-channel domains. For a
        // middle grey input the sampled RGB should be near (0.25, 0.5, 0.75).
        let domain = b"LUT_3D_SIZE 2
DOMAIN_MIN 0 0 -1
DOMAIN_MAX 2 1 1
0 0 0
1 0 0
0 1 0
1 1 0
0 0 1
1 0 1
0 1 1
1 1 1
";
        let mapped = apply(2, Some(domain));
        if file == "ramp-bt709.mp4" {
            let [blue, green, red] = mapped[4];
            assert!(
                blue.abs_diff(190) < 6 && green.abs_diff(120) < 6 && red.abs_diff(50) < 6,
                "{mapped:?}"
            );
        }
        if let Some(path) = std::env::var_os("OXY_VIDEO_LUT") {
            let bytes = std::fs::read(path).unwrap();
            let actual = apply(3, Some(&bytes));
            assert_ne!(actual, baseline);
            assert_ne!(actual, colored);
        }
        let original = apply(4, None);
        assert!(
            baseline
                .iter()
                .flatten()
                .zip(original.iter().flatten())
                .all(|(a, b)| a.abs_diff(*b) <= 2)
        );
    }
}
