//! Standalone WebView2/WKWebView/WebKitGTK transport probe. No app profile,
//! invoke handler, filesystem URL or production capabilities.
use oxy_core::playback::Playback;
use oxy_media::video::{Status, Transfer};
use std::sync::Arc;
use tauri::{
    WebviewUrl, WebviewWindowBuilder,
    http::{Method, Response},
};

// Only this WebGL example needs a wire representation.
fn encode(status: Status, pixels: &[u8]) -> Vec<u8> {
    const HEADER_BYTES: usize = 44;
    let size = pixels.len();
    let flags = u8::from(status.paused)
        | (u8::from(status.muted) << 1)
        | (u8::from(status.ended) << 2)
        | (u8::from(status.hardware) << 3)
        | match status.transfer {
            Transfer::Other => 0,
            Transfer::Pq => 16,
            Transfer::Hlg => 32,
        };
    let mut header = [0; HEADER_BYTES];
    header[..3].copy_from_slice(b"OV2");
    header[3] = flags;
    header[4..8].copy_from_slice(&(size as u32).to_le_bytes());
    header[8..16].copy_from_slice(&status.generation.to_le_bytes());
    header[16..24].copy_from_slice(&status.position.to_le_bytes());
    header[24..32].copy_from_slice(&status.duration.to_le_bytes());
    header[32..36].copy_from_slice(&status.layout.width.to_le_bytes());
    header[36..40].copy_from_slice(&status.layout.height.to_le_bytes());
    header[40..44].copy_from_slice(&status.layout.aspect.to_le_bytes());
    let mut bytes = Vec::with_capacity(HEADER_BYTES + size);
    bytes.extend_from_slice(&header);
    bytes.extend_from_slice(pixels);
    bytes
}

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
            Ok(Some(packet)) => reply(200, encode(packet.status, &packet.pixels)),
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
