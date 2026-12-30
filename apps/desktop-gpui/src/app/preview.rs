use crate::app::services::{Request, Selection};
use crate::loupe::warm::recent;
use gpui::RenderImage;
use image::RgbaImage;
use oxy_core::{
    OxyApp,
    contracts::ImageProjection,
    resources::{diagnostics::LoupeStage, service::PreparedPreview},
};
use std::{
    sync::{Arc, mpsc::Receiver},
    time::{Duration, Instant},
};

pub struct Photo {
    pub image: Arc<RenderImage>,
    pub size: (u32, u32),
    pub display_size: Option<oxy_media::ImageDimensions>,
    pub bytes: u64,
    pub ready: Duration,
    pub pixels: Duration,
    pub reused: bool,
    #[cfg(feature = "quality-check")]
    pub diagnostics: Option<oxy_media::types::PreviewDiagnostics>,
}

pub struct PageRequest {
    pub tx: async_channel::Sender<EarlyPage>,
    pub needs_base: bool,
    pub standalone: bool,
}

// This only advances the ordinary Full request. The camera preview and
// Full may be different renditions, so never send pixels or a lease here.
pub struct RawZoom {
    pub(super) source: recent::Identity,
    pub(super) recent: recent::Selection,
    pub(super) bytes: usize,
}

pub enum EarlyPage {
    Interim {
        image: Arc<RenderImage>,
        size: (u32, u32),
        original: bool,
    },
    Paged {
        source: Arc<oxy_media::LargeJpeg>,
        interim: Option<Arc<RenderImage>>,
    },
    Prefetched,
    Original,
    Raw(Box<RawZoom>),
}

