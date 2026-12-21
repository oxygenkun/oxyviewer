//! Standalone WebView2/WKWebView/WebKitGTK transport probe. No app profile,
//! invoke handler, filesystem URL or production capabilities.
use oxy_core::playback::Playback;
use oxy_media::video::HEADER_BYTES;
use std::sync::Arc;
use tauri::{
    WebviewUrl, WebviewWindowBuilder,
    http::{Method, Response},
};

fn reply(code: u16, body: Vec<u8>) -> Response<Vec<u8>> {
    Response::builder()
        .status(code)
        .header("Cache-Control", "no-store")
        .header("Content-Type", "application/octet-stream")
        .body(body)
        .unwrap()
}

fn request(player: &Playback, method: &Method, path: &str) -> Response<Vec<u8>> {
    if method == Method::GET && path == "/index.html" {
        return Response::builder()
            .header("Content-Type", "text/html; charset=utf-8")
            .header("Content-Security-Policy", "default-src 'none'; connect-src 'self' oxy-probe:; style-src 'unsafe-inline'; script-src 'unsafe-inline'")
            .body(include_bytes!("video.html").to_vec()).unwrap();
    }
    if method == Method::GET && path == "/frame" {
        return match player.take() {
            Ok(Some(packet)) => {
                let mut bytes = Vec::with_capacity(packet.pixels.len() + HEADER_BYTES);
                packet
                    .status
                    .write_frame(&mut bytes, &packet.pixels)
                    .unwrap();
                reply(200, bytes)
            }
            Ok(None) => reply(204, vec![]),
            Err(error) => reply(500, error.into_bytes()),
        };
    }
    if method != Method::POST {
        return reply(404, vec![]);
    }
    let accepted = match path {
        "/pause" => player.pause(true),
        "/play" => player.pause(false),
        "/mute" => player.mute(true),
        "/unmute" => player.mute(false),
        _ => {
            if let Some(ms) = path.strip_prefix("/seek/").and_then(|v| v.parse().ok()) {
                return match player.seek(ms) {
                    Some(generation) => reply(200, generation.to_string().into_bytes()),
                    None => reply(503, vec![]),
                };
            }
            let Some(volume) = path.strip_prefix("/volume/").and_then(|v| v.parse().ok()) else {
                return reply(404, vec![]);
            };
            player.volume(volume)
        }
    };
    reply(if accepted { 204 } else { 503 }, vec![])
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let player = Arc::new(Playback::from_example_args()?);
    let session = Arc::downgrade(&player);
    let mut context = tauri::generate_context!();
    context.config_mut().app.windows.clear();
    let app = tauri::Builder::default()
        .register_asynchronous_uri_scheme_protocol("oxy-probe", move |ctx, req, responder| {
            if ctx.webview_label() != "video-probe" {
                responder.respond(reply(403, vec![]));
                return;
            }
            let Some(player) = session.upgrade() else {
                responder.respond(reply(410, vec![]));
                return;
            };
            tauri::async_runtime::spawn_blocking(move || {
                responder.respond(request(&player, req.method(), req.uri().path()));
            });
        })
        .setup(|app| {
            let url = if cfg!(windows) {
                "http://oxy-probe.localhost/index.html"
            } else {
                "oxy-probe://localhost/index.html"
            };
            WebviewWindowBuilder::new(app, "video-probe", WebviewUrl::External(url.parse()?))
                .title("OxyViewer · Video · Tauri")
                .incognito(true)
                .on_navigation(move |target| target.as_str() == url)
                .inner_size(960., 600.)
                .min_inner_size(620., 340.)
                .build()?;
            Ok(())
        })
        .build(context)?;
    let code = app.run_return(|_, _| {});
    drop(player);
    if code != 0 {
        return Err(format!("video window exited with code {code}").into());
    }
    Ok(())
}
