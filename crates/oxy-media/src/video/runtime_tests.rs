//! Opt-in release checks against the exact packaged executable. Generate a
//! small Y4M stream locally, without ffmpeg, network input or user state.
use super::*;

fn clip() -> (tempfile::TempDir, crate::source::FileObservation) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("本地 test.y4m");
    let mut video = b"YUV4MPEG2 W640 H360 F24:1 Ip A1:1 C420jpeg\n".to_vec();
    for i in 0..48 {
        video.extend_from_slice(b"FRAME\n");
        video.extend(std::iter::repeat_n(32 + i * 4, 640 * 360));
        video.extend(std::iter::repeat_n(128, 640 * 180));
    }
    std::fs::write(&path, video).unwrap();
    (dir, crate::source::observe_file(&path).unwrap())
}

#[test]
#[ignore = "requires OXY_VIDEO_HELPER pointing at a packaged runtime"]
fn packaged_poster() {
    let (_dir, source) = clip();
    let helper = std::env::var_os("OXY_VIDEO_HELPER").unwrap();
    let frame = poster(Path::new(&helper), &source, || false).unwrap();
    assert_eq!(
        (frame.status.layout.width, frame.status.layout.height),
        (512, 288)
    );
    assert_eq!(frame.pixels.len(), 512 * 288 * 4);
    assert!(frame.status.muted);
}

#[cfg(any(target_os = "linux", windows))]
#[test]
#[ignore = "requires a native desktop and OXY_VIDEO_HELPER"]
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
        // and pumps its messages until the helper exits.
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
    let (_dir, source) = clip();
    let helper = std::env::var_os("OXY_VIDEO_HELPER").unwrap();
    let stage = Presentation::new().unwrap();
    stage.attach(parent, [0., 0., 480., 270.], 1.);
    let id = stage.window_id().unwrap().unwrap();
    let (commands, input) = mpsc::channel();
    let (tx, rx) = mpsc::channel();
    let process = Process::start(
        Path::new(&helper),
        &source,
        input,
        OutputTarget::Window(id),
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
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{HWND, RECT};
        // SAFETY: the test still owns the stage and its live playback process.
        // Compare screen coordinates before a resize can mask initial placement.
        unsafe {
            let stage = id.get() as usize as HWND;
            let player = GetWindow(stage, GW_CHILD);
            let bounds = |window| {
                let mut rect = RECT::default();
                assert_ne!(GetWindowRect(window, &mut rect), 0);
                (rect.left, rect.top, rect.right, rect.bottom)
            };
            assert_eq!(bounds(player), bounds(stage));
            assert_ne!(
                AreDpiAwarenessContextsEqual(
                    GetWindowDpiAwarenessContext(player),
                    GetWindowDpiAwarenessContext(stage),
                ),
                0
            );
        }
    }
    stage.attach(parent, [0.; 4], 1.);
    stage.attach(parent, [0., 0., 320., 180.], 1.);
    assert_eq!(stage.window_id().unwrap(), Some(id));
    drop(commands);
    drop(process);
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
