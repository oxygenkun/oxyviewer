use oxy_core::playback::Playback;
use oxy_media::video::{Packet, Status, Transfer};
use std::{
    fs,
    path::Path,
    thread,
    time::{Duration, Instant},
};

#[test]
fn rejects_directories_and_photo_files_before_launch() {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("folder.mp4");
    fs::create_dir(&directory).unwrap();
    let photo = root.path().join("frame.JPG");
    fs::write(&photo, b"photo").unwrap();
    for path in [
        directory,
        photo,
        "https://example.invalid/video.mkv".into(),
        r"\\server\video.mp4".into(),
    ] {
        let error = Playback::open(&path).err().unwrap();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    }
}

fn receive(player: &Playback, accept: impl Fn(Status) -> bool) -> Packet {
    let packet = receive_packet(player, accept);
    assert_eq!(
        packet.pixels.len(),
        packet.status.layout.byte_len().unwrap()
    );
    assert!(
        packet
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .take(512)
            .all(|p| p[3] == 255)
    );
    packet
}

fn receive_packet(player: &Playback, accept: impl Fn(Status) -> bool) -> Packet {
    let start = Instant::now();
    loop {
        if let Some(packet) = player.take().unwrap()
            && accept(packet.status)
        {
            return packet;
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "no matching video frame"
        );
        thread::sleep(Duration::from_millis(2));
    }
}

#[test]
#[ignore = "requires libmpv and a moving video fixture"]
fn real_playback() {
    let clip = std::env::var_os("OXY_VIDEO_FIXTURE").unwrap();
    let player = Playback::open(Path::new(&clip)).unwrap();
    let first = receive(&player, |_| true);
    eprintln!(
        "first packet: {} ms, {:?}",
        player.elapsed_ms(),
        first.status
    );
    assert!(first.status.muted && first.status.duration > 3000);
    let next = receive(&player, |s| s.position >= first.status.position + 200);
    assert!(first.pixels != next.pixels, "expected moving footage");
    // Exercise deferred audio activation without sending audible output.
    assert!(player.volume(0));
    assert!(player.mute(false));
    receive(&player, |s| !s.muted && s.position > next.status.position);
    assert!(player.mute(true));
    assert!(player.pause(true));
    receive(&player, |s| s.paused && s.muted);
    let start = Instant::now();
    let mut generation = 0;
    for target in [1500, 1000, 2500] {
        generation = player.seek(target).unwrap();
    }
    let paused = receive(&player, |s| s.generation == generation && s.paused);
    eprintln!(
        "paused seek burst: {:?}, {:?}",
        start.elapsed(),
        paused.status
    );
    assert!(paused.status.position.abs_diff(2500) <= 100);
    assert!(player.pause(false));
    receive(&player, |s| !s.paused && s.position > 2600);
    let generation = player.seek(first.status.duration - 400).unwrap();
    receive(&player, |s| s.ended && s.generation == generation);
    let generation = player.seek(0).unwrap();
    assert!(player.pause(false));
    receive(&player, |s| {
        !s.ended && s.generation == generation && s.position < 500
    });
    let close = Instant::now();
    drop(player);
    eprintln!("close: {:?}", close.elapsed());
    assert!(close.elapsed() < Duration::from_secs(2));
}

