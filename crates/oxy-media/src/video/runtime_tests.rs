//! Playback checks against the staged dynamic libraries. Generate a
//! small Y4M stream locally, without ffmpeg, network input or user state.
use super::*;
use crate::decode_control::DecodePriority;

fn clip(luma: u8) -> (tempfile::TempDir, crate::source::FileObservation) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("本地 test.y4m");
    let mut video = b"YUV4MPEG2 W640 H360 F24:1 Ip A1:1 C420jpeg\n".to_vec();
    for i in 0..48 {
        video.extend_from_slice(b"FRAME\n");
        video.extend(std::iter::repeat_n(luma + i * 2, 640 * 360));
        video.extend(std::iter::repeat_n(128, 640 * 180));
    }
    std::fs::write(&path, video).unwrap();
    (dir, crate::source::observe_file(&path).unwrap())
}

#[test]
fn rejects_replaced_file_before_loading_mpv() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("selection.mp4");
    std::fs::write(&path, b"original").unwrap();
    let source = crate::source::observe_file(&path).unwrap();
    std::fs::write(path, b"replacement").unwrap();
    let (_commands, input) = mpsc::channel();
    let (tx, rx) = mpsc::channel();
    let _decoder = Decoder::start(&source, input, OutputTarget::Pixels, move |result| {
        tx.send(result.err()).unwrap();
    })
    .unwrap();
    let error = rx.recv_timeout(Duration::from_secs(3)).unwrap().unwrap();
    assert!(error.to_string().contains("source changed"), "{error}");
}

#[test]
#[ignore = "requires a prepared video runtime"]
fn concurrent_posters_use_independent_streams() {
    let (_first, dark) = clip(32);
    let (_second, bright) = clip(150);
    thread::scope(|scope| {
        fn decode(source: &crate::source::FileObservation) -> u8 {
            poster(source, DecodePriority::Visible, || false)
                .unwrap()
                .pixels[0]
        }
        let a = scope.spawn(|| decode(&dark));
        let b = scope.spawn(|| decode(&bright));
        assert!(a.join().unwrap() < 80);
        assert!(b.join().unwrap() > 120);
    });
}

#[test]
#[ignore = "requires a prepared video runtime"]
fn packaged_poster() {
    let (_dir, source) = clip(32);
    let frame = poster(&source, DecodePriority::Visible, || false).unwrap();
    assert_eq!(
        (frame.status.layout.width, frame.status.layout.height),
        (512, 288)
    );
    assert_eq!(frame.pixels.len(), 512 * 288 * 4);
    assert!(frame.status.muted);
}