pub fn load(
    app: &OxyApp,
    events: &Receiver<Box<ImageProjection>>,
    request: &Request,
    selection: &Selection,
    prepared: PreparedPreview,
    recent: recent::Selection,
    page: Option<PageRequest>,
) -> Result<Photo, String> {
    let check = || {
        if selection.current(request.id) && !app.runtime.is_stopping() {
            Ok(())
        } else {
            Err("Selection superseded")
        }
    };
    check()?;
    recent.prepare_load();
    let started = Instant::now();
    let projection = app
        .resource_service
        .resolve_loupe_base(request, prepared, events)?;
    let result = projection.result.as_ref().ok_or("Missing preview")?;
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
    selection.check_base(request.id, &projection)?;
    if app.runtime.is_stopping() {
        return Err("Selection superseded".into());
    }
    let display_size = oxy_core::resources::service::HeifBase::preview_display_size(result);
    let identity = recent::Identity::from_projection(&projection);
    if let Some(preview) = identity.as_ref().and_then(|key| recent.get(key)) {
        let began = Instant::now();
        lease.validate_current().map_err(|e| e.to_string())?;
        check()?;
        let pixels = preview.pixels.unpack();
        check()?;
        if recent.current() {
            return Ok(Photo {
                size: pixels.dimensions(),
                display_size,
                bytes: preview.source_bytes,
                image: Arc::new(RenderImage::new([image::Frame::new(pixels)])),
                ready,
                pixels: began.elapsed(),
                reused: true,
                #[cfg(feature = "quality-check")]
                diagnostics: None,
            });
        }
    }
    // Only a verified original has the same length as the selected file.
    // Its read lease already validates the file, so avoid probing both
    // the photo and its sidecar again just to display the byte count.
    let original = result.path == request.path
        && result.image_facts.as_ref().is_some_and(|facts| {
            facts.byte_integrity == oxy_media::types::ByteIntegrity::SourceFile
        })
        && matches!(&lease.payload, oxy_media::ResourcePayload::File(path) if *path == request.path);
    let source_bytes = if original {
        None
    } else {
        Some(
            app.files
                .get_asset(&request.path)
                .map_err(|e| e.to_string())?
                .size_bytes,
        )
    };
    check()?;
    let cancelled = || check().is_err();
    LoupeStage::BaseReadStarted.record(request.id);
    let bytes = app
        .resource_service
        .materialize_loupe(registry, &lease, cancelled)
        .map_err(|e| e.to_string())?;
    LoupeStage::BaseBytesReady.record(request.id);
    drop(lease);
    check()?;
    let source_bytes = source_bytes.unwrap_or(bytes.len() as u64);
    let began = Instant::now();
    let bytes = Arc::new(bytes);
    // A cold RAW with a validated camera preview can offer a timing hint
    // while Fit is converting. A JPEG original can also share its bytes.
    let reduced = if let Some(page) = &page
        && request.level == oxy_media::types::RenderLevel::Preview
    {
        if bytes.starts_with(&[0xff, 0xd8, 0xff])
            && !recent.has_prefetched(&request.path)
            && let Some(bytes) = request.raw_zoom_bytes(result, bytes.capacity())
            && bytes <= recent.available()
            && let Some(source) = recent::Identity::from_projection(&projection)
        {
            let _ = page.tx.try_send(EarlyPage::Raw(Box::new(RawZoom {
                source,
                recent: recent.clone(),
                bytes,
            })));
        }
        None
    } else if let Some(page) = &page
        && result.kind == oxy_media::types::PreviewKind::Original
        && oxy_media::LargeJpeg::needed(&bytes)
        && let Ok(source) = oxy_media::LargeJpeg::open_shared(Arc::clone(&bytes), result.geometry)
    {
        check()?;
        let interim = if page.needs_base {
            source.interim_base(cancelled).map(drawable)
        } else {
            None
        };
        check()?;
        let source = Arc::new(source);
        LoupeStage::PageSourceReady.record(request.id);
        let _ = page.tx.try_send(EarlyPage::Paged {
            source: Arc::clone(&source),
            interim,
        });
        source.reduced_base(cancelled)
    } else {
        if let Some(page) = page
            && result.kind == oxy_media::types::PreviewKind::Original
            && result.width.max(result.height) >= 4096
            && result.geometry.is_none()
        {
            let size = (result.width, result.height);
            // The filmstrip can deliver the selected thumbnail after selection.
            // The viewer checks for pixels again before consuming the hint.
            let can_show_thumbnail = !page.needs_base || !page.standalone;
            let can_overlap = |interim_bytes| {
                request.can_overlap_jpeg(
                    result.width,
                    result.height,
                    bytes.capacity(),
                    interim_bytes,
                    recent.available(),
                )
            };
            // Bind every hint to the validated Fit source. Full still takes
            // its own lease and checks the revision even after the bytes expire.
            let share_original = || {
                recent::Identity::from_projection(&projection)
                    .is_some_and(|key| selection.prepare_zoom(request.id, key, Some(&bytes)))
            };
            if page.standalone
                && page.needs_base
                && let Some(pixels) = oxy_media::jpeg_interim_base(&bytes, size, cancelled)
            {
                check()?;
                let _ = page.tx.try_send(EarlyPage::Interim {
                    original: can_overlap(pixels.as_raw().capacity()) && share_original(),
                    image: drawable(pixels),
                    size,
                });
            } else {
                let ready = recent.has_prefetched(&request.path);
                let hint = if !ready && can_overlap(0) {
                    Some(EarlyPage::Original)
                } else if can_show_thumbnail && (ready || recent.finishing_prefetch(&request.path))
                {
                    // A digest may finish during the thumbnail draw. Only
                    // recheck the cache on the existing frame callback.
                    Some(EarlyPage::Prefetched)
                } else {
                    None
                };
                if let Some(hint) = hint
                    && share_original()
                {
                    let _ = page.tx.try_send(hint);
                }
            }
        }
        None
    };
    let pixels = reduced
        .unwrap_or_else(|| {
            // Do not compete with the Full worker or a neighbor decode
            // that can hand the selected photo straight to that worker.
            let waiting_for_fit = || {
                result.kind == oxy_media::types::PreviewKind::Original
                    && !recent.finishing_prefetch(&request.path)
                    && selection.waiting_for_fit(request.id)
            };
            oxy_media::selected_preview_pixels(
                &bytes,
                result.geometry,
                waiting_for_fit,
                cancelled,
                |stage| LoupeStage::jpeg_fit(request.id, stage),
            )
        })
        .map_err(|e| e.to_string())?;
    drop(bytes);
    check()?;
    let frame = oxy_media::into_bgra_frame(pixels);
    if let Some(key) = identity {
        recent.remember(key, &frame, source_bytes);
    }
    check()?;
    Ok(Photo {
        size: frame.buffer().dimensions(),
        display_size,
        bytes: source_bytes,
        image: Arc::new(RenderImage::new([frame])),
        ready,
        pixels: began.elapsed(),
        reused: false,
        #[cfg(feature = "quality-check")]
        diagnostics: result.diagnostics.clone(),
    })
}