#[test]
#[ignore = "requires libmpv and a moving video longer than 3s"]
fn playback_speed() {
    let clip = std::env::var_os("OXY_VIDEO_FIXTURE").unwrap();
    // Use the host's surface path where available so pixel readback
    // doesn't add variable delivery latency to the clock measurement.
    #[cfg(target_os = "macos")]
    let player = Playback::open_native(Path::new(&clip)).unwrap();
    #[cfg(not(target_os = "macos"))]
    let player = Playback::open(Path::new(&clip)).unwrap();
    receive_packet(&player, |_| true);
    for speed in oxy_core::playback::VideoSpeed::ALL {
        assert!(player.pause(true));
        receive_packet(&player, |s| s.paused);
        assert!(player.speed(speed));
        let generation = player.seek(0).unwrap();
        receive_packet(&player, |s| s.generation == generation && s.paused);
        assert!(player.pause(false));
        // Let the seek settle before measuring. Keep the sample clear of EOF
        // even on the shortest fixture at 4×.
        let expected = speed.multiplier();
        let first = receive_packet(&player, |s| {
            !s.paused && s.position >= (200. * expected) as u64
        });
        let remaining = (first.status.duration - first.status.position) as f64 / 1000.;
        let sample = Duration::from_secs_f64((0.85 * remaining / expected).min(1.5));
        let start = Instant::now();
        let next = receive_packet(&player, |_| start.elapsed() >= sample);
        let elapsed = start.elapsed().as_secs_f64();
        let advanced = (next.status.position - first.status.position) as f64 / 1000.;
        eprintln!("requested {expected}×, observed {:.2}×", advanced / elapsed);
        // Allow for frame quantization and packet delivery jitter.
        assert!((advanced - expected * elapsed).abs() < 0.09 + 0.05 * expected);
    }
}

#[test]
#[ignore = "requires libmpv and a local video fixture"]
fn rejects_disguised_playlist() {
    let clip = std::env::var("OXY_VIDEO_FIXTURE").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("list.MP4");
    let sidecar = dir.path().join("list.xmp");
    fs::write(&sidecar, b"photo keywords").unwrap();
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    for playlist in [
        format!("#EXTM3U\n{clip}\n"),
        format!("ffconcat version 1.0\nfile '{clip}'\n"),
        format!(
            "#EXTM3U\n#EXT-X-TARGETDURATION:5\n#EXTINF:5,\nhttp://{address}/clip.ts\n#EXT-X-ENDLIST\n"
        ),
    ] {
        fs::write(&path, playlist).unwrap();
        expect_rejection(&path);
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        assert_eq!(fs::read(&sidecar).unwrap(), b"photo keywords");
    }
}

fn expect_rejection(path: &Path) {
    let player = Playback::open(path).unwrap();
    let start = Instant::now();
    loop {
        match player.take() {
            Err(_) => break,
            Ok(Some(_)) => panic!("unexpected frame from external reference"),
            Ok(None) => {
                assert!(start.elapsed() < Duration::from_secs(5));
                thread::sleep(Duration::from_millis(10));
            }
        }
    }
}

#[test]
#[ignore = "30 fresh players, requires libmpv and a local seekable video longer than 3s"]
fn packet_latency() {
    let clip = std::env::var_os("OXY_VIDEO_FIXTURE").unwrap();
    let mut samples = [[Duration::ZERO; 30]; 3];
    for round in 0..30 {
        let start = Instant::now();
        let player = Playback::open(Path::new(&clip)).unwrap();
        let first = receive(&player, |_| true);
        samples[0][round] = start.elapsed();
        assert!(first.status.duration > 3000);
        assert!(player.pause(true));
        receive(&player, |s| s.paused);
        let target = 200 + round as u64 * 787 % (first.status.duration - 500);
        let start = Instant::now();
        let generation = player.seek(target).unwrap();
        let frame = receive(&player, |s| s.generation == generation && s.paused);
        samples[1][round] = start.elapsed();
        assert!(frame.status.position.abs_diff(target) < 110);
        let start = Instant::now();
        drop(player);
        samples[2][round] = start.elapsed();
    }
    for (name, mut values) in ["first", "seek", "close"].into_iter().zip(samples) {
        values.sort_unstable();
        let median = (values[14] + values[15]) / 2;
        eprintln!("{name} median {median:?}, P95 {:?}", values[28]);
    }
}

