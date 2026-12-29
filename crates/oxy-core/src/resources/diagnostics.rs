//! Nonblocking queue observations with retained samples for busy queues.
use super::{
    metadata::MetadataQueue,
    preview::PreviewQueue,
    types::{DebugQueueSnapshot, DebugQueueState},
};
use crate::{browse::tree_queue::DirectoryTreeQueue, library::scheduling::LibraryIndexQueue};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

/// Native host milestones share the producer clock. Accept only a numeric
/// selection and a fixed event, never arbitrary UI text or file paths.
#[derive(Clone, Copy, Debug)]
pub enum LoupeStage {
    Selected,
    SelectionEnded,
    BaseReadStarted,
    BaseBytesReady,
    PageSourceReady,
    PageSourceMerged,
    BaseReady,
    FirstThumbnailLayer,
    FirstInterimLayer,
    FirstPhotoLayer,
    FirstFullLayer,
    ZoomInput,
    ResponseProxy,
    FullReadStarted,
    FullValidationStarted,
    FullBytesReady,
    FullDecodeStarted,
    FirstTileSent,
    CenteredFocusSent,
    CenteredViewportSent,
    FullTilesSent,
    FullWorkerEnded,
    FirstTileMerged,
    FirstZoomTileLayer,
    FullMerged,
    FocusProxy,
    ViewportProxy,
}

/// Stable steps of the zoom replay. A view can reuse pixels and therefore
/// need no new native region job.
#[derive(Clone, Copy, Debug)]
#[repr(u8)]
pub enum LoupeView {
    Actual = 1,
    Pan = 2,
    PanBack = 3,
    Fit = 4,
    Rezoom = 5,
}

impl LoupeView {
    /// Arm a single layer observation only when tracing this replay.
    pub fn input(self, selection: usize) -> Option<Self> {
        if !super::preview::trace::enabled() {
            return None;
        }
        self.record(selection, "Input", None);
        Some(self)
    }

    /// The host built a layer covering this target. The page revision is
    /// resolved later, after the host retargets the page and checks coverage.
    pub fn target_layer(self, selection: usize) {
        self.record(selection, "TargetLayer", None);
    }

    pub fn covered(self, selection: usize, region: Option<u64>) {
        self.record(selection, "Covered", region);
    }

    fn record(self, selection: usize, stage: &str, region: Option<u64>) {
        super::preview::trace::record(|| {
            let view = self as u8;
            let region = region.map_or_else(|| "none".into(), |revision| revision.to_string());
            format!(
                "event=loupe_view id=full-{selection} view={view} stage={stage} region={region}"
            )
        });
    }
}

/// Storage owned or borrowed by the selected host immediately before it
/// releases the compressed input. Prepared tiles move into the UI unchanged.
#[derive(Clone, Copy, Debug)]
pub enum LoupePixelStorage {
    Rgb,
    Transposed,
    Rgba,
    Tiles,
}

impl LoupePixelStorage {
    pub fn record(self, selection: usize, input_bytes: usize, pixel_bytes: usize) {
        super::preview::trace::record(|| {
            format!(
                "event=loupe_stage id=full-{selection} stage=FullPixelsReady storage={self:?} input_bytes={input_bytes} pixel_bytes={pixel_bytes}"
            )
        });
    }
}

/// The same photo can request several native windows. Use the receiver's
/// revision so a late result cannot be timed against a subsequent pan.
#[derive(Clone, Copy, Debug)]
pub enum LoupeRegionStage {
    Requested,
    Started,
    Decoded,
    Prepared,
    Merged,
    Cancelled,
    Failed,
}

impl LoupeRegionStage {
    pub fn record(self, selection: usize, revision: u64) {
        super::preview::trace::record(|| {
            format!("event=loupe_region id=full-{selection} revision={revision} stage={self:?}")
        });
    }
}

