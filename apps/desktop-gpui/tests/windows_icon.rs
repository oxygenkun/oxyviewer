#![cfg(windows)]

use windows::{
    Win32::{
        System::LibraryLoader::{LOAD_LIBRARY_AS_DATAFILE, LoadLibraryExW},
        UI::WindowsAndMessaging::LoadIconW,
    },
    core::{HSTRING, Owned, PCWSTR},
};

#[test]
fn gpui_can_load_window_icon_from_executable() {
    let exe = HSTRING::from(env!("CARGO_BIN_EXE_oxyviewer-gpui"));
    // SAFETY: The path is nul-terminated. We own the data-only mapping until drop.
    let module = unsafe {
        Owned::new(LoadLibraryExW(&exe, None, LOAD_LIBRARY_AS_DATAFILE).expect("map GPUI binary"))
    };
    // SAFETY: Win32 interprets 1 as an integer resource ID (MAKEINTRESOURCEW).
    // The module stays mapped for the call and Windows owns the shared icon.
    unsafe { LoadIconW(Some((*module).into()), PCWSTR(1 as _)) }
        .expect("GPUI expects an icon at resource ID 1");
}
