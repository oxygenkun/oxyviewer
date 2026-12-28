//! Selected previews and prefetched full images share one CPU pixel budget.
//! Neither retains resource leases, GPUI drawables or textures.
pub(crate) mod recent;
use image::RgbaImage;
use oxy_core::contracts::PreviewGeometry;
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

const LIMIT: usize = 256 * 1024 * 1024;

#[derive(Default, Clone)]
pub struct Warm(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    #[cfg(test)]
    hits: usize,
    generation: u64,
    entries: Vec<Entry>,
    recent: recent::Recent,
}
struct Entry {
    path: PathBuf,
    geometry: Option<PreviewGeometry>,
    digest: [u8; 32],
    pixels: RgbaImage,
}

impl State {
    fn used(&self) -> usize {
        self.recent.bytes()
            + self
                .entries
                .iter()
                .map(|e| e.pixels.as_raw().len())
                .sum::<usize>()
    }

    fn remaining(&self) -> usize {
        LIMIT - self.used()
    }
}

impl Warm {
    #[cfg(feature = "quality-check")]
    pub(crate) fn retained_bytes(&self) -> (usize, usize) {
        let state = self.0.lock().unwrap();
        let recent = state.recent.bytes();
        (recent, state.used() - recent)
    }

    pub fn clear(&self) {
        let mut state = self.0.lock().unwrap();
        state.generation += 1;
        let entries = std::mem::take(&mut state.entries);
        let recent = state.recent.clear();
        drop(state);
        drop((entries, recent));
    }

    // Limit the retained set to the current direction, preserving overlap as
    // the viewer advances. Generation protects against a clear during decode.
    pub fn begin(&self, paths: &[PathBuf]) -> u64 {
        let mut state = self.0.lock().unwrap();
        state.generation += 1;
        let retired: Vec<_> = state
            .entries
            .extract_if(.., |e| !paths.contains(&e.path))
            .collect();
        let generation = state.generation;
        drop(state);
        drop(retired);
        generation
    }

    pub fn available(&self, generation: u64) -> Option<usize> {
        let state = self.0.lock().unwrap();
        (state.generation == generation).then(|| state.remaining())
    }

    pub fn contains(&self, path: &Path) -> bool {
        self.0
            .lock()
            .unwrap()
            .entries
            .iter()
            .any(|entry| entry.path == path)
    }

    pub fn fits(&self, generation: u64, width: u32, height: u32) -> bool {
        let state = self.0.lock().unwrap();
        state.generation == generation
            && u64::from(width) * u64::from(height) <= state.remaining() as u64 / 4
    }

    pub fn put(
        &self,
        generation: u64,
        path: PathBuf,
        bytes: &[u8],
        geometry: Option<PreviewGeometry>,
        pixels: RgbaImage,
    ) {
        if !self.fits(generation, pixels.width(), pixels.height()) {
            return;
        }
        let digest = Sha256::digest(bytes).into();
        let mut state = self.0.lock().unwrap();
        if state.generation != generation
            || state.entries.len() >= oxy_core::resources::neighbors::MAX_COUNT
        {
            return;
        }
        if pixels.as_raw().len() <= state.remaining() {
            state.entries.push(Entry {
                path,
                digest,
                geometry,
                pixels,
            });
        }
    }