impl LoupeStage {
    pub fn record(self, selection: usize) {
        super::preview::trace::record(|| {
            format!("event=loupe_stage id=full-{selection} stage={self:?}")
        });
    }
}

pub struct QueueDiagnostics {
    pub(crate) preview: PreviewQueue,
    pub(crate) metadata: MetadataQueue,
    pub(crate) directory_tree: DirectoryTreeQueue,
    pub(crate) library_index: LibraryIndexQueue,
    pub(crate) snapshots: Arc<DebugSnapshotCache>,
}

impl QueueDiagnostics {
    /// Match a host sample to preview events without consuming a trace slot.
    pub fn preview_trace_timestamp_us(&self, sampled_at: Instant) -> Option<u128> {
        super::preview::trace::timestamp_us(Some(sampled_at))
    }

    /// Snapshot at the end of an isolated replay, outside the timed interval.
    pub fn preview_trace(&self) -> Option<String> {
        super::preview::trace::report()
    }

    /// Run on the host's blocking executor; every queue uses try_lock.
    pub fn collect(&self, requested_at: Instant) -> Result<DebugQueueSnapshot, String> {
        let collection_started = Instant::now();
        let worker_wait_micros = requested_at
            .elapsed()
            .as_micros()
            .try_into()
            .unwrap_or(u64::MAX);
        let captured_at_unix_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| error.to_string())?
            .as_millis()
            .try_into()
            .unwrap_or(u64::MAX);
        let [loupe, thumbnail] = self.preview.debug_snapshot();
        let (queues, stale_queues) = self.snapshots.remember([
            ("loupe", loupe),
            ("thumbnail", thumbnail),
            ("metadata", self.metadata.debug_snapshot()),
            ("directoryTree", self.directory_tree.debug_snapshot()),
            ("libraryIndex", self.library_index.debug_snapshot()),
        ]);
        Ok(DebugQueueSnapshot {
            captured_at_unix_ms,
            worker_wait_micros,
            collection_micros: collection_started
                .elapsed()
                .as_micros()
                .try_into()
                .unwrap_or(u64::MAX),
            queues,
            stale_queues,
        })
    }
}

/// Retain the last successful sample when a worker owns a queue lock.
/// This lock only copies diagnostics; no filesystem, database or queue work
/// runs while it is held.
#[derive(Default)]
pub(crate) struct DebugSnapshotCache {
    queues: Mutex<HashMap<String, DebugQueueState>>,
}

impl DebugSnapshotCache {
    pub fn remember(
        &self,
        observations: [(&str, Option<DebugQueueState>); 5],
    ) -> (Vec<DebugQueueState>, Vec<String>) {
        let mut previous = self.queues.lock().expect("snapshot cache poisoned");
        let mut queues = Vec::new();
        let mut stale = Vec::new();
        for (name, observed) in observations {
            if let Some(observed) = observed {
                previous.insert(name.to_owned(), observed);
            } else {
                stale.push(name.to_owned());
            }
            if let Some(queue) = previous.get(name) {
                queues.push(queue.clone());
            }
        }
        (queues, stale)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn busy_snapshot_keeps_the_last_sample_and_marks_it_stale() {
        let cache = DebugSnapshotCache::default();
        let sample = DebugQueueState {
            name: "thumbnail".into(),
            concurrency: 3,
            pending: vec![],
            active: vec![],
        };
        let observations = |value| {
            [
                ("loupe", None),
                ("thumbnail", value),
                ("metadata", None),
                ("directoryTree", None),
                ("libraryIndex", None),
            ]
        };
        let (first, stale) = cache.remember(observations(Some(sample.clone())));
        assert_eq!(first, vec![sample.clone()]);
        assert!(!stale.iter().any(|name| name == "thumbnail"));
        let (busy, stale) = cache.remember(observations(None));
        assert_eq!(busy, vec![sample]);
        assert!(stale.iter().any(|name| name == "thumbnail"));
    }
}
