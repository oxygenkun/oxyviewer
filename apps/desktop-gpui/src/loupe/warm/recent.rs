//! The same foreground cache is used with or without directional prefetch.
//! Retain losslessly packed CPU pixels, giving each presentation a fresh GPUI image ID.
use super::{LIMIT, Warm};
use image::Frame;
use oxy_core::contracts::{ImageProjection, ResourceLoadStatus};
use oxy_core::resources::neighbors::MemoryPressure;
use oxy_media::PackedPreview;
use oxy_media::types::{
    ArtifactFacts, AssetKind, ImageOrigin, MediaSatisfaction, PreviewGeometry, PreviewKind,
    RenderLevel,
};
use std::{collections::VecDeque, path::PathBuf, sync::Arc};

// The byte budget is authoritative. Also bound metadata for tiny images.
const RECENT_LIMIT: usize = 16;
const TRIAL: usize = 4;
const AGE_INTERVAL: usize = 32;

#[derive(PartialEq, Eq)]
pub(crate) struct Identity {
    path: PathBuf,
    revision: String,
    valid_at: u64,
    level: RenderLevel,
    kind: PreviewKind,
    geometry: Option<PreviewGeometry>,
    facts: ArtifactFacts,
}

impl Identity {
    pub fn same_source(&self, projection: &ImageProjection) -> bool {
        // The projection token can also change with the cache directory
        // or policy. Only the media revision identifies the file itself.
        self.path == projection.path
            && projection
                .result
                .as_ref()
                .and_then(|result| result.image_facts.as_ref())
                .is_some_and(|facts| self.facts.source.revision_id == facts.source.revision_id)
    }

    pub fn from_projection(projection: &ImageProjection) -> Option<Self> {
        Self::verified(projection, false)
    }

    // A developed RAW or decoded TIFF primary is shareable only during
    // Full decode. Its fitted preview has a separate cache identity.
    pub(crate) fn for_decode(projection: &ImageProjection) -> Option<Self> {
        if projection.level != RenderLevel::Full {
            return None;
        }
        Self::verified(projection, true)
    }

    fn verified(projection: &ImageProjection, in_flight: bool) -> Option<Self> {
        let result = projection.result.as_ref()?;
        let facts = result.image_facts.as_ref()?;
        let eligible = match (AssetKind::from_path(&projection.path)?, projection.level) {
            (AssetKind::Jpeg, RenderLevel::Full) | (AssetKind::Raw, RenderLevel::Preview) => {
                result.satisfaction != Some(MediaSatisfaction::Interim)
            }
            (AssetKind::Raw, RenderLevel::Full) if in_flight => {
                result.kind == PreviewKind::Developed
                    && result.satisfaction == Some(MediaSatisfaction::Satisfied)
                    && facts.source.origin == ImageOrigin::RawSensor
                    && facts.native_detail()
            }
            (AssetKind::Tiff, RenderLevel::Full) if in_flight => {
                result.kind == PreviewKind::Decoded
                    && result.satisfaction == Some(MediaSatisfaction::Satisfied)
                    && facts.source.origin == ImageOrigin::PrimaryImage
                    && facts.native_detail()
            }
            // Cache only a stable HEIF primary preview. The temporary embedded
            // base and independently sharpened Full have different contracts.
            (AssetKind::Heif, RenderLevel::Preview) => {
                result.satisfaction == Some(MediaSatisfaction::Satisfied)
                    && facts.source.origin == ImageOrigin::PrimaryImage
                    && facts.detail.covers_reference()
            }
            (AssetKind::Tiff, RenderLevel::Preview) => {
                // The selected camera rendition and a fallback primary have
                // different facts. Never reuse an interim or a partial image.
                result.satisfaction == Some(MediaSatisfaction::Satisfied)
                    && facts.detail.covers_reference()
            }
            _ => false,
        };
        // The projection revision includes source and policy. Descriptor IDs
        // may change on restoration. Compare the selected candidate, operation
        // history, orientation and exact output geometry instead.
        if !eligible
            || projection.status != ResourceLoadStatus::Ready
            || result.render_level != projection.level
            || projection.source_revision.is_empty()
            || facts.source.revision_id.is_empty()
            || !facts.is_consistent()
            || facts.display_dimensions.0 != (result.width, result.height).into()
        {
            return None;
        }
        Some(Self {
            path: projection.path.clone(),
            revision: projection.source_revision.clone(),
            valid_at: projection.valid_at,
            level: projection.level,
            kind: result.kind,
            geometry: result.geometry,
            facts: facts.clone(),
        })
    }
}

pub(crate) struct Preview {
    pub pixels: PackedPreview,
    pub source_bytes: u64,
}

#[derive(Default)]
pub(super) struct Recent {
    pub(super) generation: u64,
    selected: Option<PathBuf>,
    replacements: usize,
    entries: VecDeque<(Identity, Arc<Preview>)>,
}

impl Recent {
    pub(super) fn selection(&self, cache: &Warm) -> Selection {
        Selection {
            cache: cache.clone(),
            generation: self.generation,
        }
    }

    pub(super) fn bytes(&self) -> usize {
        self.entries
            .iter()
            .map(|(_, p)| p.pixels.storage_bytes())
            .sum()
    }

    pub(super) fn clear(&mut self) -> Self {
        let old = std::mem::take(self);
        self.generation = old.generation + 1;
        old
    }

    // There is at most one retained rendition per path. Keep its original
    // identity and let workers already holding a preview finish using it.
    fn trim_for_selection(&mut self) -> VecDeque<(Identity, Arc<Preview>)> {
        if let Some(index) = self
            .entries
            .iter()
            .position(|(key, _)| Some(&key.path) == self.selected.as_ref())
        {
            self.entries.swap(0, index);
            // When comparing the latest pair, dropping the other Fit
            // forces a new decode on every reversal. Keep an existing
            // pair only if it leaves at least half the pool free.
            let pair = index < 2
                && self.entries.len() >= 2
                && self.entries[0].1.pixels.storage_bytes()
                    + self.entries[1].1.pixels.storage_bytes()
                    <= LIMIT / 2;
            self.entries.split_off(if pair { 2 } else { 1 })
        } else {
            std::mem::take(&mut self.entries)
        }
    }

    fn evict(&mut self) -> (Identity, Arc<Preview>) {
        // Keep the last three visits plus the incoming image, even if a
        // smaller victim alone cannot make room. Evicting from the end of
        // this window lets older images survive scans. Periodically choose
        // the global oldest so untouched images cannot stay indefinitely.
        self.replacements = (self.replacements + 1) % AGE_INTERVAL;
        let oldest = self.entries.len() - 1;
        let victim = if self.replacements == 0 {
            oldest
        } else {
            oldest.min(TRIAL - 1)
        };
        self.entries.remove(victim).unwrap()
    }
}

#[derive(Clone)]
pub(crate) struct Selection {
    cache: Warm,
    pub(super) generation: u64,
}

impl Warm {
    // The undo window already moved the selection and excluded this path
    // from new neighbor batches. A previously admitted digest can still
    // be running. Leave other paths, active readers and Full claims alone.
    pub(crate) fn retire_hidden(&self, path: &std::path::Path) {
        let mut state = self.0.lock().unwrap();
        state.publishing.take_if(|entry| entry.path == path);
        let neighbors: Vec<_> = state.entries.extract_if(.., |e| e.path == path).collect();
        let recent = &mut state.recent;
        if recent.selected.as_deref() == Some(path) {
            // An explicit reopen during undo may still have a Fit to pack.
            recent.selected = None;
        }
        let preview = recent
            .entries
            .iter()
            .position(|(k, _)| k.path == path)
            .and_then(|i| recent.entries.remove(i));
        drop(state);
        drop((neighbors, preview));
    }

    // Capture before dispatch. A delayed job must not repopulate a cleared
    // cache, even when it starts after the clear.
    #[cfg(test)]
    pub(crate) fn select(&self) -> Selection {
        self.select_for(std::path::Path::new(""), false)
    }

