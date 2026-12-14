use crate::app::services::{Request, Selection};
use gpui::RenderImage;
use image::{Frame, RgbaImage};
use oxy_core::{
    OxyApp,
    contracts::{ImageProjection, MediaSatisfaction, PreviewPriority},
    resources::service::PreviewInput,
};
use std::{
    sync::{Arc, mpsc::Receiver},
    time::{Duration, Instant},
};

pub struct Photo {
    pub image: Arc<RenderImage>,
    pub size: (u32, u32),
    pub bytes: u64,
    pub ready: Duration,
    pub pixels: Duration,
}

pub fn load(
    app: &OxyApp,
    events: &Receiver<Box<ImageProjection>>,
    request: &Request,
    selection: &Selection,
) -> Result<Photo, String> {
    let check = || {
        if selection.current(request.id) && !app.runtime.is_stopping() {
            Ok(())
        } else {
            Err("Selection superseded")
        }
    };
    check()?;
    let asset = app
        .files
        .get_asset(&request.path)
        .map_err(|e| e.to_string())?;
    check()?;
    let started = Instant::now();
    let level = request.level;
    let request_id = request.key();
    let prepared = app.resource_service.prepare_preview(PreviewInput {
        request_id: request_id.clone(),
        path: asset.path,
        level,
        priority: PreviewPriority::Loupe,
        rank: 0,
        cross_folder: false,
    })?;
    let projection = app.resource_service.resolve_preview(prepared)?;
    let mut result = projection.result.as_ref().ok_or("Missing preview")?;
    let upgrade;
    if result.satisfaction == Some(MediaSatisfaction::Interim) {
        if let Some(resource) = &result.resource {
            app.media_resources.release(&resource.resource_id);
        }
        upgrade = await_upgrade(events, &projection).inspect_err(|_| {
            app.resource_service
                .cancel_preview(projection.path.clone(), level, &request_id);
        })?;
        result = upgrade.result.as_ref().ok_or("Missing upgraded preview")?;
    }
    let ready = started.elapsed();
    let key = &result
        .resource
        .as_ref()
        .ok_or("Missing media resource")?
        .resource_id;
    let registry = &app.media_resources;
    // Transfer the UI lease to a read lease before any fallible conversion.
    let lease = registry.resolve(key);
    registry.release(key);
    let lease = lease.ok_or("Preview expired")?;
    check()?;
    let bytes = registry.materialize(&lease).map_err(|e| e.to_string())?;
    drop(lease);
    check()?;
    let began = Instant::now();
    let pixels = oxy_media::preview_pixels(&bytes, result.geometry).map_err(|e| e.to_string())?;
    check()?;
    Ok(Photo {
        size: pixels.dimensions(),
        bytes: asset.size_bytes,
        image: drawable(pixels),
        ready,
        pixels: began.elapsed(),
    })
}

fn await_upgrade(
    events: &Receiver<Box<ImageProjection>>,
    first: &ImageProjection,
) -> Result<Box<ImageProjection>, String> {
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        let projection = events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|e| format!("Waiting for stable preview: {e}"))?;
        if projection.path != first.path
            || projection.level != first.level
            || projection.source_revision != first.source_revision
            || projection.valid_at != first.valid_at
            || projection.state_revision <= first.state_revision
        {
            continue;
        }
        if let Some(error) = projection.error {
            return Err(error);
        }
        if projection
            .result
            .as_ref()
            .is_some_and(|result| result.satisfaction == Some(MediaSatisfaction::Satisfied))
        {
            return Ok(projection);
        }
    }
}

pub fn drawable(mut pixels: RgbaImage) -> Arc<RenderImage> {
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Arc::new(RenderImage::new([Frame::new(pixels)]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::services::Services;
    use oxy_core::{AppPaths, contracts::RenderLevel};

    #[test]
    fn gpui_requires_bgra() {
        let image = drawable(RgbaImage::from_pixel(1, 1, image::Rgba([120, 80, 40, 200])));
        assert_eq!(image.as_bytes(0).unwrap(), &[40, 80, 120, 200]);
    }

    #[test]
    fn core_preview_round_trip_and_shutdown() {
        let _registry = crate::app::services::isolate_preview_registry();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.jpg");
        image::RgbImage::from_pixel(800, 600, image::Rgb([202, 100, 25]))
            .save(&path)
            .unwrap();
        let (app, events) = OxyApp::open(AppPaths::from_roots(
            dir.path().join("data"),
            dir.path().join("cache"),
        ))
        .unwrap();
        let app = Arc::new(app);
        let (updates, _) = async_channel::bounded(1);
        let services = Services::start(Arc::clone(&app), events, updates).unwrap();
        for id in 0..3 {
            let photo = services
                .preview(Request::new(id, path.clone()))
                .recv_blocking()
                .unwrap()
                .unwrap();
            assert_eq!(photo.size, (800, 600));
            let bytes = photo.image.as_bytes(0).unwrap();
            assert!(bytes[2] > bytes[1] && bytes[1] > bytes[0]);
            let stats = app.media_resources.stats();
            assert_eq!((stats.ui_leased, stats.read_leased), (0, 0));
        }
        assert!(app.shutdown(Duration::from_secs(3)));
        assert!(
            services
                .preview(Request::new(4, path))
                .recv_blocking()
                .is_err()
        );
    }

    #[test]
    fn upgrade_ignores_other_sources_and_old_revisions() {
        use oxy_core::contracts::ResourceLoadStatus;
        let first = ImageProjection {
            path: "photo.HIF".into(),
            source_revision: "current".into(),
            state_revision: 10,
            valid_at: 7,
            status: ResourceLoadStatus::Ready,
            level: RenderLevel::Preview,
            result: None,
            error: None,
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let send = |revision, valid_at, source: &str, error: &str| {
            tx.send(Box::new(ImageProjection {
                state_revision: revision,
                source_revision: source.into(),
                valid_at,
                status: ResourceLoadStatus::Error,
                error: Some(error.into()),
                ..first.clone()
            }))
            .unwrap();
        };
        send(11, 6, "current", "old request");
        send(12, 7, "other", "old source");
        send(9, 7, "current", "old state");
        send(13, 7, "current", "current error");
        assert_eq!(await_upgrade(&rx, &first).unwrap_err(), "current error");
    }
}
