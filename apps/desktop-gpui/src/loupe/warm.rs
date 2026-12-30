//! Selected previews and prefetched full images share one CPU pixel budget.
//! Neither retains resource leases, GPUI drawables or textures.
mod decoding;
pub(crate) mod recent;
use image::Frame;
use oxy_core::{
    contracts::{AssetKind, PreviewGeometry},
    resources::neighbors::{Admission, NeighborPressure, admission, rgb_tiles_fit},
};
use oxy_media::NativePixels;
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

const LIMIT: usize = 256 * 1024 * 1024;
const VERIFICATION_CHUNK: usize = 1024 * 1024;

#[derive(Default, Clone)]
pub struct Warm(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    #[cfg(test)]
    hits: usize,
    generation: u64,
    pressure: NeighborPressure,
    entries: Vec<Entry>,
    // The single neighbor worker is converting pixels or hashing the source.
    publishing: Option<Publication>,
    decoding: std::sync::Weak<decoding::Decoding>,
    // Selected Full can still be waiting after prefetch admission closes.
    waiter: Option<decoding::Waiter>,
    recent: recent::Recent,
}

struct Publication {
    path: PathBuf,
    rank: usize,
    // Only a nearest JPEG with the native decode already finished can
    // survive the next selection while converting to BGRA.
    conversion_bytes: Option<usize>,
    selected: bool,
}

impl Publication {
    fn available(&self, state: &State) -> usize {
        if self.selected {
            state.remaining()
        } else if state.pressure.allows(self.rank) {
            state.speculative_bytes()
        } else {
            0
        }
    }
}

pub(crate) struct Pending<'a> {
    cache: &'a Warm,
    generation: u64,
    digest: Option<[u8; 32]>,
}

// Publication and the selected Full can both lose their consumer while
// checking a large input. Hash outside the cache lock in either direction.
fn fingerprint(bytes: &[u8], mut permitted: impl FnMut() -> bool) -> Option<[u8; 32]> {
    let mut digest = Sha256::new();
    for chunk in bytes.chunks(VERIFICATION_CHUNK) {
        if !permitted() {
            return None;
        }
        digest.update(chunk);
    }
    Some(digest.finalize().into())
}

impl Pending<'_> {
    pub(crate) fn available(&self, current: bool) -> Option<usize> {
        let state = self.cache.0.lock().unwrap();
        let pending = state.publishing.as_ref()?;
        (self.generation == state.generation && (current || pending.selected))
            .then(|| pending.available(&state))
    }

    #[cfg(test)]
    pub(crate) fn put(self, bytes: &[u8], geometry: Option<PreviewGeometry>, pixels: Pixels) {
        self.publish(bytes, geometry, pixels, || false);
    }

    // A late Full may still be comparing the input. Only release an
    // exclusive buffer, after the decoder has sealed the handoff. A new
    // selection can adopt this conversion. Shutdown (None) always stops it.
    pub(crate) fn release_input(
        &mut self,
        bytes: &mut Arc<Vec<u8>>,
        size: usize,
        mut current: impl FnMut() -> Option<bool>,
    ) -> bool {
        if self.digest.is_some() {
            return true;
        }
        let Some(bytes) = Arc::get_mut(bytes) else {
            return true;
        };
        let Some(digest) = fingerprint(bytes, || {
            current()
                .and_then(|valid| self.available(valid))
                .is_some_and(|free| size <= free)
        }) else {
            return false;
        };
        self.digest = Some(digest);
        drop(std::mem::take(bytes));
        true
    }

    pub(crate) fn publish(
        self,
        bytes: &[u8],
        geometry: Option<PreviewGeometry>,
        pixels: Pixels,
        mut stopping: impl FnMut() -> bool,
    ) {
        let size = pixels.storage_bytes();
        let digest = match self.digest {
            Some(_) if stopping() => return,
            Some(digest) => digest,
            None => {
                let Some(digest) = fingerprint(bytes, || {
                    !stopping() && self.available(true).is_some_and(|free| size <= free)
                }) else {
                    return;
                };
                digest
            }
        };
        let mut state = self.cache.0.lock().unwrap();
        if state.generation != self.generation {
            return;
        }
        let Some(pending) = state.publishing.take() else {
            return;
        };
        if state.entries.len() < oxy_core::resources::neighbors::MAX_COUNT
            && size <= pending.available(&state)
        {
            state.entries.push(Entry {
                path: pending.path,
                nearest: pending.rank == 0,
                digest,
                geometry,
                pixels,
            });
        }
    }
}

impl Drop for Pending<'_> {
    fn drop(&mut self) {
        let mut state = self.cache.0.lock().unwrap();
        if self.generation == state.generation {
            state.publishing = None;
        }
    }
}

struct Entry {
    path: PathBuf,
    nearest: bool,
    geometry: Option<PreviewGeometry>,
    digest: [u8; 32],
    pixels: Pixels,
}

pub(super) const TILE_EDGE: u32 = 1024;

pub(super) fn tile_index(width: u32, x: u32, y: u32) -> usize {
    let cols = width.div_ceil(TILE_EDGE) as usize;
    (y / TILE_EDGE) as usize * cols + (x / TILE_EDGE) as usize
}

// Prepared frames are stored in row order, including partial edges.
pub(super) fn tile_rects(
    (width, height): (u32, u32),
) -> impl Iterator<Item = (u32, u32, u32, u32)> {
    (0..height).step_by(TILE_EDGE as usize).flat_map(move |y| {
        (0..width)
            .step_by(TILE_EDGE as usize)
            .map(move |x| (x, y, TILE_EDGE.min(width - x), TILE_EDGE.min(height - y)))
    })
}

pub(crate) enum Pixels {
    Source(NativePixels),
    Tiles {
        size: (u32, u32),
        frames: Vec<Option<Frame>>,
        bytes: usize,
    },
}

/// Capacities held together while converting one neighbor, before publication.
#[derive(Default)]
pub(crate) struct PreparationTrace {
    encoded: usize,
    rgb: usize,
    bgra: usize,
}

impl PreparationTrace {
    pub(crate) fn fields(self, result: &Result<Option<Pixels>, oxy_media::MediaError>) -> String {
        if self.bgra == 0 {
            return String::new();
        }
        let status = match result {
            Ok(Some(_)) => "complete",
            Ok(None) => "skipped",
            Err(oxy_media::MediaError::Cancelled) => "cancelled",
            Err(_) => "error",
        };
        format!(
            " prepare_encoded_bytes={} prepare_rgb_bytes={} prepare_bgra_bytes={} prepare_status={status}",
            self.encoded, self.rgb, self.bgra
        )
    }
}