    #[cfg(test)]
    pub(crate) fn select_for(&self, path: &std::path::Path, loupe: bool) -> Selection {
        self.select_and_check_trim(path, loupe).0
    }

    pub(crate) fn select_and_check_trim(
        &self,
        path: &std::path::Path,
        loupe: bool,
    ) -> (Selection, bool) {
        let mut state = self.0.lock().unwrap();
        if let Some(pending) = state.publishing.as_mut()
            && pending.conversion_bytes.is_some()
        {
            if !pending.selected && loupe && path == pending.path {
                pending.selected = true;
            } else {
                state.publishing = None;
            }
        }
        // A grid click on the same path can supersede a queued Fit before
        // it trims the previous selection. Wake on the path change itself.
        let wake = state.pressure.is_critical()
            && state.recent.selected.as_deref() != Some(path)
            && !(state.recent.entries.is_empty() && state.entries.is_empty());
        path.clone_into(state.recent.selected.get_or_insert_default());
        state.recent.generation += 1;
        let selection = state.recent.selection(self);
        let waiter = state.waiter.take();
        drop(state);
        if let Some(waiter) = waiter {
            waiter.cancel();
        }
        (selection, wake)
    }

    // The pressure wake can be superseded by a real batch. Either way,
    // inspect the current selection when the neighbor worker is ready.
    pub(crate) fn trim_idle(&self) {
        self.trim(None);
    }

    pub(crate) fn pressure_level(&self) -> MemoryPressure {
        self.0.lock().unwrap().pressure.level()
    }

    fn trim(&self, load: Option<u64>) {
        let mut guard = self.0.lock().unwrap();
        let state = &mut *guard;
        if !state.pressure.is_critical() || load.is_some_and(|id| id != state.recent.generation) {
            return;
        }
        let cap = state.pressure.speculative_bytes(LIMIT, LIMIT);
        let neighbors: Vec<_> = state
            .entries
            .extract_if(.., |entry| {
                Some(&entry.path) != state.recent.selected.as_ref()
                    && !(load.is_none() && entry.nearest && entry.pixels.storage_bytes() <= cap)
            })
            .collect();
        let previews = state.recent.trim_for_selection();
        drop(guard);
        drop((neighbors, previews));
    }
}

impl Selection {
    // The next selection will plan its own neighbors.
    pub(crate) fn prepare_load(&self) {
        self.cache.trim(Some(self.generation));
    }

    pub fn available(&self) -> usize {
        let state = self.cache.0.lock().unwrap();
        if state.recent.generation == self.generation {
            state.remaining()
        } else {
            0
        }
    }

    pub fn has_prefetched(&self, path: &std::path::Path) -> bool {
        self.cache.contains(path)
    }

    pub fn finishing_prefetch(&self, path: &std::path::Path) -> bool {
        let state = self.cache.0.lock().unwrap();
        state.publishing.as_ref().is_some_and(|p| p.path == path) || state.contains(path)
    }

    pub fn get(&self, key: &Identity) -> Option<Arc<Preview>> {
        let mut state = self.cache.0.lock().unwrap();
        let critical = state.pressure.is_critical();
        let recent = &mut state.recent;
        if self.generation != recent.generation {
            return None;
        }
        let index = recent
            .entries
            .iter()
            .position(|(k, _)| k.path == key.path)?;
        let old = &recent.entries[index].0;
        if old != key {
            // Critical pressure disables replacement on write. Retire the old
            // pixels only when the file itself changed, even within a pair.
            if critical && old.facts.source.revision_id != key.facts.source.revision_id {
                let retired = recent.entries.remove(index);
                drop(state);
                drop(retired);
            }
            return None;
        }
        let entry = recent.entries.remove(index)?;
        let preview = Arc::clone(&entry.1);
        recent.entries.push_front(entry);
        Some(preview)
    }

    pub fn current(&self) -> bool {
        self.generation == self.cache.0.lock().unwrap().recent.generation
    }

    pub fn remember(&self, key: Identity, frame: &Frame, source_bytes: u64) {
        self.remember_with_budget(key, frame, source_bytes, LIMIT);
    }

    fn can_remember(
        &self,
        state: &super::State,
        key: &Identity,
        size: usize,
        budget: usize,
    ) -> bool {
        if self.generation != state.recent.generation
            || state.recent.selected.is_none()
            || state.pressure.is_critical()
            || size > budget
        {
            return false;
        }
        // The selected Full may be waiting for the fitted frame before take()
        // validates its bytes and geometry. Keep it and the previous visits
        // ahead of caching a second copy of the frame we are about to display.
        // A conversion claimed during a switch has no entry to protect
        // yet. Leave space for it without evicting speculative entries.
        if let Some(pending) = &state.publishing
            && pending.selected
            && pending.path == key.path
            && let Some(reserved) = pending.conversion_bytes
            && reserved > (budget - size).saturating_sub(state.used())
        {
            return false;
        }
        let selected: usize = state
            .entries
            .iter()
            .filter(|entry| entry.path == key.path)
            .map(|entry| entry.pixels.storage_bytes())
            .sum();
        if selected == 0 {
            return true;
        }
        let previous: usize = state
            .recent
            .entries
            .iter()
            .filter(|(old, _)| old.path != key.path)
            .map(|(_, preview)| preview.pixels.storage_bytes())
            .sum();
        selected + previous <= budget - size
    }

    fn remember_with_budget(&self, key: Identity, frame: &Frame, source_bytes: u64, budget: usize) {
        if frame.buffer().as_raw().len() > LIMIT {
            return;
        }
        // A new selection or pressure signal can invalidate this optional
        // copy. The admission lock never spans pixel work.
        let Some(pixels) = PackedPreview::pack_if(frame.buffer(), |size| {
            self.can_remember(&self.cache.0.lock().unwrap(), &key, size, budget)
        }) else {
            return;
        };
        let preview = Arc::new(Preview {
            pixels,
            source_bytes,
        });
        self.remember_packed(key, preview, budget);
    }