pub fn drawable(pixels: RgbaImage) -> Arc<RenderImage> {
    Arc::new(RenderImage::new([oxy_media::into_bgra_frame(pixels)]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::services::Services;
    use oxy_core::AppPaths;

    #[test]
    fn gpui_requires_bgra() {
        let image = drawable(RgbaImage::from_pixel(1, 1, image::Rgba([120, 80, 40, 200])));
        assert_eq!(image.as_bytes(0).unwrap(), &[40, 80, 120, 200]);
    }

    #[test]
    #[ignore = "requires DSC00449.HIF and a native HEIF decoder"]
    fn stable_heif_preview_reuses_exact_pixels_until_clear() {
        let _registry = crate::app::services::isolate_preview_registry();
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/DSC00449.HIF")
            .canonicalize()
            .unwrap();
        let profile = crate::app::profile::Profile::new(true).unwrap();
        let (app, events) = OxyApp::open(profile.paths()).unwrap();
        let services = Services::start(Arc::new(app), events, async_channel::bounded(1).0).unwrap();
        let load = |id| {
            services
                .preview(Request::new(id, path.clone()))
                .recv_blocking()
                .unwrap()
                .unwrap()
        };
        let first = load(1);
        assert!(!first.reused);
        assert_eq!(first.bytes, path.metadata().unwrap().len());
        assert!(first.size.1 >= 4095);
        let second = load(2);
        assert!(second.reused);
        assert_eq!(second.bytes, first.bytes);
        assert_eq!(second.size, first.size);
        assert_eq!(second.display_size, first.display_size);
        assert!(second.image.as_bytes(0).unwrap() == first.image.as_bytes(0).unwrap());
        services.warm.clear();
        assert!(!load(3).reused);
        assert!(services.core.shutdown(Duration::from_secs(5)));
    }

    #[test]
    #[ignore = "requires the local Nikon Z50 JPEG"]
    fn standalone_jpeg_interim_yields_to_fit_and_is_not_cached() {
        let _registry = crate::app::services::isolate_preview_registry();
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/cameras/nikon_z50.JPG")
            .canonicalize()
            .unwrap();
        let profile = crate::app::profile::Profile::new(true).unwrap();
        let (app, events) = OxyApp::open(profile.paths()).unwrap();
        let services = Services::start(Arc::new(app), events, async_channel::bounded(1).0).unwrap();
        for id in 1..=4 {
            if id > 2 {
                services.warm.clear();
            }
            let display = services.open(
                Request::new(id, path.clone()),
                Some(oxy_core::resources::service::LoupeOptions {
                    has_thumbnail: id == 3,
                    standalone: id != 4,
                    ..Default::default()
                }),
            );
            let page = display.page.unwrap().recv_blocking();
            if id == 1 {
                let Ok(EarlyPage::Interim {
                    image,
                    size,
                    original,
                }) = page
                else {
                    panic!("expected an upright interim image");
                };
                assert!(original);
                assert_eq!(size, (3712, 5568));
                assert_eq!(image.as_bytes(0).unwrap().len(), 540 * 810 * 4);
                let previous = Arc::downgrade(&image);
                drop(image);
                assert!(previous.upgrade().is_none());
            } else {
                assert!(!matches!(page, Ok(EarlyPage::Interim { .. })));
            }
            let photo = display.base.recv_blocking().unwrap().unwrap();
            assert_eq!(photo.size, (2731, 4096));
            assert_eq!(photo.reused, id == 2);
            let stats = services.core.media_resources.stats();
            assert_eq!((stats.ui_leased, stats.read_leased), (0, 0));
        }
        // Model the grid moving on during undo, then a successful removal.
        // Only retire CPU pixels. The camera fixture stays in place.
        services.select_grid(Request::new(5, path.with_file_name("next.JPG")));
        assert_eq!(services.warm.retained_sample().0, (2731 * 4096 * 3, 0));
        services.warm.retire_hidden(&path);
        assert_eq!(services.warm.retained_sample().0, (0, 0));
        assert!(services.core.shutdown(Duration::from_secs(3)));
    }

    #[test]
    #[ignore = "requires the local GFX100 II camera JPEG"]
    fn gfx_interim_only_fills_a_missing_base_and_never_enters_recent() {
        let _registry = crate::app::services::isolate_preview_registry();
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/cameras/fujifilm_gfx_100_ii.JPG")
            .canonicalize()
            .unwrap();
        let profile = crate::app::profile::Profile::new(true).unwrap();
        let (app, events) = OxyApp::open(profile.paths()).unwrap();
        let services = Services::start(Arc::new(app), events, async_channel::bounded(1).0).unwrap();
        for id in 1..=3 {
            if id == 3 {
                services.warm.clear();
            }
            let display = services.open(
                Request::new(id, path.clone()),
                Some(oxy_core::resources::service::LoupeOptions {
                    has_thumbnail: id == 3,
                    ..Default::default()
                }),
            );
            let page = display.page.unwrap().recv_blocking();
            if id == 2 {
                assert!(page.is_err());
            } else {
                let EarlyPage::Paged { source, interim } = page.unwrap() else {
                    panic!("expected a paged original");
                };
                assert_eq!(source.dimensions(), (8736, 11648));
                assert_eq!(interim.is_some(), id == 1);
            }
            let photo = display.base.recv_blocking().unwrap().unwrap();
            assert_eq!(photo.size, (3072, 4096));
            assert_eq!(photo.bytes, path.metadata().unwrap().len());
            assert_eq!(photo.reused, id == 2);
            let stats = services.core.media_resources.stats();
            assert_eq!((stats.ui_leased, stats.read_leased), (0, 0));
        }
        assert!(services.core.shutdown(Duration::from_secs(5)));
    }

    #[test]
    #[ignore = "requires the Canon 1332.CR2 and 1382.CR2 fixtures"]
    fn raw_zoom_requires_a_missing_base_and_a_live_fit_generation() {
        use crate::loupe::full::Update;
        use oxy_core::resources::service::LoupeOptions;
        let _registry = crate::app::services::isolate_preview_registry();
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/cameras/1332.CR2")
            .canonicalize()
            .unwrap();
        let profile = crate::app::profile::Profile::new(true).unwrap();
        let (app, events) = OxyApp::open(profile.paths()).unwrap();
        let services = Services::start(Arc::new(app), events, async_channel::bounded(1).0).unwrap();
        for id in 1..=4 {
            let display = services.open(
                Request::new(id, path.clone()),
                Some(LoupeOptions {
                    has_thumbnail: id == 3,
                    standalone: id == 4,
                    ..Default::default()
                }),
            );
            if id < 3 {
                let EarlyPage::Raw(hint) = display.page.unwrap().recv_blocking().unwrap() else {
                    panic!("expected camera preview hint");
                };
                if id == 1 {
                    services.warm.clear();
                    assert!(!services.prepare_raw_zoom(id, *hint));
                } else {
                    assert!(services.prepare_raw_zoom(id, *hint));
                    let full = services.full();
                    assert!(matches!(
                        full.recv_blocking().unwrap(),
                        Update::Begin(6000, 4000)
                    ));
                    let mut area = 0;
                    loop {
                        match full.recv_blocking().unwrap() {
                            Update::Pixels(tile) => area += tile.w * tile.h,
                            Update::Finished(Ok(())) => break,
                            _ => panic!("unexpected Full update"),
                        }
                    }
                    assert_eq!(area, 6000 * 4000);
                }
            } else {
                assert!(display.page.is_none());
            }
            let photo = display.base.recv_blocking().unwrap().unwrap();
            assert_eq!(photo.size, (4096, 2731));
            let stats = services.core.media_resources.stats();
            assert_eq!((stats.ui_leased, stats.read_leased), (0, 0));
        }
        // A neighbor may finish while the first thumbnail is being drawn.
        // Its path alone must not authorize Full from a replacement file.
        services.warm.clear();
        let dir = tempfile::tempdir().unwrap();
        let selected = dir.path().join("selected.CR2");
        std::fs::copy(&path, &selected).unwrap();
        let display = services.open(Request::new(5, selected.clone()), Some(Default::default()));
        let EarlyPage::Raw(hint) = display.page.unwrap().recv_blocking().unwrap() else {
            panic!("expected a hint for the original file");
        };
        let generation = services.warm.begin(std::slice::from_ref(&selected));
        services.warm.put(
            generation,
            selected.clone(),
            b"earlier rendition",
            None,
            crate::loupe::warm::Pixels::Source(oxy_media::NativePixels::Rgba(
                image::RgbaImage::new(8, 6),
            )),
        );
        assert!(services.warm.contains(&selected));
        assert!(services.prepare_raw_zoom(5, *hint));
        let replacement = dir.path().join("replacement.CR2");
        std::fs::copy(path.with_file_name("1382.CR2"), &replacement).unwrap();
        std::fs::rename(replacement, selected).unwrap();
        assert!(matches!(
            services.full().recv_blocking().unwrap(),
            Update::Finished(Err(_))
        ));
        drop(display.base.recv_blocking().unwrap());
        let stats = services.core.media_resources.stats();
        assert_eq!((stats.ui_leased, stats.read_leased), (0, 0));
        assert!(services.core.shutdown(Duration::from_secs(5)));
    }

    #[test]
    fn jpeg_overlap_rejects_a_replacement_and_releases_the_new_lease() {
        use crate::loupe::{full::Update, warm::Pixels};
        let _registry = crate::app::services::isolate_preview_registry();
        let profile = crate::app::profile::Profile::new(true).unwrap();
        let (app, events) = OxyApp::open(profile.paths()).unwrap();
        let services = Services::start(Arc::new(app), events, async_channel::bounded(1).0).unwrap();
        for (id, prefetched, replace) in [
            (1, false, true),
            (2, false, false),
            (3, true, true),
            (4, true, false),
        ] {
            let path = profile.paths().data_dir.join("selected.jpg");
            // The preceding selection can still have the same path mapped.
            #[cfg(windows)]
            if id != 1 {
                std::fs::rename(&path, path.with_file_name(format!("prior-{id}.jpg"))).unwrap();
            }
            image::RgbImage::from_pixel(4097, 16, image::Rgb([210, 110, id]))
                .save(&path)
                .unwrap();
            if prefetched {
                let bytes = std::fs::read(&path).unwrap();
                let pixels = oxy_media::full_pixels(&bytes, None).unwrap();
                let generation = services.warm.begin(std::slice::from_ref(&path));
                services.warm.put(
                    generation,
                    path.clone(),
                    &bytes,
                    None,
                    Pixels::Source(oxy_media::NativePixels::Rgba(pixels)),
                );
            }
            let hits = services.warm.hits();
            let id = usize::from(id);
            let display = services.open(Request::new(id, path.clone()), Some(Default::default()));
            let hint = display.page.unwrap().recv_blocking().unwrap();
            assert!(matches!(
                (prefetched, hint),
                (false, EarlyPage::Original) | (true, EarlyPage::Prefetched)
            ));
            assert_eq!(
                display.base.recv_blocking().unwrap().unwrap().size,
                (4096, 16)
            );
            if replace {
                // Replace the file without changing its aspect or selection.
                // Windows cannot truncate the live mapping held by the old lease.
                #[cfg(windows)]
                std::fs::rename(&path, path.with_file_name(format!("old-{id}.jpg"))).unwrap();
                image::RgbImage::new(4097, 16).save(&path).unwrap();
                assert!(matches!(
                    services.full().recv_blocking().unwrap(),
                    Update::Finished(Err(_))
                ));
            } else {
                // The weak input has expired. Fall back to the live Full lease.
                let rx = services.full();
                assert!(matches!(
                    rx.recv_blocking().unwrap(),
                    Update::Begin(4097, 16)
                ));
                let mut area = 0;
                loop {
                    match rx.recv_blocking().unwrap() {
                        Update::Pixels(tile) => area += tile.w * tile.h,
                        Update::Finished(Ok(())) => break,
                        _ => panic!("unexpected Full result"),
                    }
                }
                assert_eq!(area, 4097 * 16);
            }
            assert_eq!(
                services.warm.hits() - hits,
                usize::from(prefetched && !replace)
            );
            let stats = services.core.media_resources.stats();
            assert_eq!((stats.ui_leased, stats.read_leased), (0, 0));
        }
        assert!(services.core.shutdown(Duration::from_secs(3)));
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
        for id in 0..4 {
            if id == 3 {
                services.warm.clear();
            }
            let display = services.open(
                Request::new(id, path.clone()),
                (id == 1 || id == 3).then(Default::default),
            );
            let photo = display.base.recv_blocking().unwrap().unwrap();
            if id == 1 || id == 3 {
                // The fitted preview is already full resolution for this JPEG.
                assert!(matches!(
                    display.page.unwrap().try_recv(),
                    Err(async_channel::TryRecvError::Closed)
                ));
            } else {
                assert!(display.page.is_none());
            }
            assert_eq!(photo.size, (800, 600));
            assert_eq!(photo.bytes, path.metadata().unwrap().len());
            assert_eq!(photo.reused, matches!(id, 1 | 2));
            let bytes = photo.image.as_bytes(0).unwrap();
            assert!(bytes[2] > bytes[1] && bytes[1] > bytes[0]);
            let stats = app.media_resources.stats();
            assert_eq!((stats.ui_leased, stats.read_leased), (0, 0));
            let previous = Arc::downgrade(&photo.image);
            drop(photo);
            assert!(previous.upgrade().is_none());
            // An empty directional window is common at the end of a folder.
            services.warm.begin(&[]);
        }
        services.select_grid(Request::new(4, dir.path().join("other.jpg")));
        image::RgbImage::from_pixel(160, 240, image::Rgb([30, 100, 230]))
            .save(&path)
            .unwrap();
        let changed = services
            .preview(Request::new(5, path.clone()))
            .recv_blocking()
            .unwrap()
            .unwrap();
        assert!(!changed.reused);
        assert_eq!(changed.size, (160, 240));
        let bytes = changed.image.as_bytes(0).unwrap();
        assert!(bytes[0] > bytes[1] && bytes[1] > bytes[2]);
        assert!(app.shutdown(Duration::from_secs(3)));
        assert!(
            services
                .preview(Request::new(6, path))
                .recv_blocking()
                .is_err()
        );
    }
}