impl Pixels {
    #[cfg(test)]
    pub(crate) fn prepare(
        source: NativePixels,
        kind: AssetKind,
        rank: usize,
        encoded_capacity: usize,
        available: impl FnMut() -> Option<usize>,
    ) -> Result<Option<Self>, oxy_media::MediaError> {
        Self::prepare_with_trace(source, kind, rank, encoded_capacity, None, available)
    }

    // RGB already needs a destination to expand into. Write the final CPU
    // frames once, without retaining any GPUI IDs or duplicating RGBA inputs.
    // No space skips this candidate. A lost generation ends the entire batch.
    pub(crate) fn prepare_with_trace(
        source: NativePixels,
        kind: AssetKind,
        rank: usize,
        encoded_capacity: usize,
        mut trace: Option<&mut PreparationTrace>,
        mut available: impl FnMut() -> Option<usize>,
    ) -> Result<Option<Self>, oxy_media::MediaError> {
        let rgb_capacity = match &source {
            NativePixels::Rgba(_) => return Ok(Some(Self::Source(source))),
            NativePixels::Rgb(p) | NativePixels::Transposed(p, _) => p.as_raw().capacity(),
        };
        let size = source.dimensions();
        let mut frames = Vec::new();
        let mut bytes = 0;
        for (x, y, w, h) in tile_rects(size) {
            // A newly retained Fit can consume space between any two tiles.
            let free = available().ok_or(oxy_media::MediaError::Cancelled)?;
            if !rgb_tiles_fit(
                kind,
                rank,
                size.into(),
                free,
                encoded_capacity,
                rgb_capacity,
            ) {
                return Ok(None);
            }
            let frame = source.bgra_frame(x, y, w, h)?;
            bytes += frame.buffer().as_raw().capacity();
            frames.push(Some(frame));
            // Both inputs stay live and the frame list only grows. The last
            // completed tile captures the peak even when the next one stops.
            if let Some(sample) = trace.as_deref_mut() {
                *sample = PreparationTrace {
                    encoded: encoded_capacity,
                    rgb: rgb_capacity,
                    bgra: bytes,
                };
            }
        }
        Ok(Some(Self::Tiles {
            size,
            bytes,
            frames,
        }))
    }

    pub(crate) fn storage_bytes(&self) -> usize {
        match self {
            Self::Tiles { bytes, .. } => *bytes,
            Self::Source(NativePixels::Rgba(p)) => p.as_raw().capacity(),
            Self::Source(NativePixels::Rgb(p) | NativePixels::Transposed(p, _)) => {
                p.as_raw().capacity()
            }
        }
    }

    pub(super) fn record_storage(&self, selection: usize, input_bytes: usize) {
        use oxy_core::resources::diagnostics::LoupePixelStorage;

        let storage = match self {
            Self::Source(NativePixels::Rgb(_)) => LoupePixelStorage::Rgb,
            Self::Source(NativePixels::Transposed(..)) => LoupePixelStorage::Transposed,
            Self::Source(NativePixels::Rgba(_)) => LoupePixelStorage::Rgba,
            Self::Tiles { .. } => LoupePixelStorage::Tiles,
        };
        storage.record(selection, input_bytes, self.storage_bytes());
    }

    pub(crate) fn dimensions(&self) -> (u32, u32) {
        match self {
            Self::Source(p) => p.dimensions(),
            Self::Tiles { size, .. } => *size,
        }
    }

    pub(super) fn next_frame(
        &mut self,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
    ) -> Result<Frame, oxy_media::MediaError> {
        match self {
            Self::Source(p) => p.bgra_frame(x, y, w, h),
            Self::Tiles { size, frames, .. } => {
                // Full can request the center first. Move the matching
                // allocation once, without changing its image coordinates.
                if x >= size.0
                    || y >= size.1
                    || !x.is_multiple_of(TILE_EDGE)
                    || !y.is_multiple_of(TILE_EDGE)
                {
                    return Err(oxy_media::MediaError::InvalidMediaRequest);
                }
                frames
                    .get_mut(tile_index(size.0, x, y))
                    .and_then(|slot| slot.take_if(|f| f.buffer().dimensions() == (w, h)))
                    .ok_or(oxy_media::MediaError::InvalidMediaRequest)
            }
        }
    }
}

impl State {
    fn contains(&self, path: &Path) -> bool {
        self.entries.iter().any(|e| e.path == path)
    }

    fn fits(&self, generation: u64, width: u32, height: u32) -> bool {
        self.generation == generation
            && u64::from(width) * u64::from(height) <= self.speculative_bytes() as u64 / 4
    }

    fn used(&self) -> usize {
        self.recent.bytes()
            + self
                .entries
                .iter()
                .map(|e| e.pixels.storage_bytes())
                .sum::<usize>()
    }

    fn speculative_bytes(&self) -> usize {
        self.pressure.speculative_bytes(self.remaining(), LIMIT)
    }

    fn remaining(&self) -> usize {
        LIMIT - self.used()
    }

    #[cfg(any(test, feature = "quality-check"))]
    fn retained_sample(&self) -> ((usize, usize), std::time::Instant) {
        let recent = self.recent.bytes();
        // Anchor the sample before a worker can move a neighbor into Full.
        ((recent, self.used() - recent), std::time::Instant::now())
    }
}

impl Warm {
    // Change admission without traversing the cache in the system callback.
    // A claimed conversion still belongs to the foreground selection.
    #[cfg(any(target_os = "macos", windows, test))]
    pub(crate) fn pressure_changed(&self, level: oxy_core::resources::neighbors::MemoryPressure) {
        let mut state = self.0.lock().unwrap();
        state.pressure.change(level);
        if state
            .publishing
            .as_ref()
            .is_some_and(|p| !p.selected && !state.pressure.allows(p.rank))
        {
            state.publishing = None;
        }
    }

    // Optional texture retirement can wait for another draw if a worker is busy.
    #[cfg(any(target_os = "macos", test))]
    pub(super) fn critical_pressure(&self) -> bool {
        self.0.try_lock().is_ok_and(|s| s.pressure.is_critical())
    }

    #[cfg(any(test, feature = "quality-check"))]
    pub(crate) fn try_retained_sample(&self) -> Option<((usize, usize), std::time::Instant)> {
        Some(self.0.try_lock().ok()?.retained_sample())
    }

    #[cfg(test)]
    pub(crate) fn retained_sample(&self) -> ((usize, usize), std::time::Instant) {
        self.0.lock().unwrap().retained_sample()
    }