#[test]
#[ignore = "requires libmpv and tests/perf/video-fixtures.sh output"]
fn native_matrix() {
    let root = std::path::PathBuf::from(std::env::var_os("OXY_VIDEO_FIXTURES").unwrap());
    let dir = tempfile::tempdir().unwrap();
    for name in ["clip", "clip.unknown", "clip.mp4"] {
        let path = dir.path().join(name);
        fs::copy(root.join("av1.webm"), &path).unwrap();
        let player = Playback::open(&path).unwrap();
        assert_eq!(receive(&player, |_| true).status.layout.width, 1280);
    }
    {
        let player = Playback::open(&root.join("resize.ts")).unwrap();
        receive(&player, |s| (s.layout.width, s.layout.height) == (640, 360));
        receive(&player, |s| {
            (s.layout.width, s.layout.height) == (1280, 720)
        });
    }
    for (file, width, height, transfer) in [
        ("4k60.mkv", 3840, 2160, Transfer::Other),
        ("8k.mp4", 7680, 4320, Transfer::Other),
        ("main10.mp4", 1920, 1080, Transfer::Other),
        ("av1.webm", 1280, 720, Transfer::Other),
        ("prores.mov", 1920, 1080, Transfer::Other),
        ("wide.avi", 720, 576, Transfer::Other),
        ("portrait.mp4", 360, 640, Transfer::Other),
        ("smpte2084.mp4", 1920, 1080, Transfer::Pq),
        ("arib-std-b67.mp4", 1920, 1080, Transfer::Hlg),
    ] {
        let player = Playback::open(&root.join(file)).unwrap();
        let mut pictures = 0;
        let mut last = Vec::new();
        loop {
            let packet = receive(&player, |_| true);
            let s = packet.status;
            let aspect = if width < height { 9. / 16. } else { 16. / 9. };
            assert_eq!((s.layout.width, s.layout.height), (width, height), "{file}");
            assert!((s.layout.aspect - aspect).abs() < 0.001, "{file}");
            assert_eq!(s.transfer, transfer);
            // Status can be repeated or refreshed independently of the image.
            // Count changing pixel samples in these moving test patterns.
            let sample: Vec<_> = packet
                .pixels
                .as_chunks::<4>()
                .0
                .iter()
                .step_by(1009)
                .copied()
                .collect();
            if last.is_empty() {
                eprintln!(
                    "{file} first {} ms, hardware {}",
                    player.elapsed_ms(),
                    s.hardware
                );
                assert!(sample.iter().any(|p| p[2] > 160));
            }
            if last != sample {
                pictures += 1;
                last = sample;
            }
            if s.ended {
                eprintln!(
                    "{file} {pictures} changing images over {} ms",
                    player.elapsed_ms()
                );
                assert!(pictures > 1);
                break;
            }
            assert!(player.elapsed_ms() < 20000, "{file}");
        }
    }
}