    fn remember_packed(&self, key: Identity, preview: Arc<Preview>, budget: usize) {
        // Pressure and the selected photo can both change during packing.
        let size = preview.pixels.storage_bytes();
        let mut state = self.cache.0.lock().unwrap();
        if !self.can_remember(&state, &key, size, budget) {
            return;
        }
        // A newer version supersedes the same path. Discard speculative
        // neighbors before sacrificing the most recently displayed previews.
        let mut evicted = Vec::new();
        let mut neighbors = Vec::new();
        let entries = &mut state.recent.entries;
        if let Some(index) = entries.iter().position(|(k, _)| k.path == key.path) {
            evicted.push(entries.remove(index).unwrap());
        }
        if entries.len() >= RECENT_LIMIT {
            evicted.push(state.recent.evict());
        }
        while state.used() > budget - size {
            if let Some(index) = state
                .entries
                .iter()
                .rposition(|entry| entry.path != key.path)
            {
                neighbors.push(state.entries.remove(index));
            } else {
                evicted.push(state.recent.evict());
            }
        }
        state.recent.entries.push_front((key, preview));
        drop(state);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::Pixels;
    use super::*;
    use image::RgbaImage;
    use oxy_media::NativePixels;
    use oxy_media::types::{
        ByteIntegrity, DetailCoverage, DisplayDimensions, EncodedDimensions, ImageOperation,
        PreviewContentRect, PreviewResult, Sampling, SourceImage,
    };

    pub(crate) fn projection() -> ImageProjection {
        let size = DisplayDimensions((8, 6).into());
        let encoded = EncodedDimensions(size.0);
        let facts = ArtifactFacts {
            exif_orientation: 1,
            source: SourceImage {
                exif_orientation: 1,
                revision_id: "source".into(),
                candidate_id: "camera-preview".into(),
                origin: ImageOrigin::EmbeddedPreview,
                encoded_dimensions: Some(encoded),
                display_dimensions: size,
            },
            encoded_dimensions: encoded,
            display_dimensions: size,
            detail: DetailCoverage {
                reference_dimensions: size,
                region: PreviewContentRect {
                    x: 0,
                    y: 0,
                    width: 8,
                    height: 6,
                },
                sampled_dimensions: size,
                sampling: Sampling::Native,
            },
            processing: Vec::new(),
            byte_integrity: ByteIntegrity::SourcePayload,
        };
        ImageProjection {
            path: "test.arw".into(),
            source_revision: "revision".into(),
            state_revision: 1,
            valid_at: 1,
            status: ResourceLoadStatus::Ready,
            level: RenderLevel::Preview,
            result: Some(PreviewResult {
                path: "artifact.jpg".into(),
                image_facts: Some(facts),
                geometry: None,
                width: 8,
                height: 6,
                kind: PreviewKind::Embedded,
                render_level: RenderLevel::Preview,
                resource: None,
                satisfaction: Some(MediaSatisfaction::Satisfied),
                persistence: None,
                diagnostics: None,
            }),
            error: None,
        }
    }

    #[test]
    fn raw_zoom_charges_both_decodes_and_requires_full_camera_coverage() {
        let mut p = projection();
        let request = oxy_core::resources::service::LoupeRequest::new(1, p.path.clone());
        let result = p.result.as_mut().unwrap();
        assert_eq!(request.raw_zoom_bytes(result, 80), None);
        let facts = result.image_facts.as_mut().unwrap();
        let size = DisplayDimensions((6000, 4000).into());
        result.width = size.0.width;
        result.height = size.0.height;
        facts.display_dimensions = size;
        facts.encoded_dimensions = EncodedDimensions(size.0);
        facts.source.display_dimensions = size;
        facts.source.encoded_dimensions = Some(facts.encoded_dimensions);
        facts.detail.sampled_dimensions = size;
        facts.detail.reference_dimensions = DisplayDimensions((6024, 4020).into());
        facts.detail.region.width = 6024;
        facts.detail.region.height = 4020;
        let required = 4 * (2 * 6024 * 4020 + 4096 * (4096_u32 * 4020).div_ceil(6024) as usize)
            + 3 * 2_503_756;
        assert_eq!(request.raw_zoom_bytes(result, 2_503_756), Some(required));
        assert_eq!(request.raw_zoom_bytes(result, usize::MAX), None);
        result.satisfaction = Some(MediaSatisfaction::Interim);
        assert_eq!(request.raw_zoom_bytes(result, 80), None);
        result.satisfaction = Some(MediaSatisfaction::Satisfied);
        let facts = result.image_facts.as_mut().unwrap();
        facts.detail.reference_dimensions = DisplayDimensions((6024, 4500).into());
        facts.detail.region.height = 4500;
        assert_eq!(request.raw_zoom_bytes(result, 80), None);
        let facts = result.image_facts.as_mut().unwrap();
        facts.detail.reference_dimensions = DisplayDimensions((6024, 4020).into());
        facts.detail.region.height = 4000;
        assert_eq!(request.raw_zoom_bytes(result, 80), None);
        let facts = result.image_facts.as_mut().unwrap();
        facts.detail.region.height = 4020;
        facts.source.origin = ImageOrigin::RawSensor;
        assert_eq!(request.raw_zoom_bytes(result, 80), None);
    }

    #[test]
    fn heif_requires_a_satisfied_primary_preview_covering_the_frame() {
        let mut p = projection();
        p.path = "test.HIF".into();
        assert!(Identity::from_projection(&p).is_none());
        let result = p.result.as_mut().unwrap();
        result.kind = PreviewKind::Decoded;
        result.image_facts.as_mut().unwrap().source.origin = ImageOrigin::PrimaryImage;
        for ext in ["HIF", "HEIC", "heif"] {
            p.path.set_extension(ext);
            assert!(Identity::from_projection(&p).is_some());
        }
        for satisfaction in [None, Some(MediaSatisfaction::Interim)] {
            p.result.as_mut().unwrap().satisfaction = satisfaction;
            assert!(Identity::from_projection(&p).is_none());
        }
        p.result.as_mut().unwrap().satisfaction = Some(MediaSatisfaction::Satisfied);
        for level in [RenderLevel::Full, RenderLevel::Thumbnail] {
            p.level = level;
            p.result.as_mut().unwrap().render_level = level;
            assert!(Identity::from_projection(&p).is_none());
        }
        p.level = RenderLevel::Preview;
        let result = p.result.as_mut().unwrap();
        result.render_level = p.level;
        result.image_facts.as_mut().unwrap().detail.region.width -= 1;
        assert!(Identity::from_projection(&p).is_none());
    }

    fn jpeg_projection() -> ImageProjection {
        let mut p = projection();
        p.path = "test.jpg".into();
        p.level = RenderLevel::Full;
        let result = p.result.as_mut().unwrap();
        result.render_level = RenderLevel::Full;
        result.kind = PreviewKind::Original;
        p
    }

    #[test]
    fn jpeg_overlap_distinguishes_policy_changes_from_file_replacement() {
        let mut p = jpeg_projection();
        let key = Identity::from_projection(&p).unwrap();
        p.source_revision = "new-cache-directory".into();
        assert!(key.same_source(&p));
        assert!(Identity::from_projection(&p).unwrap() != key);
        p.path = "different.jpg".into();
        assert!(!key.same_source(&p));
        p.path = key.path.clone();
        let result = p.result.as_mut().unwrap();
        result.image_facts.as_mut().unwrap().source.revision_id = "replaced".into();
        assert!(!key.same_source(&p));
    }

    #[test]
    fn rechecks_candidate_processing_and_generation() {
        let mut p = projection();
        let key = |p: &ImageProjection| Identity::from_projection(p).unwrap();
        let cache = Warm::default();
        let first = cache.select();
        let frame = Frame::new(RgbaImage::new(8, 6));
        first.remember(key(&p), &frame, 100);
        let second = cache.select();
        first.remember(key(&p), &frame, 200);
        assert_eq!(second.get(&key(&p)).unwrap().source_bytes, 100);
        fn facts(p: &mut ImageProjection) -> &mut ArtifactFacts {
            p.result.as_mut().unwrap().image_facts.as_mut().unwrap()
        }
        facts(&mut p).source.candidate_id.push('2');
        assert!(second.get(&key(&p)).is_none());
        facts(&mut p).source.candidate_id.pop();
        facts(&mut p).processing.push(ImageOperation::Sharpen);
        assert!(second.get(&key(&p)).is_none());
        cache.clear();
        second.remember(key(&p), &frame, 200);
        assert!(cache.select().get(&key(&p)).is_none());
        facts(&mut p).source.revision_id.clear();
        assert!(Identity::from_projection(&p).is_none());
    }

    #[test]
    fn developed_raw_can_share_an_in_flight_decode_without_reusing_its_fit() {
        let mut p = projection();
        assert!(Identity::for_decode(&p).is_none());
        p.level = RenderLevel::Full;
        let result = p.result.as_mut().unwrap();
        result.render_level = p.level;
        result.kind = PreviewKind::Developed;
        assert!(Identity::for_decode(&p).is_none());
        let result = p.result.as_mut().unwrap();
        let facts = result.image_facts.as_mut().unwrap();
        facts.source.origin = ImageOrigin::RawSensor;
        facts.byte_integrity = ByteIntegrity::Reencoded;
        result.satisfaction = Some(MediaSatisfaction::Interim);
        assert!(Identity::for_decode(&p).is_none());
        p.result.as_mut().unwrap().satisfaction = Some(MediaSatisfaction::Satisfied);
        check_native_handoff(p);
    }

    #[test]
    fn tiff_handoff_requires_a_complete_decoded_primary() {
        let mut p = projection();
        p.path = "test.tif".into();
        assert!(Identity::for_decode(&p).is_none());
        p.level = RenderLevel::Full;
        let result = p.result.as_mut().unwrap();
        result.render_level = p.level;
        result.kind = PreviewKind::Decoded;
        // An embedded rendition must never stand in for a native primary.
        assert!(Identity::for_decode(&p).is_none());
        let result = p.result.as_mut().unwrap();
        let facts = result.image_facts.as_mut().unwrap();
        facts.source.origin = ImageOrigin::PrimaryImage;
        facts.source.candidate_id = "primary".into();
        facts.byte_integrity = ByteIntegrity::Reencoded;
        result.satisfaction = Some(MediaSatisfaction::Interim);
        assert!(Identity::for_decode(&p).is_none());
        let result = p.result.as_mut().unwrap();
        result.satisfaction = Some(MediaSatisfaction::Satisfied);
        result.kind = PreviewKind::System;
        assert!(Identity::for_decode(&p).is_none());
        p.result.as_mut().unwrap().kind = PreviewKind::Decoded;
        check_native_handoff(p);
    }

    fn check_native_handoff(mut p: ImageProjection) {
        assert!(Identity::from_projection(&p).is_none());
        let neighbor = Arc::new(vec![1, 2, 3]);
        let mut bytes = Arc::new(vec![1, 2, 3]);
        let original = Arc::downgrade(&bytes);
        let cache = Warm::default();
        let batch = cache.begin(std::slice::from_ref(&p.path));
        let key = Identity::for_decode(&p).unwrap();
        let producer = cache.decoding(batch, key, &neighbor).unwrap();
        let selected = cache.select_for(&p.path, true);
        let key = Identity::for_decode(&p).unwrap();
        p.valid_at += 1;
        let other = Identity::for_decode(&p).unwrap();
        let deliver = || {
            if producer.owner() == Some(2) {
                assert!(original.upgrade().is_none());
                let (_, tx) = producer.finish().unwrap();
                tx.try_send(NativePixels::Rgba(RgbaImage::new(8, 6)))
                    .unwrap();
            }
            !selected.current()
        };
        assert!(cache.join(2, &other, &mut bytes, false, deliver).is_none());
        assert!(original.upgrade().is_some());
        let mut changed = Arc::new(vec![1, 2, 4]);
        assert!(cache.join(2, &key, &mut changed, false, deliver).is_none());
        assert_eq!(changed.as_slice(), [1, 2, 4]);
        let received = cache.join(2, &key, &mut bytes, false, deliver);
        assert!(Arc::ptr_eq(&bytes, &neighbor));
        assert_eq!(received.unwrap().dimensions(), (8, 6));
        assert!(producer.finish().is_none());

        let facts = p.result.as_mut().unwrap().image_facts.as_mut().unwrap();
        facts.detail.region.width -= 1;
        assert!(Identity::for_decode(&p).is_none());
    }

    #[test]
    fn only_matching_jpeg_full_can_claim_a_decode_before_invalidation() {
        let cache = Warm::default();
        let mut p = jpeg_projection();
        let key = || Identity::from_projection(&jpeg_projection()).unwrap();
        let mut bytes = Arc::new(vec![1, 2, 3]);
        let generation = cache.begin(std::slice::from_ref(&p.path));
        let producer = cache.decoding(generation, key(), &bytes).unwrap();
        p.valid_at += 1;
        let other = Identity::from_projection(&p).unwrap();
        assert!(cache.join(2, &other, &mut bytes, false, || false).is_none());
        let mut changed = Arc::new(vec![1, 2, 4]);
        assert!(
            cache
                .join(2, &key(), &mut changed, false, || false)
                .is_none()
        );
        assert!(cache.join(2, &key(), &mut bytes, false, || true).is_none());
        assert!(producer.owner().is_none());
        cache.clear();
        assert!(cache.decoding(generation, key(), &bytes).is_none());
        assert!(cache.join(2, &key(), &mut bytes, false, || false).is_none());
    }

    #[test]
    fn jpeg_decode_handoff_stops_comparing_on_switch_and_checks_the_last_byte() {
        use super::super::VERIFICATION_CHUNK;
        use std::cell::Cell;

        let cache = Warm::default();
        let key = || Identity::from_projection(&jpeg_projection()).unwrap();
        let batch = cache.begin(&["test.jpg".into()]);
        let input = Arc::new(vec![42; 2 * VERIFICATION_CHUNK + 1]);
        let producer = cache.decoding(batch, key(), &input).unwrap();
        let mut full = Arc::new(input.as_ref().clone());
        for stop_after in [0, 1, 3] {
            // The first check precedes comparison. A switch after 1 MiB
            // must skip the remaining 1 MiB + 1, before claiming the decode.
            let checks = Cell::new(0);
            let result = cache.join(2, &key(), &mut full, false, || {
                assert!(!producer.has_waiter());
                let completed = checks.get();
                checks.set(completed + 1);
                completed == stop_after
            });
            assert!(result.is_none());
            assert_eq!(checks.get(), stop_after + 1);
            assert!(!Arc::ptr_eq(&full, &input));
        }

        // Reject both a differing tail and an otherwise equal prefix.
        for truncate in [false, true] {
            let changed = Arc::get_mut(&mut full).unwrap();
            if truncate {
                changed.pop();
            } else {
                *changed.last_mut().unwrap() ^= 1;
            }
            let result = cache.join(3, &key(), &mut full, false, || {
                assert!(!producer.has_waiter());
                false
            });
            assert!(result.is_none());
        }

        // The same immutable allocation requires no byte walk.
        let mut shared = Arc::clone(&input);
        let checks = Cell::new(0);
        let result = cache.join(4, &key(), &mut shared, false, || {
            checks.set(checks.get() + 1);
            if checks.get() == 1 {
                return false;
            }
            assert_eq!(producer.owner(), Some(4));
            true
        });
        assert!(result.is_none());
        assert_eq!(checks.get(), 2);
        assert!(!producer.has_waiter());
    }

    #[test]
    fn jpeg_decode_handoff_keeps_only_existing_claims_when_prefetch_stops() {
        let key = || Identity::from_projection(&jpeg_projection()).unwrap();
        let mut bytes = Arc::new(vec![1, 2, 3]);
        let cache = Warm::default();
        let generation = cache.begin(&["test.jpg".into()]);
        let pending = cache.decoding(generation, key(), &bytes).unwrap();
        // Stop after the byte comparison, before registration.
        let late = cache.join(2, &key(), &mut bytes, false, || {
            cache.begin(&[]);
            false
        });
        assert!(late.is_none());
        assert!(pending.owner().is_none());
        assert!(cache.join(2, &key(), &mut bytes, false, || false).is_none());

        for before_finish in [true, false] {
            let generation = cache.begin(&["test.jpg".into()]);
            let producer = cache.decoding(generation, key(), &bytes).unwrap();
            cache.select();
            let received = cache.join(3, &key(), &mut bytes, false, || {
                if producer.owner() == Some(3) {
                    if before_finish {
                        cache.begin(&[]);
                        assert_eq!(producer.owner(), Some(3));
                    }
                    let (owner, tx) = producer.finish().unwrap();
                    assert_eq!(owner, 3);
                    if !before_finish {
                        cache.begin(&[]);
                    }
                    tx.try_send(NativePixels::Rgba(RgbaImage::new(8, 6)))
                        .unwrap();
                }
                false
            });
            assert!(received.is_some());
            assert!(cache.available(generation).is_none());
            assert!(producer.finish().is_none());
        }
    }

    #[test]
    fn pressure_preserves_an_in_flight_decode_claimed_by_the_current_full() {
        use oxy_core::resources::neighbors::MemoryPressure;
        let key = Identity::from_projection(&jpeg_projection()).unwrap();
        let mut bytes = Arc::new(vec![1, 2, 3]);
        let cache = Warm::default();
        let batch = cache.begin(std::slice::from_ref(&key.path));
        let source = Identity::from_projection(&jpeg_projection()).unwrap();
        let producer = cache.decoding(batch, source, &bytes).unwrap();
        let selection = cache.select_for(&key.path, true);
        let received = cache.join(2, &key, &mut bytes, false, || {
            if producer.owner() == Some(2) {
                cache.pressure_changed(MemoryPressure::Critical);
                selection.prepare_load();
                assert!(cache.available_for(batch, 1).is_none());
                let (owner, tx) = producer.finish().unwrap();
                assert_eq!(owner, 2);
                tx.try_send(NativePixels::Rgba(RgbaImage::new(8, 6)))
                    .unwrap();
            }
            false
        });
        assert_eq!(received.unwrap().dimensions(), (8, 6));
    }

    #[test]
    fn jpeg_decode_handoff_lends_color_conversion_only_to_the_current_zoom() {
        let cache = Warm::default();
        let mut bytes = Arc::new(vec![1, 2, 3]);
        let key = || Identity::from_projection(&jpeg_projection()).unwrap();
        let batch = cache.begin(&["test.jpg".into()]);
        let producer = cache.decoding(batch, key(), &bytes).unwrap();

        for centered in [false, true] {
            assert_eq!(producer.zoom_owner(), None);
            let claimed = std::cell::Cell::new(false);
            let received = cache.join(2, &key(), &mut bytes, centered, || {
                if producer.owner() == Some(2) {
                    claimed.set(true);
                    assert_eq!(producer.zoom_owner(), centered.then_some(2));
                    if centered {
                        cache.begin(&[]);
                        assert_eq!(producer.zoom_owner(), Some(2));
                    }
                    cache.select();
                    assert_eq!(producer.zoom_owner(), None);
                }
                false
            });
            assert!(claimed.get());
            assert!(received.is_none());
        }
    }

    #[test]
    fn jpeg_decode_handoff_rejects_a_claim_after_selection_change_or_clear() {
        for (clear, disable) in [(false, false), (true, false), (false, true), (true, true)] {
            let cache = Warm::default();
            let key = || Identity::from_projection(&jpeg_projection()).unwrap();
            let mut bytes = Arc::new(vec![1, 2, 3]);
            let generation = cache.begin(&["test.jpg".into()]);
            let producer = cache.decoding(generation, key(), &bytes).unwrap();
            let claimed = std::cell::Cell::new(false);
            let received = cache.join(2, &key(), &mut bytes, false, || {
                if producer.owner() == Some(2) {
                    claimed.set(true);
                    if disable {
                        cache.begin(&[]);
                        assert_eq!(producer.owner(), Some(2));
                    }
                    if clear {
                        cache.clear();
                    } else {
                        cache.select();
                    }
                    // The only sender must disconnect even while native decode
                    // is blocked and the Full worker cannot poll cancellation.
                    assert!(!producer.has_waiter());
                    assert!(producer.owner().is_none());
                    assert!(producer.finish().is_none());
                }
                false
            });
            assert!(claimed.get());
            assert!(received.is_none());
        }
    }

    #[test]
    fn jpeg_decode_handoff_old_waiter_cannot_withdraw_a_later_claim() {
        let cache = Warm::default();
        let key = || Identity::from_projection(&jpeg_projection()).unwrap();
        let mut bytes = Arc::new(vec![1, 2, 3]);
        let generation = cache.begin(&["test.jpg".into()]);
        let producer = cache.decoding(generation, key(), &bytes).unwrap();
        // A selection change during validation must prevent late registration.
        let late = cache.join(2, &key(), &mut bytes, false, || {
            assert!(!producer.has_waiter());
            cache.select();
            false
        });
        assert!(late.is_none());
        let retired = std::cell::Cell::new(None);
        let first = cache.join(2, &key(), &mut bytes, false, || {
            if producer.owner() == Some(2) {
                retired.set(cache.0.lock().unwrap().waiter.clone());
                cache.select();
            }
            false
        });
        assert!(first.is_none());
        // Even a reused request ID must not let a late cancellation affect
        // the new selection while the same native decode is still running.
        let second = cache.join(2, &key(), &mut bytes, false, || {
            if producer.owner() == Some(2) {
                retired.take().unwrap().cancel();
                let (_, tx) = producer.finish().unwrap();
                tx.try_send(NativePixels::Rgba(RgbaImage::new(8, 6)))
                    .unwrap();
            }
            false
        });
        assert!(second.is_some());
    }

    #[test]
    fn jpeg_decode_handoff_rechecks_selection_while_the_producer_is_alive() {
        for deliver_before_cancel in [false, true] {
            let cache = Warm::default();
            let key = || Identity::from_projection(&jpeg_projection()).unwrap();
            let mut bytes = Arc::new(vec![1, 2, 3]);
            let generation = cache.begin(&["test.jpg".into()]);
            let producer = cache.decoding(generation, key(), &bytes).unwrap();
            let sent = std::cell::RefCell::new(None);
            let pixels = || NativePixels::Rgba(RgbaImage::new(8, 6));
            let result = cache.join(2, &key(), &mut bytes, false, || {
                if sent.borrow().is_some() {
                    return true;
                }
                if producer.owner() != Some(2) {
                    return false;
                }
                // Change selection either at claim or between sending and
                // consuming the native result.
                if deliver_before_cancel {
                    let (_, tx) = producer.finish().unwrap();
                    tx.try_send(pixels()).unwrap();
                    sent.replace(Some(tx));
                    return false;
                }
                true
            });
            assert!(result.is_none());
            assert!(producer.owner().is_none());
            assert_eq!(sent.borrow().is_some(), deliver_before_cancel);
            if let Some(tx) = sent.take() {
                assert!(matches!(
                    tx.try_send(pixels()),
                    Err(std::sync::mpsc::TrySendError::Disconnected(_))
                ));
            }
        }
    }

    #[test]
    fn jpeg_decode_handoff_allows_a_return_only_before_delivery() {
        let cache = Warm::default();
        let key = || Identity::from_projection(&jpeg_projection()).unwrap();
        let mut bytes = Arc::new(vec![1, 2, 3]);
        let generation = cache.begin(&["test.jpg".into()]);
        let producer = cache.decoding(generation, key(), &bytes).unwrap();
        // Select B, switch back to A while waiting, then return to B
        // before the same native decode finishes.
        let claimed = std::cell::Cell::new(false);
        assert!(
            cache
                .join(2, &key(), &mut bytes, false, || {
                    claimed.set(producer.owner() == Some(2));
                    claimed.get()
                })
                .is_none()
        );
        assert!(claimed.get());
        assert!(producer.owner().is_none());
        let image = RgbaImage::new(8, 6);
        let address = image.as_ptr();
        let pixels = std::cell::Cell::new(Some(image));
        let received = cache.join(4, &key(), &mut bytes, false, || {
            if producer.owner() == Some(4) {
                let (id, tx) = producer.finish().unwrap();
                assert_eq!(id, 4);
                tx.try_send(NativePixels::Rgba(pixels.take().unwrap()))
                    .unwrap();
            }
            false
        });
        let Some(NativePixels::Rgba(received)) = received else {
            panic!("expected the second selection to receive the original allocation");
        };
        assert_eq!(received.as_ptr(), address);
        assert!(
            cache
                .join(5, &key(), &mut bytes, false, || {
                    assert!(producer.owner().is_none());
                    false
                })
                .is_none()
        );
    }

    #[test]
    fn jpeg_decode_handoff_keeps_fit_readable_and_shares_the_fallback_input() {
        let cache = Warm::default();
        let key = || Identity::from_projection(&jpeg_projection()).unwrap();
        let generation = cache.begin(&["test.jpg".into()]);
        let neighbor = Arc::new(vec![1, 2, 3]);
        let producer = cache.decoding(generation, key(), &neighbor).unwrap();
        let mut padded = Vec::with_capacity(128);
        padded.extend_from_slice(&neighbor);
        let mut full = Arc::new(padded);
        let original = Arc::downgrade(&full);
        let fit = std::cell::Cell::new(Some(Arc::clone(&full)));
        let received = cache.join(2, &key(), &mut full, false, || {
            if producer.owner() == Some(2) {
                let reader = fit.take().unwrap();
                assert_eq!(reader.as_slice(), neighbor.as_slice());
                assert_eq!(Arc::strong_count(&reader), 1);
                drop(reader);
                assert!(original.upgrade().is_none());
                // Disconnect without delivering pixels, forcing Full to retry.
                drop(producer.finish().unwrap());
            }
            false
        });
        assert!(received.is_none());
        assert!(Arc::ptr_eq(&full, &neighbor));
        assert_eq!(full.capacity(), neighbor.capacity());
        drop((producer, neighbor));
        assert_eq!(full.as_slice(), [1, 2, 3]);
    }

    #[test]
    fn jpeg_decode_handoff_moves_pixels_once_and_wakes_on_failure_or_clear() {
        use std::time::{Duration, Instant};
        for outcome in ["success", "failed", "cleared"] {
            let cache = Warm::default();
            let key = || Identity::from_projection(&jpeg_projection()).unwrap();
            let bytes = Arc::new(vec![1, 2, 3]);
            let generation = cache.begin(&["test.jpg".into()]);
            let producer = cache.decoding(generation, key(), &bytes).unwrap();
            let mut full = Arc::new(vec![1, 2, 3]);
            let mut other = Arc::new(vec![1, 2, 3]);
            std::thread::scope(|scope| {
                let delivery = scope.spawn(|| cache.join(2, &key(), &mut full, false, || false));
                let start = Instant::now();
                while producer.owner().is_none() {
                    assert!(start.elapsed() < Duration::from_secs(2));
                    std::thread::yield_now();
                }
                assert_eq!(producer.owner(), Some(2));
                assert!(cache.join(3, &key(), &mut other, false, || false).is_none());
                assert!(!Arc::ptr_eq(&other, &bytes));
                match outcome {
                    "success" => {
                        let (_, tx) = producer.finish().unwrap();
                        let image = RgbaImage::new(8, 6);
                        let address = image.as_ptr();
                        tx.send(NativePixels::Rgba(image)).unwrap();
                        let Some(NativePixels::Rgba(received)) = delivery.join().unwrap() else {
                            panic!("expected transferred pixels");
                        };
                        assert_eq!(received.as_ptr(), address);
                    }
                    "failed" => {
                        drop(producer);
                        assert!(delivery.join().unwrap().is_none());
                    }
                    _ => {
                        let (_, tx) = producer.finish().unwrap();
                        cache.clear();
                        assert!(delivery.join().unwrap().is_none());
                        assert!(tx.send(NativePixels::Rgba(RgbaImage::new(8, 6))).is_err());
                    }
                }
            });
            assert!(Arc::ptr_eq(&full, &bytes));
        }
    }

    fn key(id: usize) -> Identity {
        let mut p = projection();
        p.path = format!("{id}.arw").into();
        Identity::from_projection(&p).unwrap()
    }

    #[test]
    fn recent_previews_share_neighbor_budget_and_bound_small_images() {
        let cache = Warm::default();
        let frame = Frame::new(RgbaImage::new(8, 6));
        let generation = cache.begin(&[]);
        assert!(cache.0.lock().unwrap().fits(generation, 8192, 8192));
        for id in 0..RECENT_LIMIT {
            cache.select().remember(key(id), &frame, 100);
        }
        assert!(!cache.0.lock().unwrap().fits(generation, 8192, 8192));
        let selected = cache.select();
        assert!(selected.get(&key(0)).is_some());
        selected.remember(key(RECENT_LIMIT), &frame, 100);
        assert_eq!(cache.0.lock().unwrap().recent.entries.len(), RECENT_LIMIT);
        assert!(selected.get(&key(0)).is_some());
    }

    // Scale pixel counts and the byte budget by the same factor. This keeps
    // the exact 2731x4096 and 1280x1920 capacity boundary without a 256 MiB test.
    const BUDGET: usize = LIMIT / 4096;
    fn opaque(w: u32, h: u32) -> Frame {
        Frame::new(RgbaImage::from_pixel(w, h, image::Rgba([23, 97, 201, 255])))
    }

    #[test]
    fn idle_pressure_releases_old_previews_when_the_grid_supersedes_fit_for_the_same_path() {
        use oxy_core::resources::neighbors::MemoryPressure;

        let cache = Warm::default();
        let frame = opaque(8, 6);
        let first = cache.select_for(&key(1).path, true);
        first.remember(key(1), &frame, 101);
        let reader = first.get(&key(1)).unwrap();
        cache
            .select_for(&key(2).path, true)
            .remember(key(2), &frame, 102);
        let near = key(4).path;
        let batch = cache.begin(std::slice::from_ref(&near));
        let pixels = Pixels::Source(NativePixels::Rgba(RgbaImage::new(8, 6)));
        cache.put(batch, near.clone(), b"input", None, pixels);
        cache.pressure_changed(MemoryPressure::Critical);
        cache.trim_idle();
        let before = cache.retained_sample().0;
        assert!(before.0 > 0 && before.1 > 0);

        let path = key(3).path;
        // A reversal before the wake runs still protects the comparison pair.
        let (superseded, wake) = cache.select_and_check_trim(&path, true);
        let returning = cache.select_for(&key(1).path, true);
        if wake {
            cache.trim_idle();
        }
        superseded.prepare_load();
        assert_eq!(cache.retained_sample().0, before);
        assert!(Arc::ptr_eq(&returning.get(&key(1)).unwrap(), &reader));

        // Select another photo, then click it in the grid before its Fit
        // worker starts. No subsequent pressure event or batch is coming.
        let (fit, wake) = cache.select_and_check_trim(&path, true);
        let (_, repeated) = cache.select_and_check_trim(&path, false);
        assert!(!repeated);
        fit.prepare_load();
        assert_eq!(cache.retained_sample().0, before);
        if wake {
            cache.trim_idle();
        }
        assert_eq!(cache.retained_sample().0, (0, before.1));
        assert!(cache.contains(&near));
        assert_eq!(Arc::strong_count(&reader), 1);
        assert_eq!(reader.source_bytes, 101);
    }

    #[test]
    fn critical_pressure_preserves_the_selected_preview_and_borrowed_readers() {
        use oxy_core::resources::neighbors::MemoryPressure;

        let cache = Warm::default();
        let frame = opaque(8, 6);
        let path = key(1).path;
        let other = key(2).path;
        let oldest = cache.select_for(&key(3).path, true);
        oldest.remember(key(3), &frame, 103);
        let borrowed = oldest.get(&key(3)).unwrap();
        cache.select_for(&path, true).remember(key(1), &frame, 101);
        let previous = cache.select_for(&other, true);
        previous.remember(key(2), &frame, 102);
        // Return to the older photo before its worker looks up the preview.
        let selected = cache.select_for(&path, true);
        cache.pressure_changed(MemoryPressure::Warning);
        assert!(selected.get(&key(2)).is_some());
        let packed = Arc::new(Preview {
            pixels: PackedPreview::new(frame.buffer()),
            source_bytes: 999,
        });
        cache.pressure_changed(MemoryPressure::Critical);
        assert!(selected.current());
        assert_eq!(Arc::strong_count(&borrowed), 2);
        previous.prepare_load();
        assert_eq!(Arc::strong_count(&borrowed), 2);
        selected.prepare_load();
        assert!(selected.get(&key(2)).is_some());
        assert!(selected.get(&key(3)).is_none());
        assert_eq!(Arc::strong_count(&borrowed), 1);
        assert_eq!(borrowed.source_bytes, 103);

        // Packing started before the signal. Neither the late publication
        // nor a new attempt may replace the protected copy.
        assert!(!selected.can_remember(&cache.0.lock().unwrap(), &key(1), 8 * 6 * 3, LIMIT));
        selected.remember_packed(key(1), packed, LIMIT);
        let active = selected.get(&key(1)).unwrap();
        assert_eq!(active.source_bytes, 101);
        let compare = cache.select_for(&other, true);
        compare.prepare_load();
        assert_eq!(compare.get(&key(2)).unwrap().source_bytes, 102);
        let next = cache.select_for(&key(4).path, true);
        assert!(!selected.current());
        next.prepare_load();
        assert!(next.get(&key(1)).is_none());
        assert_eq!(Arc::strong_count(&active), 1);
        next.remember(key(2), &frame, 202);
        assert!(next.get(&key(2)).is_none());

        cache.pressure_changed(MemoryPressure::Normal);
        assert!(next.current());
        next.remember(key(2), &frame, 202);
        assert_eq!(next.get(&key(2)).unwrap().source_bytes, 202);
    }

    #[test]
    fn confirmed_removal_releases_only_the_hidden_photos_pixels() {
        use oxy_core::resources::neighbors::MemoryPressure;

        let cache = Warm::default();
        let frame = opaque(8, 6);
        let hidden = key(1).path;
        let other = key(2).path;
        let first = cache.select_for(&hidden, true);
        first.remember(key(1), &frame, 101);
        let reader = first.get(&key(1)).unwrap();
        let batch = cache.begin(&[hidden.clone(), other.clone()]);
        let source = || Pixels::Source(NativePixels::Rgba(RgbaImage::new(8, 6)));
        cache.put(batch, hidden.clone(), b"hidden", None, source());
        cache.put(batch, other.clone(), b"other", None, source());
        let current = cache.select_for(&other, true);
        current.remember(key(2), &frame, 102);
        cache.pressure_changed(MemoryPressure::Critical);
        cache.trim_idle();
        // The last pair and nearest neighbor survive pressure during undo.
        assert_eq!(Arc::strong_count(&reader), 2);
        assert!(cache.contains(&hidden));
        let free = current.available();

        cache.retire_hidden(&hidden);
        assert_eq!(current.available() - free, 8 * 6 * (3 + 4));
        assert_eq!(Arc::strong_count(&reader), 1);
        assert_eq!(reader.pixels.unpack(), *frame.buffer());
        assert!(current.get(&key(1)).is_none());
        assert!(!cache.contains(&hidden));
        assert_eq!(current.get(&key(2)).unwrap().source_bytes, 102);
        assert!(cache.take(&other, b"other", None).is_some());
    }

    #[test]
    fn confirmed_removal_revokes_a_late_digest_and_fit_but_allows_a_new_visit() {
        let cache = Warm::default();
        let path = key(1).path;
        let batch = cache.begin(std::slice::from_ref(&path));
        let pending = cache
            .publishing(batch, 0, path.clone(), (8, 6), false)
            .unwrap();
        // The path can be opened explicitly during the undo window.
        let reopened = cache.select_for(&path, true);
        cache.retire_hidden(&path);
        pending.put(
            b"old",
            None,
            Pixels::Source(NativePixels::Rgba(RgbaImage::new(8, 6))),
        );
        let frame = opaque(8, 6);
        reopened.remember(key(1), &frame, 101);
        assert!(reopened.current());
        assert_eq!(reopened.available(), LIMIT);

        let next = cache.select_for(&path, true);
        next.remember(key(1), &frame, 201);
        assert_eq!(next.get(&key(1)).unwrap().source_bytes, 201);
    }

    #[test]
    fn critical_pressure_releases_only_the_replaced_source_in_a_pair() {
        use oxy_core::resources::neighbors::MemoryPressure;

        let cache = Warm::default();
        let frame = opaque(8, 6);
        let path = key(1).path;
        let first = cache.select_for(&path, true);
        first.remember(key(1), &frame, 101);
        let borrowed = first.get(&key(1)).unwrap();
        cache
            .select_for(&key(2).path, true)
            .remember(key(2), &frame, 102);

        let mut replaced = key(1);
        replaced.facts.source.revision_id = "replaced".into();
        let previous = cache.select_for(&path, true);
        cache.pressure_changed(MemoryPressure::Warning);
        assert!(previous.get(&replaced).is_none());
        assert_eq!(Arc::strong_count(&borrowed), 2);

        cache.pressure_changed(MemoryPressure::Critical);
        let current = cache.select_for(&path, true);
        current.prepare_load();
        assert!(previous.get(&replaced).is_none());
        let mut policy = key(1);
        policy.revision = "new-policy".into();
        assert!(current.get(&policy).is_none());
        assert_eq!(current.get(&key(1)).unwrap().source_bytes, 101);

        assert!(current.get(&replaced).is_none());
        assert_eq!(Arc::strong_count(&borrowed), 1);
        assert_eq!(borrowed.source_bytes, 101);
        assert!(current.get(&key(1)).is_none());
        assert_eq!(current.get(&key(2)).unwrap().source_bytes, 102);
    }

    #[test]
    fn nearest_neighbor_rechecks_shared_space_after_reading_the_artifact() {
        // Forecast the full image without allocating it. The two fitted
        // previews use exactly the remaining 32 KiB and one byte more.
        let size = (8192, 8191).into();
        for (fit, extra) in [
            (Frame::new(RgbaImage::new(64, 128)), 0),
            (opaque(3, 3641), 1),
        ] {
            for kind in [
                AssetKind::Jpeg,
                AssetKind::Raw,
                AssetKind::Tiff,
                AssetKind::Heif,
                AssetKind::Png,
                AssetKind::Webp,
            ] {
                let cache = Warm::default();
                let generation = cache.begin(&[]);
                let allowed = || cache.can_decode_neighbor(generation, kind, 0, size, 4096);
                assert!(allowed(), "{kind:?}");
                cache.select().remember(key(0), &fit, 100);
                assert_eq!(cache.available(generation), Some(8192 * 8191 * 4 - extra));
                assert_eq!(allowed(), extra == 0, "{kind:?}");
                cache.clear();
                assert!(!allowed(), "{kind:?}");
            }
        }
    }

    #[test]
    fn neighbor_stops_converting_when_a_fit_takes_the_remaining_space() {
        let cache = Warm::default();
        let generation = cache.begin(&[]);
        let source = NativePixels::Rgb(image::RgbImage::new(2049, 1));
        // Model an almost full cache. The first of three tiles fits exactly
        // with the rest of the image until a selected preview is retained.
        let reserved = LIMIT - 2049 * 4;
        let free = || cache.available(generation).map(|n| n - reserved);
        let mut checks = 0;
        let frames = Pixels::prepare(source, AssetKind::Jpeg, 0, 0, || {
            checks += 1;
            if checks == 2 {
                cache.select().remember(key(0), &opaque(8, 6), 100);
            }
            free()
        })
        .unwrap();
        assert!(frames.is_none());
        assert_eq!(checks, 2);
        // A later, smaller candidate can still use this generation.
        let small = NativePixels::Rgb(image::RgbImage::new(1024, 1));
        assert!(
            Pixels::prepare(small, AssetKind::Jpeg, 0, 0, free)
                .unwrap()
                .is_some()
        );
        assert!(cache.select().get(&key(0)).is_some());
    }

    #[test]
    fn distant_rgb_conversion_charges_the_source_and_input_until_the_last_tile() {
        let width = 4097;
        let encoded = 315;
        let new_source = || {
            // Native decoders may return a buffer with unused capacity.
            let mut bytes = Vec::with_capacity(width * 3 + 128);
            bytes.resize(width * 3, 1);
            let capacity = bytes.capacity();
            let image = image::RgbImage::from_raw(width as u32, 1, bytes).unwrap();
            (NativePixels::Rgb(image), capacity + width * 4 + encoded)
        };
        for kind in [
            AssetKind::Tiff,
            AssetKind::Png,
            AssetKind::Raw,
            AssetKind::Jpeg,
        ] {
            let (source, peak) = new_source();
            let mut checks = 0;
            let outcome = Pixels::prepare(source, kind, 1, encoded, || {
                checks += 1;
                Some(peak - usize::from(checks > 1))
            })
            .unwrap();
            assert!(outcome.is_none(), "{kind:?} exceeded its conversion budget");
            assert_eq!(checks, 2);
            let (source, peak) = new_source();
            assert!(
                Pixels::prepare(source, kind, 1, encoded, || Some(peak))
                    .unwrap()
                    .is_some()
            );
            let (source, _) = new_source();
            assert!(
                Pixels::prepare(source, kind, 0, encoded, || Some(4 * width))
                    .unwrap()
                    .is_some()
            );
        }
    }

    #[test]
    fn distant_jpeg_rechecks_the_live_working_set_between_tiles() {
        let cache = Warm::default();
        let generation = cache.begin(&[]);
        let selection = cache.select();
        let rotated = || {
            NativePixels::Transposed(
                image::RgbImage::new(4096, 2),
                image::metadata::Orientation::Rotate90,
            )
        };
        let input = 4096;
        let reserved = LIMIT - (4096 * 2 * 7 + input);
        let free = || cache.available(generation).map(|n| n - reserved);
        let mut checks = 0;
        let frames = Pixels::prepare(rotated(), AssetKind::Jpeg, 1, input, || {
            checks += 1;
            if checks == 2 {
                // The complete BGRA output still fits, but its overlap
                // with the compressed input and the RGB source no longer does.
                std::thread::scope(|s| {
                    s.spawn(|| selection.remember(key(0), &opaque(8, 6), 100));
                });
            }
            free()
        })
        .unwrap();
        assert!(frames.is_none());
        assert_eq!(checks, 2);
        assert!(selection.get(&key(0)).is_some());

        let nearest = Pixels::prepare(rotated(), AssetKind::Jpeg, 0, input, free)
            .unwrap()
            .unwrap();
        assert_eq!(nearest.dimensions(), (2, 4096));
        let smaller = || NativePixels::Rgb(image::RgbImage::new(4096, 1));
        assert!(
            Pixels::prepare(smaller(), AssetKind::Jpeg, 2, input, free)
                .unwrap()
                .is_some()
        );
        cache.clear();
        assert!(matches!(
            Pixels::prepare(smaller(), AssetKind::Jpeg, 2, input, free),
            Err(oxy_media::MediaError::Cancelled)
        ));
    }

    #[test]
    fn jpeg_conversion_keeps_its_space_only_while_selected() {
        let cache = Warm::default();
        let mut target = key(1);
        target.path = "next.jpg".into();
        let path = target.path.clone();
        let generation = cache.begin(std::slice::from_ref(&path));
        let pending = cache
            .publishing(generation, 0, path.clone(), (128, 96), true)
            .unwrap();
        let selection = cache.select_for(&path, true);
        let frame = opaque(64, 64);
        let exact = 128 * 96 * 4 + 64 * 64 * 3;
        assert!(selection.can_remember(&cache.0.lock().unwrap(), &target, 64 * 64 * 3, exact));
        assert!(!selection.can_remember(&cache.0.lock().unwrap(), &target, 64 * 64 * 3, exact - 1));
        drop(pending);
        assert!(!selection.finishing_prefetch(&path));
        selection.remember_with_budget(target, &frame, 100, exact - 1);
        assert_eq!(cache.0.lock().unwrap().recent.bytes(), 64 * 64 * 3);
    }

    #[test]
    fn fitting_the_current_photo_preserves_its_pending_full_and_recent_visits() {
        let cache = Warm::default();
        let frame = opaque(64, 64);
        cache
            .select()
            .remember_with_budget(key(0), &frame, 100, BUDGET);
        let path = key(1).path;
        let generation = cache.begin(std::slice::from_ref(&path));
        cache.put(
            generation,
            path.clone(),
            b"full",
            None,
            Pixels::Source(NativePixels::Rgba(RgbaImage::new(128, 96))),
        );
        // 12 KiB of previous pixels + 48 KiB of Full fit in 64 KiB.
        // The new 12 KiB fitted copy would displace the imminent Full.
        let selection = cache.select();
        selection.remember_with_budget(key(1), &frame, 100, BUDGET);
        assert!(selection.get(&key(1)).is_none());
        // RGB would fit in the remaining 4 KiB, but the alpha channel must
        // survive packing and the actual storage still has to pass admission.
        let transparent = Frame::new(RgbaImage::new(32, 40));
        selection.remember_with_budget(key(1), &transparent, 100, BUDGET);
        assert!(cache.0.lock().unwrap().used() <= BUDGET);
        assert!(selection.get(&key(0)).is_some());
        assert!(selection.get(&key(1)).is_none());
        assert_eq!(
            cache.take(&path, b"full", None).unwrap().dimensions(),
            (128, 96)
        );

        // After consumption the same fitted copy can be retained normally.
        selection.remember_with_budget(key(1), &frame, 100, BUDGET);
        assert!(selection.get(&key(1)).is_some());
    }

    #[test]
    fn a_speculative_neighbor_yields_to_the_selected_full_even_when_inserted_first() {
        let cache = Warm::default();
        let other = key(0).path;
        let current = key(1).path;
        let generation = cache.begin(&[other.clone(), current.clone()]);
        cache.put(
            generation,
            other.clone(),
            b"other",
            None,
            Pixels::Source(NativePixels::Rgba(RgbaImage::new(32, 32))),
        );
        cache.put(
            generation,
            current.clone(),
            b"full",
            None,
            Pixels::Source(NativePixels::Rgba(RgbaImage::new(128, 104))),
        );
        let selection = cache.select();
        selection.remember_with_budget(key(1), &opaque(64, 64), 100, BUDGET);
        assert_eq!(cache.0.lock().unwrap().used(), BUDGET);
        assert!(!cache.contains(&other));
        assert!(cache.contains(&current));
        assert!(selection.get(&key(1)).is_some());
        assert!(cache.take(&current, b"changed", None).is_none());
    }

    #[test]
    fn seven_large_and_one_small_preview_survive_a_full_loop() {
        let cache = Warm::default();
        let large = opaque(2731, 1);
        let small = opaque(20, 30);
        let path = PathBuf::from("next.jpg");
        let generation = cache.begin(std::slice::from_ref(&path));
        cache.put(
            generation,
            path.clone(),
            b"next",
            None,
            Pixels::Source(NativePixels::Rgba(RgbaImage::new(64, 64))),
        );
        for id in 0..8 {
            let frame = if id == 3 { &small } else { &large };
            cache
                .select()
                .remember_with_budget(key(id), frame, 100, BUDGET);
            assert!(cache.0.lock().unwrap().used() <= BUDGET);
        }
        assert!(!cache.contains(&path));
        assert_eq!(cache.0.lock().unwrap().used(), (7 * 2731 + 600) * 3);
        for id in 0..8 {
            let hit = cache.select().get(&key(id)).unwrap();
            let frame = if id == 3 { &small } else { &large };
            assert_eq!(&hit.pixels.unpack(), frame.buffer());
        }
        // Replacing the small item with a large one requires two evictions.
        cache.select().get(&key(3)).unwrap();
        for id in 8..12 {
            cache
                .select()
                .remember_with_budget(key(id), &large, 100, BUDGET);
        }
        for id in 8..12 {
            assert!(cache.select().get(&key(id)).is_some());
        }
    }

    #[test]
    fn over_capacity_loops_keep_hits_and_allow_switching_to_another_group() {
        let frame = opaque(2731, 1);
        for length in [12, 16, 32, 64] {
            let cache = Warm::default();
            let access = |id| {
                let selected = cache.select();
                if selected.get(&key(id)).is_some() {
                    return true;
                }
                selected.remember_with_budget(key(id), &frame, 100, BUDGET);
                assert!(cache.0.lock().unwrap().used() <= BUDGET);
                false
            };
            for pass in 0..3 {
                let hits = (0..length).filter(|&id| access(id)).count();
                assert_eq!(hits > 0, pass > 0, "length={length}, pass={pass}");
            }
            for id in length..length + 4 {
                assert!(!access(id));
            }
            for id in length..length + 4 {
                assert!(access(id), "length={length}, id={id}");
            }
        }
    }
}