    pub fn clear(&self) {
        let mut state = self.0.lock().unwrap();
        state.generation += 1;
        state.decoding = Default::default();
        state.publishing = None;
        let waiter = state.waiter.take();
        let entries = std::mem::take(&mut state.entries);
        let recent = state.recent.clear();
        drop(state);
        if let Some(waiter) = waiter {
            waiter.cancel();
        }
        drop((entries, recent));
    }

    // Limit the retained set to the current direction, preserving overlap as
    // the viewer advances. Generation protects against a clear during decode.
    pub fn begin(&self, paths: &[PathBuf]) -> u64 {
        let mut state = self.0.lock().unwrap();
        if !paths.is_empty() {
            state.pressure.begin_batch();
        }
        state.generation += 1;
        state.decoding = Default::default();
        state.publishing = None;
        let retired: Vec<_> = state
            .entries
            .extract_if(.., |e| {
                // A retained distant image may have moved into the first slot.
                e.nearest = paths.first() == Some(&e.path);
                !e.nearest && !paths.contains(&e.path)
            })
            .collect();
        let generation = state.generation;
        drop(state);
        drop(retired);
        generation
    }

    #[cfg(test)]
    pub fn available(&self, generation: u64) -> Option<usize> {
        self.available_for(generation, 0)
    }

    pub(crate) fn available_for(&self, generation: u64, rank: usize) -> Option<usize> {
        let state = self.0.lock().unwrap();
        (state.generation == generation && state.pressure.allows(rank))
            .then(|| state.speculative_bytes())
    }

    // At each copy or decode checkpoint recheck the pressure ceiling.
    // A temporary drop in shared free space only skips this candidate
    // at admission and publication, without cancelling the whole batch.
    pub(crate) fn permits_in_flight(
        &self,
        generation: u64,
        kind: AssetKind,
        rank: usize,
        size: Option<oxy_media::ImageDimensions>,
    ) -> bool {
        let state = self.0.lock().unwrap();
        let ceiling = state.pressure.speculative_bytes(LIMIT, LIMIT);
        state.generation == generation
            && state.pressure.allows(rank)
            && admission(kind, rank, size, ceiling, 0) != Admission::Skip
    }

    // Fit can enter the shared cache while an artifact is being read.
    // Recheck the actual dimensions even for the nearest neighbor.
    pub(crate) fn can_decode_neighbor(
        &self,
        generation: u64,
        kind: AssetKind,
        rank: usize,
        size: oxy_media::ImageDimensions,
        encoded_capacity: usize,
    ) -> bool {
        self.available_for(generation, rank).is_some_and(|free| {
            admission(kind, rank, Some(size), free, encoded_capacity) != Admission::Skip
        })
    }

    pub fn contains(&self, path: &Path) -> bool {
        self.0.lock().unwrap().contains(path)
    }

    #[cfg(test)]
    pub(crate) fn hits(&self) -> usize {
        self.0.lock().unwrap().hits
    }

