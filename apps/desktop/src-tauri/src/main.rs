#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--check-video-runtime")
    {
        if let Err(error) = oxy_media::video::check_runtime() {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }
    oxyviewer_lib::run();
}
