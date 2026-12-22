//! The same foreground cache is used with or without directional prefetch.
//! Retain BGRA on the CPU, giving each presentation a fresh GPUI image ID.
use super::{LIMIT, Warm};
use image::Frame;
use oxy_core::contracts::{ImageProjection, ResourceLoadStatus};
use oxy_media::types::{
    ArtifactFacts, AssetKind, MediaSatisfaction, PreviewGeometry, PreviewKind, RenderLevel,
};
use std::{collections::VecDeque, path::PathBuf, sync::Arc};

const RECENT_LIMIT: usize = 4;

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
    pub fn from_projection(projection: &ImageProjection) -> Option<Self> {
        let result = projection.result.as_ref()?;
        let facts = result.image_facts.as_ref()?;
        // The projection revision includes source and policy. Descriptor IDs
        // may change on restoration. Compare the selected candidate, operation
        // history, orientation and exact output geometry instead.
        if !matches!(
            (AssetKind::from_path(&projection.path)?, projection.level),
            (AssetKind::Jpeg, RenderLevel::Full) | (AssetKind::Raw, RenderLevel::Preview)
        ) || projection.status != ResourceLoadStatus::Ready
            || result.render_level != projection.level
            || result.satisfaction == Some(MediaSatisfaction::Interim)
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
    pub frame: Frame,
    pub source_bytes: u64,
}

#[derive(Default)]
pub(super) struct Recent {
    generation: u64,
    entries: VecDeque<(Identity, Arc<Preview>)>,
}

impl Recent {
    pub(super) fn bytes(&self) -> usize {
        self.entries
            .iter()
            .map(|(_, p)| p.frame.buffer().as_raw().len())
            .sum()
    }

    pub(super) fn clear(&mut self) -> Self {
        let old = std::mem::take(self);
        self.generation = old.generation + 1;
        old
    }
}

pub(crate) struct Selection {
    cache: Warm,
    generation: u64,
}

impl Warm {
    // Capture before dispatch. A delayed job must not repopulate a cleared
    // cache, even when it starts after the clear.
    pub(crate) fn select(&self) -> Selection {
        let mut state = self.0.lock().unwrap();
        state.recent.generation += 1;
        Selection {
            cache: self.clone(),
            generation: state.recent.generation,
        }
    }
}

impl Selection {
    pub fn get(&self, key: &Identity) -> Option<Arc<Preview>> {
        let mut state = self.cache.0.lock().unwrap();
        let recent = &mut state.recent;
        if self.generation != recent.generation {
            return None;
        }
        let index = recent.entries.iter().position(|(k, _)| k == key)?;
        let entry = recent.entries.remove(index)?;
        let preview = Arc::clone(&entry.1);
        recent.entries.push_front(entry);
        Some(preview)
    }

    pub fn current(&self) -> bool {
        self.generation == self.cache.0.lock().unwrap().recent.generation
    }

    pub fn remember(&self, key: Identity, frame: &Frame, source_bytes: u64) {
        let size = frame.buffer().as_raw().len();
        if size > LIMIT || !self.current() {
            return;
        }
        let preview = Arc::new(Preview {
            frame: frame.clone(),
            source_bytes,
        });
        let mut state = self.cache.0.lock().unwrap();
        if self.generation != state.recent.generation {
            return;
        }
        // A newer version supersedes the same path. Discard speculative
        // neighbors before sacrificing the most recently displayed previews.
        let mut evicted = Vec::new();
        let mut neighbors = Vec::new();
        let entries = &mut state.recent.entries;
        if let Some(index) = entries.iter().position(|(k, _)| k.path == key.path) {
            evicted.push(entries.remove(index).unwrap());
        } else if entries.len() >= RECENT_LIMIT {
            evicted.push(entries.pop_back().unwrap());
        }
        while size > state.remaining() {
            if let Some(neighbor) = state.entries.pop() {
                neighbors.push(neighbor);
            } else {
                evicted.push(state.recent.entries.pop_back().unwrap());
            }
        }
        state.recent.entries.push_front((key, preview));
        drop(state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::RgbaImage;
    use oxy_media::types::{
        ByteIntegrity, DetailCoverage, DisplayDimensions, EncodedDimensions, ImageOperation,
        ImageOrigin, PreviewContentRect, PreviewResult, Sampling, SourceImage,
    };

    fn projection() -> ImageProjection {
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
    fn recent_previews_share_neighbor_budget_and_evict_least_recently_used() {
        let cache = Warm::default();
        let frame = Frame::new(RgbaImage::new(8, 6));
        let key = |id| {
            let mut p = projection();
            p.path = format!("{id}.arw").into();
            Identity::from_projection(&p).unwrap()
        };
        let generation = cache.begin(&[]);
        assert!(cache.fits(generation, 8192, 8192));
        for id in 0..4 {
            cache.select().remember(key(id), &frame, 100);
        }
        assert!(!cache.fits(generation, 8192, 8192));
        let selected = cache.select();
        assert!(selected.get(&key(0)).is_some());
        selected.remember(key(4), &frame, 100);
        assert!(selected.get(&key(1)).is_none());
        assert!(selected.get(&key(0)).is_some());
    }
}
