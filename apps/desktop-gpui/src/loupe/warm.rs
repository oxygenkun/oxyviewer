//! CPU pixels only, never resource leases or GPUI textures. A foreground hit
//! still needs the current core projection and exactly matching encoded input.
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
}
struct Entry {
    path: PathBuf,
    geometry: Option<PreviewGeometry>,
    digest: [u8; 32],
    pixels: RgbaImage,
}
impl Warm {
    // Limit the retained set to the current direction, preserving overlap as
    // the viewer advances. Generation protects against a clear during decode.
    pub fn begin(&self, paths: &[PathBuf]) -> u64 {
        let mut state = self.0.lock().unwrap();
        state.generation += 1;
        state.entries.retain(|e| paths.contains(&e.path));
        state.generation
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
        let available = LIMIT
            - state
                .entries
                .iter()
                .map(|e| e.pixels.as_raw().len())
                .sum::<usize>();
        state.generation == generation
            && u64::from(width) * u64::from(height) <= available as u64 / 4
    }

    pub fn put(
        &self,
        generation: u64,
        path: PathBuf,
        bytes: &[u8],
        geometry: Option<PreviewGeometry>,
        pixels: RgbaImage,
    ) {
        let digest = Sha256::digest(bytes).into();
        let mut state = self.0.lock().unwrap();
        if state.generation != generation || state.entries.len() >= 20 {
            return;
        }
        let used = state
            .entries
            .iter()
            .map(|e| e.pixels.as_raw().len())
            .sum::<usize>();
        if pixels.as_raw().len() <= LIMIT - used {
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
            .try_send((1, vec![raw.clone()], false, generation))
            .unwrap();
        let start = Instant::now();
        while !services.warm.contains(&raw) {
            assert!(
                start.elapsed() < Duration::from_secs(15),
                "predecode did not finish"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        services
            .preview(Request::new(2, raw))
            .recv_blocking()
            .unwrap()
            .unwrap();
        let rx = services.full();
        let mut count = 0;
        loop {
            match rx.recv_blocking().unwrap() {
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