    pub fn take(
        &self,
        path: &Path,
        bytes: &[u8],
        geometry: Option<PreviewGeometry>,
    ) -> Option<RgbaImage> {
        let entry = {
            let mut state = self.0.lock().unwrap();
            let index = state.entries.iter().position(|e| e.path == path)?;
            state.entries.swap_remove(index)
        };
        if entry.geometry != geometry || Sha256::digest(bytes).as_slice() != entry.digest {
            return None;
        }
        #[cfg(test)]
        {
            self.0.lock().unwrap().hits += 1;
        }
        Some(entry.pixels)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefetched_jpeg_can_supply_full_before_fit_only_with_a_base() {
        use crate::app::{
            preview::EarlyPage,
            profile::Profile,
            services::{Request, Services},
        };
        use crate::loupe::full::Update;
        use oxy_core::resources::service::LoupeOptions;

        let _registry = crate::app::services::isolate_preview_registry();
        let dir = tempfile::tempdir().unwrap();
        let profile = Profile::new(true).unwrap();
        let (app, events) = oxy_core::OxyApp::open(profile.paths()).unwrap();
        let services = Services::start(Arc::new(app), events, async_channel::bounded(1).0).unwrap();
        for (id, width, base, valid) in [
            (1, 4095, true, true),
            (2, 4096, false, true),
            (3, 4096, true, true),
            (4, 4097, true, false),
        ] {
            let path = dir.path().canonicalize().unwrap().join(format!("{id}.jpg"));
            image::RgbImage::from_pixel(width, 8, image::Rgb([210, 110, 10]))
                .save(&path)
                .unwrap();
            let bytes = std::fs::read(&path).unwrap();
            let pixels = oxy_media::full_pixels(&bytes, None).unwrap();
            let generation = services.warm.begin(std::slice::from_ref(&path));
            services.warm.put(
                generation,
                path.clone(),
                if valid { &bytes } else { b"old" },
                None,
                pixels,
            );
            let display = services.open(
                Request::new(id, path),
                Some(LoupeOptions {
                    has_thumbnail: base,
                    ..Default::default()
                }),
            );
            let detail = display.page.unwrap().recv_blocking();
            if width >= 4096 && base {
                assert!(matches!(detail, Ok(EarlyPage::Prefetched)));
                let rx = services.full();
                let mut area = 0;
                loop {
                    match rx.recv_blocking().unwrap() {
                        Update::Paged(_) => panic!("unexpected paged JPEG"),
                        Update::Begin(w, h) => assert_eq!((w, h), (width, 8)),
                        Update::Pixels(tile) => area += tile.w * tile.h,
                        Update::Finished(result) => {
                            result.unwrap();
                            break;
                        }
                    }
                }
                assert_eq!(area, width * 8);
            } else {
                assert!(detail.is_err());
            }
            assert_eq!(
                display.base.recv_blocking().unwrap().unwrap().size.0,
                width.min(4096)
            );
            let stats = services.core.media_resources.stats();
            assert_eq!((stats.ui_leased, stats.read_leased), (0, 0));
        }
        assert_eq!(services.warm.0.lock().unwrap().hits, 1);
        assert!(services.core.shutdown(std::time::Duration::from_secs(3)));
    }

    #[test]
    #[ignore = "requires DSC00529.ARW"]
    fn next_camera_full_consumes_predecoded_pixels() {
        let _registry = crate::app::services::isolate_preview_registry();
        use crate::{
            app::profile::Profile,
            app::services::{Request, Services},
            loupe::full::Update,
        };
        use std::time::{Duration, Instant};
        let dir = tempfile::tempdir().unwrap();
        let current = dir.path().canonicalize().unwrap().join("first.jpg");
        image::RgbImage::new(128, 96).save(&current).unwrap();
        let raw = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/DSC00529.ARW")
            .canonicalize()
            .unwrap();
        let profile = Profile::new(true).unwrap();
        let (app, events) = oxy_core::OxyApp::open(profile.paths()).unwrap();
        let services = Services::start(Arc::new(app), events, async_channel::bounded(1).0).unwrap();
        services
            .preview(Request::new(1, current))
            .recv_blocking()
            .unwrap()
            .unwrap();
        let generation = services.warm.begin(std::slice::from_ref(&raw));
        services
            .neighbors
            .try_send(crate::app::services::NeighborBatch {
                id: 1,
                candidates: vec![(raw.clone(), Some((4672, 7008).into()))],
                sharpen: false,
                generation,
            })
            .unwrap();
        let start = Instant::now();
        while !services.warm.contains(&raw) {
            assert!(
                start.elapsed() < Duration::from_secs(15),
                "predecode did not finish"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        for id in [2, 3] {
            let photo = services
                .preview(Request::new(id, raw.clone()))
                .recv_blocking()
                .unwrap()
                .unwrap();
            assert_eq!(photo.reused, id == 3);
        }
        let rx = services.full();
        let mut count = 0;
        loop {
            match rx.recv_blocking().unwrap() {
                Update::Paged(_) => panic!("Unexpected oversized fixture"),
                Update::Begin(w, h) => assert_eq!((w, h), (4672, 7008)),
                Update::Pixels(t) => count += t.w * t.h,
                Update::Finished(result) => {
                    result.unwrap();
                    break;
                }
            }
        }
        assert_eq!(count, 4672 * 7008);
        assert_eq!(services.warm.0.lock().unwrap().hits, 1);
        assert!(services.core.shutdown(Duration::from_secs(5)));
    }

    #[test]
    fn stale_decodes_changed_bytes_and_excess_size_are_rejected() {
        let cache = Warm::default();
        let path = PathBuf::from("photo.arw");
        let old = cache.begin(std::slice::from_ref(&path));
        assert!(!cache.fits(old, 16384, 16384));
        let current = cache.begin(std::slice::from_ref(&path));
        assert_eq!(cache.available(old), None);
        assert_eq!(cache.available(current), Some(LIMIT));
        let put =
            |generation| cache.put(generation, path.clone(), b"one", None, RgbaImage::new(5, 7));
        put(old);
        assert!(!cache.contains(&path));
        put(current);
        assert!(cache.take(&path, b"changed", None).is_none());
        put(current);
        assert_eq!(
            cache.take(&path, b"one", None).unwrap().dimensions(),
            (5, 7)
        );
        assert!(!cache.contains(&path));
        put(current);
        cache.begin(&[]);
        assert!(!cache.contains(&path));
    }
}