#[test]
#[ignore = "requires libmpv and a seekable local video longer than 3s"]
fn replacement_does_not_redirect_a_live_stream() {
    let clip = std::env::var_os("OXY_VIDEO_FIXTURE").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("selected.unknown");
    fs::copy(clip, &path).unwrap();
    let player = Playback::open(&path).unwrap();
    let first = receive(&player, |_| true).status;
    fs::rename(&path, dir.path().join("original")).unwrap();
    fs::write(&path, b"replacement").unwrap();
    let generation = player.seek(2500).unwrap();
    let after = receive(&player, |s| s.generation == generation).status;
    assert_eq!(after.layout, first.layout);
    assert_eq!(after.duration, first.duration);
    drop(player);
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "requires a macOS GPU, libmpv and a moving local fixture"]
fn compare_video_paths() {
    let clip = std::env::var_os("OXY_VIDEO_FIXTURE").unwrap();
    let clip = Path::new(&clip);
    let mut layout = None;
    for native in [false, true] {
        let start = Instant::now();
        let player = if native {
            Playback::open_native(clip)
        } else {
            Playback::open(clip)
        }
        .unwrap();
        let mut bytes = 0_u64;
        let mut count = 0;
        let mut first = None;
        // Compare the first three seconds, including cold player startup.
        loop {
            assert!(start.elapsed() < Duration::from_secs(15));
            if let Some(packet) = player.take().unwrap() {
                first.get_or_insert_with(|| start.elapsed());
                assert_eq!(packet.surface.is_some(), native);
                assert_eq!(packet.pixels.is_empty(), native);
                assert_eq!(
                    *layout.get_or_insert(packet.status.layout),
                    packet.status.layout
                );
                count += 1;
                bytes += packet.pixels.len() as u64;
                if packet.status.position >= 3000 || packet.status.ended {
                    break;
                }
            }
            thread::sleep(Duration::from_millis(2));
        }
        assert!(count > 1);
        eprintln!(
            "native={native} first {:?}, {count} packets, {bytes} pixel bytes, elapsed {:?}",
            first.unwrap(),
            start.elapsed()
        );
        if native {
            assert!(player.pause(true));
            let generation = player.seek(1000).unwrap();
            let start = Instant::now();
            loop {
                assert!(start.elapsed() < Duration::from_secs(5));
                if let Some(packet) = player.take().unwrap() {
                    assert_eq!(packet.status.generation, generation);
                    if packet.status.paused {
                        assert!(packet.status.position.abs_diff(1000) < 110);
                        break;
                    }
                }
                thread::sleep(Duration::from_millis(2));
            }
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "requires a macOS GPU, libmpv and a moving clip longer than 3s"]
fn native_playing_seeks() {
    let clip = std::env::var_os("OXY_VIDEO_FIXTURE").unwrap();
    let player = Playback::open_native(Path::new(&clip)).unwrap();
    let next = |generation, min_position| {
        let start = Instant::now();
        loop {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "generation {generation}"
            );
            if let Some(frame) = player.take().unwrap() {
                let s = frame.status;
                assert_eq!(s.generation, generation);
                assert!(frame.surface.is_some() && !s.paused && !s.ended);
                if s.position >= min_position {
                    return s;
                }
            }
            thread::sleep(Duration::from_millis(1));
        }
    };
    assert!(next(0, 150).duration > 3000);
    for burst in [false, true] {
        let mut samples = Vec::new();
        for i in 0..30 {
            if burst {
                player.seek(1850).unwrap();
                thread::sleep(Duration::from_millis(12));
                player.seek(550).unwrap();
                thread::sleep(Duration::from_millis(12));
            }
            let target = 250 + (i * 787) % 2140;
            let start = Instant::now();
            let generation = player.seek(target).unwrap();
            let first = next(generation, 0);
            samples.push(start.elapsed());
            assert!(
                first.position.abs_diff(target) < 110,
                "{target} -> {first:?}"
            );
            next(generation, first.position + 100);
        }
        samples.sort_unstable();
        eprintln!(
            "playing burst={burst} median {:?}, P95 {:?}",
            (samples[14] + samples[15]) / 2,
            samples[28]
        );
    }
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "requires libmpv, a macOS GPU and a moving gallery clip"]
fn native_gallery_switch() {
    use oxy_core::{playback::VideoSession, runtime::CoreRuntime};
    let runtime = CoreRuntime::default();
    let clip = std::env::var_os("OXY_VIDEO_FIXTURE").unwrap();
    let alternate = std::env::var_os("OXY_VIDEO_ALTERNATE").unwrap_or_else(|| clip.clone());
    let sources =
        [clip, alternate].map(|path| oxy_core::files::observe_file(Path::new(&path)).unwrap());
    let mut active = None;
    for source in sources.iter().cycle().take(6) {
        let path = &source.canonical_path;
        let started = Instant::now();
        let session = VideoSession::open_gallery(
            &runtime,
            &Default::default(),
            path.clone(),
            path.parent().unwrap().into(),
            source.size_bytes,
            source.modified_at_ms,
        )
        .unwrap();
        drop(active.take());
        let first = loop {
            let state = session.state().unwrap();
            if state.width > 0 {
                eprintln!(
                    "gallery first surface {:?}, {} × {}",
                    started.elapsed(),
                    state.width,
                    state.height
                );
                assert!(state.muted);
                assert_eq!(state.name, path.file_name().unwrap().to_string_lossy());
                break state.position_ms;
            }
            assert!(started.elapsed() < Duration::from_secs(12));
            thread::sleep(Duration::from_millis(2));
        };
        let playing = Instant::now();
        while session.state().unwrap().position_ms <= first {
            assert!(
                playing.elapsed() < Duration::from_secs(3),
                "playback stalled"
            );
            thread::sleep(Duration::from_millis(5));
        }
        active = Some(session);
    }
    drop(active);
    assert!(runtime.shutdown(Duration::from_secs(5)));
}