    pub(crate) fn publishing(
        &self,
        generation: u64,
        rank: usize,
        path: PathBuf,
        (width, height): (u32, u32),
        converting: bool,
    ) -> Option<Pending<'_>> {
        let mut state = self.0.lock().unwrap();
        if !state.pressure.allows(rank)
            || !state.fits(generation, width, height)
            || state.publishing.is_some()
        {
            return None;
        }
        state.publishing = Some(Publication {
            path,
            rank,
            conversion_bytes: converting.then(|| width as usize * height as usize * 4),
            selected: false,
        });
        Some(Pending {
            cache: self,
            generation,
            digest: None,
        })
    }

    #[cfg(test)]
    pub fn put(
        &self,
        generation: u64,
        path: PathBuf,
        bytes: &[u8],
        geometry: Option<PreviewGeometry>,
        pixels: Pixels,
    ) {
        if let Some(pending) = self.publishing(generation, 0, path, pixels.dimensions(), false) {
            pending.put(bytes, geometry, pixels);
        }
    }

    pub(crate) fn selection_generation(&self) -> u64 {
        self.0.lock().unwrap().recent.generation
    }

    #[cfg(test)]
    pub(crate) fn take(
        &self,
        path: &Path,
        bytes: &[u8],
        geometry: Option<PreviewGeometry>,
    ) -> Option<Pixels> {
        self.take_for(self.selection_generation(), path, bytes, geometry, || false)
            .unwrap()
    }

    pub(crate) fn take_for(
        &self,
        selection_generation: u64,
        path: &Path,
        bytes: &[u8],
        geometry: Option<PreviewGeometry>,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<Option<Pixels>, oxy_media::MediaError> {
        let entry = {
            let mut state = self.0.lock().unwrap();
            // A late Full from the first visit to A must leave the second
            // visit's pending and completed neighbors alone after A → B → A.
            if state.recent.generation != selection_generation {
                return Ok(None);
            }
            // Full never waits for tile conversion or a source digest.
            // Either way the late writer would retain a duplicate.
            if state.publishing.as_ref().is_some_and(|p| p.path == path) {
                state.publishing = None;
            }
            let Some(index) = state.entries.iter().position(|e| e.path == path) else {
                return Ok(None);
            };
            state.entries.swap_remove(index)
        };
        if entry.geometry != geometry {
            return Ok(None);
        }
        // The entry is now owned by Full. A cancellation during the last
        // chunk must also release it without starting a fallback decode.
        let digest = fingerprint(bytes, || !cancelled())
            .filter(|_| !cancelled())
            .ok_or(oxy_media::MediaError::Cancelled)?;
        if digest != entry.digest {
            return Ok(None);
        }
        #[cfg(test)]
        {
            self.0.lock().unwrap().hits += 1;
        }
        Ok(Some(entry.pixels))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepared_frames_move_by_position_including_partial_edges() {
        let rgb = image::RgbImage::from_fn(1031, 1027, |x, y| {
            image::Rgb([(x % 251) as u8, (y % 241) as u8, (x ^ y) as u8])
        });
        let cache = Warm::default();
        let path = PathBuf::from("next.jpg");
        for (source, expected) in [
            (NativePixels::Rgb(rgb.clone()), rgb.clone()),
            (
                NativePixels::Transposed(rgb.clone(), image::metadata::Orientation::Rotate90),
                image::imageops::rotate90(&rgb),
            ),
        ] {
            let expected = image::DynamicImage::ImageRgb8(expected).into_rgba8();
            let size = expected.dimensions();
            let generation = cache.begin(std::slice::from_ref(&path));
            let mut trace = PreparationTrace::default();
            let prepared = Pixels::prepare_with_trace(
                source,
                AssetKind::Jpeg,
                0,
                b"same".len(),
                Some(&mut trace),
                || cache.available(generation),
            );
            assert_eq!(trace.rgb, rgb.as_raw().len());
            assert_eq!(trace.bgra, expected.as_raw().len());
            assert!(trace.fields(&prepared).ends_with("prepare_status=complete"));
            let prepared = prepared.unwrap().unwrap();
            assert_eq!(prepared.dimensions(), size);
            let Pixels::Tiles { ref frames, .. } = prepared else {
                panic!("expected tiles")
            };
            assert_eq!(frames.len(), 4);
            let first = frames[0].as_ref().unwrap().buffer().as_ptr();
            cache.put(generation, path.clone(), b"same", None, prepared);
            assert_eq!(
                cache.available(generation),
                Some(LIMIT - expected.as_raw().len())
            );
            let mut hit = cache.take(&path, b"same", None).unwrap();
            assert_eq!(cache.available(generation), Some(LIMIT));
            assert!(hit.next_frame(1, 0, 1024, 1024).is_err());
            assert!(hit.next_frame(0, 0, 1, 1).is_err());
            let order = tile_rects(size).collect::<Vec<_>>();
            for (x, y, w, h) in order.into_iter().rev() {
                let tile = hit.next_frame(x, y, w, h).unwrap();
                if (x, y) == (0, 0) {
                    assert_eq!(tile.buffer().as_ptr(), first);
                }
                let reference = oxy_media::copy_bgra_frame(&expected, x, y, w, h).unwrap();
                assert_eq!(tile.buffer(), reference.buffer());
                assert!(hit.next_frame(x, y, w, h).is_err());
            }
        }
    }

    #[test]
    #[ignore = "requires the Z50 and EOS 200D JPEG fixtures"]
    fn nearest_jpeg_pressure_during_conversion_keeps_orientation_and_adoption() {
        use oxy_core::resources::neighbors::MemoryPressure::Critical;
        use oxy_media::types::{PreviewPriority, RenderLevel};

        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cameras");
        for (name, size, rotated) in [
            ("nikon_z50.JPG", (3712, 5568), true),
            ("canon_eos_200d.JPG", (6000, 4000), false),
        ] {
            let path = root.join(name);
            let scratch = tempfile::tempdir().unwrap();
            let artifact = oxy_media::preview(
                &path,
                scratch.path(),
                RenderLevel::Full,
                PreviewPriority::Preload,
                AssetKind::Jpeg,
                &Default::default(),
            )
            .unwrap();
            let original = std::fs::read(&artifact.path).unwrap();
            let mut reference = None;
            for (pressure_at, selected_at, leave) in [
                (None, None, false),
                (Some(0), None, false),
                (Some(1), Some(2), false),
                (Some(1), Some(2), true),
            ] {
                let cache = Warm::default();
                let generation = cache.begin(std::slice::from_ref(&path));
                let mut encoded = Arc::new(original.clone());
                // Decoding just the stored RGB silently ignores the Z50's EXIF rotation.
                let source =
                    oxy_media::zoom_artifact_source(&encoded, &artifact, || false, || false)
                        .unwrap();
                assert_eq!(source.dimensions(), size);
                assert_eq!(matches!(source, NativePixels::Transposed(..)), rotated);
                let mut pending = cache
                    .publishing(generation, 0, path.clone(), size, true)
                    .unwrap();
                let total = size.0 as usize * size.1 as usize * 4;
                assert!(pending.release_input(&mut encoded, total, || Some(true)));
                assert_eq!(encoded.capacity(), 0);
                let mut trace = PreparationTrace::default();
                let mut index = 0;
                let result = Pixels::prepare_with_trace(
                    source,
                    AssetKind::Jpeg,
                    0,
                    encoded.capacity(),
                    Some(&mut trace),
                    || {
                        if pressure_at == Some(index) {
                            cache.pressure_changed(Critical);
                        }
                        if selected_at == Some(index) {
                            cache.select_for(&path, true);
                        }
                        let current = selected_at.is_none_or(|step| index < step);
                        index += 1;
                        pending.available(current)
                    },
                );
                assert_eq!(trace.encoded, 0);
                eprintln!(
                    "{name} pressure={pressure_at:?} selected={selected_at:?}{}",
                    trace.fields(&result)
                );
                let pixels = result.unwrap().unwrap();
                assert_eq!(pixels.storage_bytes(), total);
                pending.put(&encoded, artifact.geometry, pixels);
                if leave {
                    // This selected photo gained the conversion under pressure,
                    // but the viewer moved on after validating the first MiB.
                    assert!(original.len() > 2 * 1024 * 1024);
                    let visit = cache.selection_generation();
                    let mut checks = 0;
                    let result = cache.take_for(visit, &path, &original, artifact.geometry, || {
                        checks += 1;
                        if checks == 2 {
                            cache.select_for(Path::new("other.jpg"), true);
                        }
                        visit != cache.selection_generation()
                    });
                    assert!(matches!(result, Err(oxy_media::MediaError::Cancelled)));
                    assert_eq!((checks, cache.hits()), (2, 0));
                    assert!(!cache.contains(&path));
                    eprintln!(
                        "{name} left after first MiB of {} bytes, discarded {total} prepared bytes",
                        original.len()
                    );
                    continue;
                }
                let mut hit = cache.take(&path, &original, artifact.geometry).unwrap();
                let mut digest = Sha256::new();
                for (x, y, w, h) in tile_rects(size) {
                    let frame = hit.next_frame(x, y, w, h).unwrap();
                    assert_eq!(frame.buffer().dimensions(), (w, h));
                    digest.update(frame.buffer().as_raw());
                }
                let digest = digest.finalize();
                assert_eq!(reference.get_or_insert(digest), &digest);
            }
        }
    }

    #[test]
    fn preparing_neighbors_stops_between_tiles_and_keeps_rgba_in_place() {
        let started = std::cell::Cell::new(false);
        let rgb = NativePixels::Rgb(image::RgbImage::new(1025, 1));
        let mut trace = PreparationTrace::default();
        let cancelled =
            Pixels::prepare_with_trace(rgb, AssetKind::Jpeg, 0, 3, Some(&mut trace), || {
                (!started.replace(true)).then_some(LIMIT)
            });
        assert_eq!(trace.bgra, 1024 * 4);
        assert!(
            trace
                .fields(&cancelled)
                .ends_with("prepare_status=cancelled")
        );
        assert!(matches!(cancelled, Err(oxy_media::MediaError::Cancelled)));
        let rgba = image::RgbaImage::new(8, 9);
        let original = rgba.as_ptr();
        let mut trace = PreparationTrace::default();
        let warm = Pixels::prepare_with_trace(
            NativePixels::Rgba(rgba),
            AssetKind::Raw,
            0,
            3,
            Some(&mut trace),
            || Some(LIMIT),
        );
        assert!(trace.fields(&warm).is_empty());
        let warm = warm.unwrap().unwrap();
        assert!(matches!(warm, Pixels::Source(NativePixels::Rgba(p)) if p.as_ptr() == original));
    }

    #[test]
    fn neighbor_preparation_records_only_live_buffers() {
        let mut encoded = Vec::with_capacity(512);
        encoded.extend_from_slice(b"input");
        for allowed in [0, 2] {
            let mut bytes = Vec::with_capacity(4097 * 3 + 128);
            bytes.resize(4097 * 3, 1);
            let rgb = bytes.capacity();
            let image = image::RgbImage::from_raw(4097, 1, bytes).unwrap();
            let mut trace = PreparationTrace::default();
            let mut available = std::iter::repeat_n(LIMIT, allowed);
            let skipped = Pixels::prepare_with_trace(
                NativePixels::Rgb(image),
                AssetKind::Jpeg,
                1,
                encoded.capacity(),
                Some(&mut trace),
                || Some(available.next().unwrap_or(0)),
            );
            assert!(matches!(skipped, Ok(None)));
            let fields = trace.fields(&skipped);
            if allowed == 0 {
                assert!(fields.is_empty());
            } else {
                assert_eq!(
                    fields,
                    format!(
                        " prepare_encoded_bytes={} prepare_rgb_bytes={rgb} prepare_bgra_bytes=8192 prepare_status=skipped",
                        encoded.capacity()
                    )
                );
            }
        }
    }

    #[test]
    fn idle_trim_rechecks_selection_pressure_and_the_current_direction() {
        use oxy_core::resources::neighbors::MemoryPressure::{Critical, Normal};

        let cache = Warm::default();
        let mut paths = [PathBuf::from("first"), PathBuf::from("second")];
        let generation = cache.begin(&paths);
        for (rank, path) in paths.iter().enumerate() {
            cache
                .publishing(generation, rank, path.clone(), (2, 1), false)
                .unwrap()
                .put(
                    b"input",
                    None,
                    Pixels::Source(NativePixels::Rgba(image::RgbaImage::new(2, 1))),
                );
        }
        let previous = cache.select_for(&paths[0], true);
        cache.pressure_changed(Critical);
        // Switch to the grid before the idle wake runs. There is no next
        // foreground load to correct a stale decision.
        paths.reverse();
        cache.begin(&paths);
        let (_, wake) = cache.select_and_check_trim(&paths[1], false);
        assert!(!wake, "the protected path is unchanged");
        previous.prepare_load();
        cache.trim_idle();
        assert!(paths.iter().all(|path| cache.contains(path)));
        let (_, wake) = cache.select_and_check_trim(Path::new("video"), false);
        assert!(wake);
        cache.pressure_changed(Normal);
        cache.trim_idle();
        assert!(paths.iter().all(|path| cache.contains(path)));
        cache.pressure_changed(Critical);
        cache.trim_idle();
        assert!(cache.contains(&paths[0]));
        assert!(!cache.contains(&paths[1]));
    }

    #[test]
    fn pressure_during_a_neighbor_read_respects_the_new_pixel_limit() {
        use oxy_core::resources::neighbors::MemoryPressure::{Critical, Normal, Warning};
        use oxy_media::{ImageOrigin, MediaError, ResourceRegistry, ResourceRegistryLimits};

        let cache = Warm::default();
        let paths = [PathBuf::from("near.jpg"), PathBuf::from("far.jpg")];
        let batch = cache.begin(&paths);
        let size = (8192, 4097).into();
        let allowed = || cache.permits_in_flight(batch, AssetKind::Jpeg, 0, Some(size));
        assert!(allowed());
        cache.pressure_changed(Warning);
        assert!(allowed());
        assert!(!cache.permits_in_flight(batch, AssetKind::Jpeg, 1, None));

        // A pressure change at a copy boundary must stop the next block, even
        // though the nearest slot itself is still eligible.
        const MIB: usize = 1024 * 1024;
        let registry = ResourceRegistry::new(ResourceRegistryLimits::new(4, 4 * MIB));
        let id = registry
            .register_encoded(
                vec![1; MIB + 1].into(),
                "image/jpeg",
                size,
                ImageOrigin::PrimaryImage,
            )
            .unwrap()
            .descriptor
            .resource_id;
        let lease = registry.resolve(&id).unwrap();
        registry.release(&id);
        let checks = std::cell::Cell::new(0);
        let read = registry.materialize_cancellable(&lease, || {
            checks.set(checks.get() + 1);
            if checks.get() == 2 {
                cache.pressure_changed(Critical);
            }
            !allowed()
        });
        assert!(matches!(read, Err(MediaError::Cancelled)));
        assert_eq!(checks.get(), 2);
        assert_eq!(registry.stats().materialized_bytes, 0);
        assert!(cache.permits_in_flight(batch, AssetKind::Jpeg, 0, Some((8192, 4096).into())));
        assert!(!allowed());
        cache.pressure_changed(Normal);
        assert!(allowed());
        assert_eq!(registry.materialize(&lease).unwrap().len(), MIB + 1);
        drop(lease);
        assert_eq!(registry.stats().read_leased, 0);
        cache.begin(&paths);
        assert!(!allowed());
    }

    #[test]
    fn retained_sample_skips_a_busy_cache_during_draw() {
        let cache = Warm::default();
        let guard = cache.0.lock().unwrap();
        assert!(cache.try_retained_sample().is_none());
        drop(guard);
        assert_eq!(cache.try_retained_sample().unwrap().0, (0, 0));
    }

    #[test]
    fn pressure_check_skips_a_busy_cache_during_draw() {
        use oxy_core::resources::neighbors::MemoryPressure::{Critical, Normal, Warning};

        let cache = Warm::default();
        cache.pressure_changed(Warning);
        assert!(!cache.critical_pressure());
        cache.pressure_changed(Critical);
        let guard = cache.0.lock().unwrap();
        assert!(!cache.critical_pressure());
        drop(guard);
        assert!(cache.critical_pressure());
        cache.pressure_changed(Normal);
        assert!(!cache.critical_pressure());
    }

    #[test]
    fn pressure_stops_distant_publication_without_revoking_the_selected_full() {
        use oxy_core::resources::neighbors::MemoryPressure::{Critical, Normal, Warning};

        let cache = Warm::default();
        let paths = [PathBuf::from("near.jpg"), PathBuf::from("far.jpg")];
        let pixels = || Pixels::Source(NativePixels::Rgba(image::RgbaImage::new(5, 7)));
        let batch = cache.begin(&paths);
        cache.put(batch, paths[0].clone(), b"near", None, pixels());
        let pending = cache
            .publishing(batch, 1, paths[1].clone(), (5, 7), false)
            .unwrap();
        cache.pressure_changed(Warning);
        assert!(cache.available_for(batch, 0).is_some());
        assert!(cache.available_for(batch, 1).is_none());
        pending.put(b"far", None, pixels());
        assert!(!cache.contains(&paths[1]));
        cache.select_for(&paths[0], true);
        cache.pressure_changed(Critical);
        assert_eq!(cache.available_for(batch, 0), Some(LIMIT / 2));
        assert!(cache.take(&paths[0], b"near", None).is_some());
        assert!(
            cache
                .publishing(batch, 0, paths[0].clone(), (8192, 8192), false)
                .is_none()
        );

        cache.pressure_changed(Normal);
        let first = cache.begin(&paths);
        assert!(cache.available_for(first, 0).is_some());
        assert!(cache.available_for(first, 1).is_none());
        let second = cache.begin(&paths);
        assert!(cache.available_for(second, 1).is_some());
        cache.put(second, paths[1].clone(), b"far", None, pixels());
        let pending = cache
            .publishing(second, 0, paths[0].clone(), (5, 7), true)
            .unwrap();
        let selected = cache.select_for(&paths[0], true);
        cache.pressure_changed(Critical);
        assert!(cache.contains(&paths[1]));
        selected.prepare_load();
        assert!(!cache.contains(&paths[1]));
        assert_eq!(pending.available(false), Some(LIMIT));
        pending.put(b"near", None, pixels());
        assert!(cache.take(&paths[0], b"near", None).is_some());
    }

    #[test]
    fn jpeg_conversion_follows_only_the_next_loupe_selection() {
        let cache = Warm::default();
        let path = PathBuf::from("next.jpg");
        let rgb = || NativePixels::Rgb(image::RgbImage::new(1025, 4));
        let generation = cache.begin(std::slice::from_ref(&path));
        let start = || {
            cache
                .publishing(generation, 0, path.clone(), (1025, 4), true)
                .unwrap()
        };
        for bytes in [b"same", b"edit"] {
            let mut pending = start();
            let mut input = Arc::new(b"same".to_vec());
            assert!(pending.release_input(&mut input, 1025 * 4 * 4, || Some(true)));
            assert_eq!(input.capacity(), 0);
            let mut tiles = 0;
            let prepared = Pixels::prepare(rgb(), AssetKind::Jpeg, 0, 0, || {
                if tiles == 1 {
                    let selected = cache.select_for(&path, true);
                    assert!(selected.finishing_prefetch(&path));
                    assert!(!selected.has_prefetched(&path));
                }
                tiles += 1;
                pending.available(tiles == 1)
            })
            .unwrap()
            .unwrap();
            assert_eq!(tiles, 2);
            pending.put(&input, None, prepared);
            assert_eq!(cache.take(&path, bytes, None).is_some(), bytes == b"same");
            assert!(cache.take(&path, bytes, None).is_none());
        }

        for (next, loupe) in [
            (path.as_path(), false),
            (Path::new("different.jpg"), true),
            (path.as_path(), true),
        ] {
            let pending = start();
            cache.select_for(next, loupe);
            if loupe && next == path {
                assert!(pending.available(false).is_some());
                cache.select_for(next, loupe);
            }
            assert!(pending.available(false).is_none());
            pending.put(b"same", None, Pixels::Source(rgb()));
            assert!(!cache.contains(&path));
        }

        // If the selected worker arrived first it must not wait for us
        // or leave a completed duplicate in the cache.
        let pending = start();
        cache.select_for(&path, true);
        assert!(cache.take(&path, b"same", None).is_none());
        assert!(pending.available(false).is_none());
        drop(pending);
        let pending = start();
        cache.select_for(&path, true);
        cache.clear();
        pending.put(b"same", None, Pixels::Source(rgb()));
        assert!(!cache.contains(&path));
    }

    #[test]
    fn nearest_jpeg_keeps_shared_input_and_rechecks_pressure_and_selection_while_hashing() {
        use oxy_core::resources::neighbors::MemoryPressure::{Critical, Normal};
        let cache = Warm::default();
        let path = PathBuf::from("near.jpg");
        let generation = cache.begin(std::slice::from_ref(&path));
        // Fits the normal budget but exceeds the critical-pressure ceiling.
        let dimensions = (8192, 4097);
        let required = dimensions.0 as usize * dimensions.1 as usize * 4;
        let start = || {
            cache
                .publishing(generation, 0, path.clone(), dimensions, true)
                .unwrap()
        };
        let mut input = Arc::new(vec![42; 2 * 1024 * 1024 + 1]);
        let comparing = Arc::clone(&input);
        let mut pending = start();
        assert!(pending.release_input(&mut input, required, || panic!("shared")));
        assert!(Arc::ptr_eq(&comparing, &input));
        assert!(pending.digest.is_none());
        drop(comparing);
        drop(pending);
        for stop in ["shutdown", "pressure", "consumed"] {
            let mut pending = start();
            let mut checks = 0;
            let released = pending.release_input(&mut input, required, || {
                checks += 1;
                if checks == 2 {
                    match stop {
                        "shutdown" => return None,
                        "pressure" => cache.pressure_changed(Critical),
                        _ => {
                            cache.select_for(&path, true);
                            assert!(cache.take(&path, b"new", None).is_none());
                        }
                    }
                }
                Some(true)
            });
            assert!(!released);
            assert_eq!(checks, 2);
            assert!(pending.digest.is_none());
            assert_eq!(input.len(), 2 * 1024 * 1024 + 1);
            cache.pressure_changed(Normal);
        }
    }

    #[test]
    fn selected_full_prevents_a_late_neighbor_digest_from_retaining_pixels() {
        let cache = Warm::default();
        let path = PathBuf::from("next.arw");
        let batch = cache.begin(std::slice::from_ref(&path));
        let pixels = || Pixels::Source(NativePixels::Rgba(image::RgbaImage::new(5, 7)));
        for hit in [false, true] {
            if hit {
                cache.put(batch, path.clone(), b"same", None, pixels());
            }
            let pending = cache
                .publishing(batch, 0, path.clone(), (5, 7), false)
                .unwrap();
            // The neighbor has its pixels, but Full arrives before the digest.
            cache.select_for(&path, true);
            assert_eq!(cache.take(&path, b"same", None).is_some(), hit);
            pending.put(b"same", None, pixels());
            assert_eq!(cache.retained_sample().0.1, 0);
            assert!(!cache.contains(&path));
        }
    }

    #[test]
    fn neighbor_digest_stops_after_full_takes_the_path() {
        let cache = Warm::default();
        let path = PathBuf::from("next.jpg");
        let batch = cache.begin(std::slice::from_ref(&path));
        let pixels = || Pixels::Source(NativePixels::Rgba(image::RgbaImage::new(5, 7)));
        let bytes = vec![42; 2 * 1024 * 1024 + 1];
        let pending = cache
            .publishing(batch, 0, path.clone(), (5, 7), false)
            .unwrap();
        let mut checks = 0;
        pending.publish(&bytes, None, pixels(), || {
            checks += 1;
            if checks == 2 {
                cache.select_for(&path, true);
                assert!(cache.take(&path, &bytes, None).is_none());
            }
            false
        });
        assert_eq!(checks, 2);
        assert!(!cache.contains(&path));

        // A fresh publication must still match an independent one-shot digest.
        cache.put(batch, path.clone(), &bytes, None, pixels());
        let expected: [u8; 32] = Sha256::digest(&bytes).into();
        assert_eq!(cache.0.lock().unwrap().entries[0].digest, expected);
        assert!(cache.take(&path, &bytes, None).is_some());
    }

    #[test]
    fn selected_full_digest_stops_on_replacement_even_after_the_last_chunk() {
        let path = PathBuf::from("first.arw");
        let pixels = || Pixels::Source(NativePixels::Rgba(image::RgbaImage::new(5, 7)));
        let bytes = vec![42; 2 * 1024 * 1024 + 1];
        for leave_at in [2, 4] {
            let cache = Warm::default();
            let generation = cache.begin(std::slice::from_ref(&path));
            cache.put(generation, path.clone(), &bytes, None, pixels());
            let first = cache.select_for(&path, true);
            let mut checks = 0;
            let result = cache.take_for(first.generation, &path, &bytes, None, || {
                checks += 1;
                assert!(cache.0.try_lock().is_ok());
                if checks == leave_at {
                    cache.select_for(Path::new("other.jpg"), true);
                    let next = cache.begin(std::slice::from_ref(&path));
                    cache.put(next, path.clone(), b"new", None, pixels());
                    cache.select_for(&path, true);
                }
                !first.current()
            });
            assert!(matches!(result, Err(oxy_media::MediaError::Cancelled)));
            assert_eq!((checks, cache.hits()), (leave_at, 0));
            assert!(cache.take(&path, b"new", None).is_some());
        }
    }

    #[test]
    fn selected_full_digest_checks_the_last_byte_and_keeps_active_hits_under_pressure() {
        use oxy_core::resources::neighbors::MemoryPressure::Critical;

        let cache = Warm::default();
        let path = PathBuf::from("next.jpg");
        let batch = cache.begin(std::slice::from_ref(&path));
        let pixels = || Pixels::Source(NativePixels::Rgba(image::RgbaImage::new(5, 7)));
        let mut bytes = vec![42; 1024 * 1024 + 1];
        cache.put(batch, path.clone(), &bytes, None, pixels());
        *bytes.last_mut().unwrap() ^= 1;
        assert!(cache.take(&path, &bytes, None).is_none());

        cache.put(batch, path.clone(), &bytes, None, pixels());
        let visit = cache.select_for(&path, true);
        let result = cache.take_for(visit.generation, &path, &bytes, None, || {
            cache.pressure_changed(Critical);
            !visit.current()
        });
        assert!(matches!(result, Ok(Some(_))));
        assert_eq!(cache.hits(), 1);
    }

    #[test]
    fn selected_full_leaves_another_path_and_a_later_visit_intact() {
        let cache = Warm::default();
        let path = PathBuf::from("first.arw");
        let other = Path::new("second.arw");
        let first = cache.select_for(&path, true);
        cache.select_for(other, true);
        let batch = cache.begin(std::slice::from_ref(&path));
        let pending = cache
            .publishing(batch, 0, path.clone(), (5, 7), false)
            .unwrap();
        assert!(cache.take(other, b"same", None).is_none());
        cache.select_for(&path, true);
        let stale = || {
            cache
                .take_for(first.generation, &path, b"same", None, || false)
                .unwrap()
        };
        assert!(stale().is_none());
        let pixels = Pixels::Source(NativePixels::Rgba(image::RgbaImage::new(5, 7)));
        pending.put(b"same", None, pixels);
        assert!(stale().is_none());
        assert!(cache.take(&path, b"same", None).is_some());
        assert_eq!(cache.retained_sample().0.1, 0);
    }

    #[test]
    fn publishing_only_schedules_a_prefetch_recheck() {
        let cache = Warm::default();
        let path = PathBuf::from("next.jpg");
        let other = PathBuf::from("other.jpg");
        let selection = cache.select();
        let paths = std::slice::from_ref(&path);
        let generation = cache.begin(paths);
        // Pause after conversion but before the digest reaches the cache.
        let _pending = cache
            .publishing(generation, 0, path.clone(), (5, 7), false)
            .unwrap();
        assert!(selection.finishing_prefetch(&path));
        assert!(!selection.finishing_prefetch(&other));
        assert!(!cache.contains(&path));
        assert!(cache.take(&path, b"bytes", None).is_none());
        cache.begin(paths);
        assert!(!selection.finishing_prefetch(&path));
        let pixels = || Pixels::Source(NativePixels::Rgba(image::RgbaImage::new(5, 7)));
        cache.put(generation, path.clone(), b"bytes", None, pixels());
        assert!(!cache.contains(&path));
        let current = cache.begin(paths);
        cache.put(current, path.clone(), b"bytes", None, pixels());
        assert!(selection.finishing_prefetch(&path));
        assert!(cache.contains(&path));
        cache.clear();
        assert!(!selection.finishing_prefetch(&path));
    }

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
                Pixels::Source(NativePixels::Rgba(pixels)),
            );
            let display = services.open(
                Request::new(id, path),
                Some(LoupeOptions {
                    has_thumbnail: base,
                    ..Default::default()
                }),
            );
            let detail = display.page.unwrap().recv_blocking();
            if width >= 4096 {
                assert!(matches!(detail, Ok(EarlyPage::Prefetched)));
                let mut loupe = crate::loupe::Loupe {
                    prefetched: true,
                    ..Default::default()
                };
                if !base {
                    assert!(!loupe.take_prefetch_hint(false));
                }
                assert!(loupe.take_prefetch_hint(true));
                assert!(!loupe.take_prefetch_hint(true));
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
        assert_eq!(services.warm.0.lock().unwrap().hits, 2);
        assert!(services.core.shutdown(std::time::Duration::from_secs(3)));
    }

    #[test]
    fn prefetched_raw_can_advance_zoom_over_a_thumbnail_before_fit() {
        let cache = Warm::default();
        let raw = Path::new("selected.ARW");
        let jpeg = Path::new("next.jpg");
        let generation = cache.begin(&[raw.into(), jpeg.into()]);
        let mut loupe = crate::loupe::Loupe::default();
        assert!(!loupe.check_raw_after_draw(true, true, Some(raw), &cache));
        for path in [raw, jpeg] {
            cache.put(
                generation,
                path.into(),
                b"old",
                None,
                Pixels::Source(NativePixels::Rgba(image::RgbaImage::new(5, 7))),
            );
        }
        assert!(!loupe.check_raw_after_draw(true, true, Some(jpeg), &cache));
        assert!(!loupe.check_raw_after_draw(true, false, Some(raw), &cache));
        assert!(!loupe.check_raw_after_draw(false, true, Some(raw), &cache));
        loupe.pending_cycles = 1;
        assert!(loupe.check_raw_after_draw(false, true, Some(raw), &cache));
        loupe.reset();
        assert!(!loupe.check_raw_after_draw(false, true, Some(raw), &cache));
        assert!(loupe.check_raw_after_draw(true, true, Some(raw), &cache));
        // The hint leaves ownership and source validation to the Full worker.
        assert!(cache.contains(raw));
        assert!(cache.take(raw, b"replacement", None).is_none());
        assert!(!loupe.check_raw_after_draw(true, true, Some(raw), &cache));
    }

    fn camera_tiff(name: &str, scratch: &Path) -> (oxy_media::types::PreviewResult, Vec<u8>) {
        use oxy_media::types::{PreviewPriority, RenderLevel};

        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/cameras")
            .join(name);
        let result = oxy_media::preview(
            &path,
            scratch,
            RenderLevel::Full,
            PreviewPriority::Preload,
            AssetKind::Tiff,
            &Default::default(),
        )
        .unwrap();
        let bytes = std::fs::read(&result.path).unwrap();
        (result, bytes)
    }

    #[test]
    #[ignore = "requires nikon_d850.tif"]
    fn distant_camera_tiff_preserves_rgba_hit_when_only_output_fits() {
        let scratch = tempfile::tempdir().unwrap();
        let (result, bytes) = camera_tiff("nikon_d850.tif", scratch.path());
        let encoded = bytes.capacity();
        let size = (result.width, result.height);
        assert_eq!(size, (8256, 5504));

        let cache = Warm::default();
        let paths = ["near.png", "nikon_d850.tif", "small.tif"].map(PathBuf::from);
        let generation = cache.begin(&paths);
        let allowed = |rank, size, input| {
            cache.can_decode_neighbor(generation, AssetKind::Tiff, rank, size, input)
        };
        assert!(allowed(1, size.into(), encoded));
        // A 32 MiB neighbor leaves room for the D850 output alone.
        cache.put(
            generation,
            paths[0].clone(),
            b"near",
            None,
            Pixels::Source(NativePixels::Rgba(image::RgbaImage::new(4096, 2048))),
        );
        let free = cache.available(generation).unwrap();
        assert_eq!(free, LIMIT - 32 * 1024 * 1024);
        assert!(allowed(1, size.into(), 0));
        assert!(allowed(1, size.into(), encoded));
        assert!(allowed(2, (4096, 2048).into(), encoded));
        assert!(cache.contains(&paths[0]));

        let pending = cache
            .publishing(generation, 1, paths[1].clone(), size, false)
            .unwrap();
        let source = oxy_media::zoom_artifact_source(&bytes, &result, || false, || false).unwrap();
        assert_eq!(source.dimensions(), size);
        assert!(matches!(source, NativePixels::Rgba(_)));
        let pixels = Pixels::Source(source);
        let rgba = pixels.storage_bytes();
        assert!(rgba <= free && encoded + rgba > free);
        pending.put(&bytes, result.geometry, pixels);
        assert_eq!(cache.available(generation), Some(free - rgba));
        assert!(cache.contains(&paths[0]));
        let hit = cache.take(&paths[1], &bytes, result.geometry).unwrap();
        assert_eq!(hit.dimensions(), size);
        eprintln!("D850 input={encoded} rgba={rgba} free={free}");
    }

    #[test]
    #[ignore = "requires nikon_z_6.tif"]
    fn distant_camera_tiff_skips_tiles_when_only_output_fits() {
        let scratch = tempfile::tempdir().unwrap();
        let (result, bytes) = camera_tiff("nikon_z_6.tif", scratch.path());
        let source = oxy_media::full_artifact_source(&bytes, &result, || false).unwrap();
        assert!(matches!(source, NativePixels::Rgb(_)));
        assert_eq!(source.dimensions(), (6048, 4024));
        let mut checks = 0;
        let tiles = Pixels::prepare(source, AssetKind::Tiff, 1, bytes.capacity(), || {
            checks += 1;
            Some(98_117_632)
        })
        .unwrap();
        assert!(tiles.is_none());
        assert_eq!(checks, 1);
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
            .try_send(Some(crate::app::services::NeighborBatch {
                id: 1,
                candidates: vec![(raw.clone(), Some((4672, 7008).into()))],
                sharpen: false,
                generation,
            }))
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
        assert_eq!(services.warm.hits(), 1);
        assert!(services.core.shutdown(Duration::from_secs(5)));
    }

    #[test]
    fn stale_decodes_changed_bytes_and_excess_size_are_rejected() {
        let cache = Warm::default();
        let path = PathBuf::from("photo.arw");
        let old = cache.begin(std::slice::from_ref(&path));
        assert!(!cache.0.lock().unwrap().fits(old, 16384, 16384));
        let current = cache.begin(std::slice::from_ref(&path));
        assert_eq!(cache.available(old), None);
        assert_eq!(cache.available(current), Some(LIMIT));
        let put = |generation| {
            cache.put(
                generation,
                path.clone(),
                b"one",
                None,
                Pixels::Source(NativePixels::Rgba(image::RgbaImage::new(5, 7))),
            );
        };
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