#[cfg(any(target_os = "linux", windows))]
#[test]
#[ignore = "requires a native desktop and a prepared video runtime"]
fn embedded_playback() {
    use raw_window_handle::RawWindowHandle;
    #[cfg(target_os = "linux")]
    let parent = {
        use x11rb::connection::Connection;
        let (x, screen) = x11rb::connect(None).unwrap();
        RawWindowHandle::Xlib(raw_window_handle::XlibWindowHandle::new(
            x.setup().roots[screen].root.into(),
        ))
    };
    #[cfg(windows)]
    use windows_sys::Win32::UI::HiDpi::*;
    #[cfg(windows)]
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    #[cfg(windows)]
    // SAFETY: scope the desktop host's DPI mode to the test thread.
    let previous_dpi =
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    #[cfg(windows)]
    let parent = {
        // SAFETY: test thread owns this temporary top-level STATIC window
        // and pumps its messages until playback ends.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE,
                windows_sys::w!("STATIC"),
                std::ptr::null(),
                WS_POPUP | WS_VISIBLE,
                260,
                170,
                480,
                270,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        };
        RawWindowHandle::Win32(raw_window_handle::Win32WindowHandle::new(
            std::num::NonZeroIsize::new(hwnd as isize).unwrap(),
        ))
    };
    let (_dir, source) = clip(32);
    let stage = Presentation::new().unwrap();
    stage.attach(parent, [0., 0., 480., 270.], 1., None);
    let window = stage.window().unwrap().unwrap();
    #[cfg(target_os = "linux")]
    let id = window.id();
    let (commands, input) = mpsc::channel();
    let (tx, rx) = mpsc::channel();
    let decoder = Decoder::start(
        &source,
        input,
        OutputTarget::Window(window),
        move |packet| {
            let _ = tx.send(packet);
        },
    )
    .unwrap();
    let start = Instant::now();
    let mut pause_requested = false;
    let mut seek_requested = false;
    loop {
        #[cfg(windows)]
        // SAFETY: pump only messages queued to this test thread.
        unsafe {
            let mut msg = std::mem::zeroed();
            while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        assert!(start.elapsed() < Duration::from_secs(15), "no video clock");
        if let Ok(packet) = rx.recv_timeout(Duration::from_millis(10)) {
            let packet = packet.unwrap();
            assert!(packet.pixels.is_empty());
            assert_eq!(
                (packet.status.layout.width, packet.status.layout.height),
                (640, 360)
            );
            let status = packet.status;
            if !pause_requested && status.position > 100 {
                commands.send(Control::Pause(true)).unwrap();
                pause_requested = true;
            } else if pause_requested && status.paused && !seek_requested {
                commands
                    .send(Control::Seek {
                        generation: 1,
                        ms: 1000,
                    })
                    .unwrap();
                seek_requested = true;
            } else if status.generation == 1 {
                assert!(status.paused);
                assert!(status.position.abs_diff(1000) < 100);
                break;
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        use x11rb::protocol::xproto::{ConnectionExt, ImageFormat};
        let (x, _) = x11rb::connect(None).unwrap();
        // Verify an actual EGL swap, not just advancement of the audio clock.
        let start = Instant::now();
        loop {
            let pixel = x
                .get_image(ImageFormat::Z_PIXMAP, id.get(), 240, 135, 1, 1, u32::MAX)
                .unwrap()
                .reply()
                .unwrap();
            if pixel.data.iter().take(3).all(|&v| v > 40) {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(2), "black stage");
            thread::sleep(Duration::from_millis(15));
        }
    }
    #[cfg(windows)]
    {
        let RawWindowHandle::Win32(host) = parent else {
            unreachable!()
        };
        // SAFETY: the test owns this live host. DComp must not create a
        // playback child, even when libmpv uses its software decoder.
        unsafe {
            assert!(GetWindow(host.hwnd.get() as _, GW_CHILD).is_null());
        }
    }
    stage.attach(
        parent,
        [0., 0., 480., 270.],
        1.,
        Some([12., 170., 456., 80.]),
    );
    #[cfg(windows)]
    {
        let stage_window = stage.window().unwrap().unwrap();
        while stage_window.pixels().is_none() {
            assert!(
                start.elapsed() < Duration::from_secs(15),
                "toolbar redraw failed"
            );
            if let Ok(packet) = rx.recv_timeout(Duration::from_millis(15)) {
                packet.unwrap();
            }
        }
        let (luma, alpha) = stage_window.pixels().unwrap();
        assert!(luma > 40, "black frame after seek");
        assert_eq!(alpha, 0, "video obscures controls");
        while let Ok(packet) = rx.try_recv() {
            packet.unwrap();
        }
    }
    stage.attach(parent, [0., 0., 480., 270.], 1., None);
    stage.attach(parent, [0.; 4], 1., None);
    stage.attach(parent, [0., 0., 320., 180.], 1., None);
    #[cfg(target_os = "linux")]
    assert_eq!(stage.window().unwrap().unwrap().id(), id);
    #[cfg(windows)]
    loop {
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "paused resize failed"
        );
        if let Ok(packet) = rx.recv_timeout(Duration::from_millis(20)) {
            let frame = packet.unwrap();
            assert!(frame.status.paused && frame.pixels.is_empty());
            break;
        }
    }
    drop(commands);
    drop(decoder);
    drop(stage);
    #[cfg(windows)]
    if let RawWindowHandle::Win32(parent) = parent {
        // SAFETY: created above on this thread, also destroys its children.
        unsafe {
            DestroyWindow(parent.hwnd.get() as _);
            SetThreadDpiAwarenessContext(previous_dpi);
        }
    }
}
