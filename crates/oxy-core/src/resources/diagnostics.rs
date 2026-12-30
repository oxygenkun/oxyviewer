//! Nonblocking queue observations with retained samples for busy queues.
use super::{
    metadata::MetadataQueue,
    neighbors::MemoryPressure,
    preview::PreviewQueue,
    types::{DebugQueueSnapshot, DebugQueueState},
};
use crate::{browse::tree_queue::DirectoryTreeQueue, library::scheduling::LibraryIndexQueue};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

/// The grid can coalesce several host signals while a frame is busy.
/// Record both points on the producer clock without sampling the registry.
pub enum PressureEvent {
    Subscribed,
    Signal(MemoryPressure),
    Grid(MemoryPressure),
}

impl PressureEvent {
    pub fn record(self) {
        super::preview::trace::record(|| match self {
            Self::Subscribed => "event=memory_pressure stage=subscribed".into(),
            Self::Signal(level) => format!("event=memory_pressure stage=signal level={level:?}"),
            Self::Grid(level) => format!("event=memory_pressure stage=grid level={level:?}"),
        });
    }
}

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
    OriginalAsFull,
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
    /// The host observes the layer even when trace output is disabled.
    pub fn input(self, selection: usize) {
        self.record(selection, "Input", None);
    }

    /// A newly merged Full tile completed the center of the Actual view.
    /// The host may still need a base or a complete frame to draw it.
    pub fn focus_merged(self, selection: usize) {
        self.record(selection, "FocusMerged", None);
    }

    /// First layer covering the focus of this zoom or pan.
    pub fn focus_layer(self, selection: usize) {
        self.record(selection, "FocusLayer", None);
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

#[derive(Default)]
struct TileSize {
    bytes: usize,
    capacity: usize,
}

#[derive(Default)]
struct BeforeSend {
    queued: usize,
    tiles: usize,
    worker: usize,
}

/// One Full worker sends pixels in FIFO order. Observe the payload after
/// each send and the live buffer capacities just before attempting it.
pub struct LoupeTileQueue {
    selection: usize,
    slots: usize,
    tail: std::collections::VecDeque<TileSize>,
    next: TileSize,
    before_send: BeforeSend,
    sent: usize,
    peak_bytes: usize,
    tiles_at_peak: usize,
}

impl LoupeTileQueue {
    pub fn trace(selection: usize, slots: usize) -> Option<Self> {
        super::preview::trace::enabled().then(|| Self::new(selection, slots))
    }

    fn new(selection: usize, slots: usize) -> Self {
        Self {
            selection,
            slots,
            tail: std::collections::VecDeque::with_capacity(slots),
            next: TileSize::default(),
            before_send: BeforeSend::default(),
            sent: 0,
            peak_bytes: 0,
            tiles_at_peak: 0,
        }
    }

    /// A full channel can leave a ready tile on the producer. Include it
    /// even if cancellation prevents delivery. A receiver may have taken
    /// more tiles since the previous successful send.
    pub fn ready(&mut self, depth: usize, width: u32, height: u32, capacity: usize) {
        self.next = TileSize {
            bytes: width as usize * height as usize * 4,
            capacity,
        };
        let tiles = depth.min(self.tail.len());
        let queued = self
            .tail
            .iter()
            .rev()
            .take(tiles)
            .map(|t| t.capacity)
            .sum::<usize>();
        if queued + capacity > self.before_send.queued + self.before_send.worker {
            self.before_send = BeforeSend {
                queued,
                tiles,
                worker: capacity,
            };
        }
    }

    /// A non-pixel Begin may precede the first tile. Between sends only
    /// the receiver can remove messages. The suffix length is therefore
    /// bounded by both the observed depth and the known remaining pixels.
    pub fn sent(&mut self, depth: usize) {
        self.sent += 1;
        let remaining = depth.saturating_sub(1);
        while self.tail.len() > remaining {
            self.tail.pop_front();
        }
        if depth > 0 {
            self.tail.push_back(std::mem::take(&mut self.next));
        }
        let bytes = self.tail.iter().map(|t| t.bytes).sum();
        if bytes > self.peak_bytes {
            self.peak_bytes = bytes;
            self.tiles_at_peak = self.tail.len();
        }
    }
}

impl Drop for LoupeTileQueue {
    fn drop(&mut self) {
        if self.before_send.worker > 0 {
            super::preview::trace::record(|| {
                format!(
                    "event=loupe_tile_queue id=full-{} slots={} sent={} peak_bytes={} tiles_at_peak={} last_bytes={} last_tiles={} queued_capacity={} queued_tiles={} worker_capacity={}",
                    self.selection,
                    self.slots,
                    self.sent,
                    self.peak_bytes,
                    self.tiles_at_peak,
                    self.tail.iter().map(|t| t.bytes).sum::<usize>(),
                    self.tail.len(),
                    self.before_send.queued,
                    self.before_send.tiles,
                    self.before_send.worker
                )
            });
        }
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
    pub fn jpeg_fit(selection: usize, stage: oxy_media::JpegFitStage) {
        super::preview::trace::record(|| {
            format!("event=loupe_stage id=full-{selection} stage=BaseJpeg{stage:?}")
        });
    }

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
    fn tile_queue_tracks_edge_sizes_and_ignores_the_begin_message() {
        let mut queue = LoupeTileQueue::new(1, 6);
        let full = 1024 * 4096;
        queue.ready(1, 1024, 1024, full); // Begin is still in the queue.
        assert_eq!(queue.before_send.tiles, 0);
        queue.sent(2);
        assert_eq!(queue.tiles_at_peak, 1);
        queue.ready(2, 16, 1024, 16 * 4096 + 128);
        queue.sent(2);
        assert_eq!((queue.peak_bytes, queue.tiles_at_peak), (1040 * 4096, 2));
        queue.ready(1, 8, 32, 8 * 32 * 4); // The first tile has left.
        queue.sent(2);
        assert_eq!(queue.before_send.queued, full);
        assert_eq!(queue.before_send.worker, 16 * 4096 + 128);
        queue.ready(2, 1024, 1024, full);
        assert_eq!(queue.before_send.queued, 16 * 4096 + 128 + 8 * 32 * 4);
        queue.sent(0); // Already received.
        assert!(queue.tail.is_empty());
        assert_eq!(queue.sent, 4);
        assert_eq!((queue.peak_bytes, queue.tiles_at_peak), (1040 * 4096, 2));
    }

    #[test]
    fn tile_queue_preserves_the_byte_limit_for_both_tile_sizes() {
        for (slots, edge) in [(6, 1024), (24, 512)] {
            let mut queue = LoupeTileQueue::new(1, slots);
            let size = (edge * edge * 4) as usize;
            for sent in 1..=slots * 2 {
                queue.ready((sent - 1).min(slots), edge, edge, size);
                queue.sent(sent.min(slots));
            }
            assert_eq!(queue.tiles_at_peak, slots);
            assert_eq!(queue.peak_bytes, 24 * 1024 * 1024);
            assert_eq!(queue.before_send.queued, queue.peak_bytes);
            assert_eq!(queue.before_send.tiles, slots);
            assert_eq!(queue.before_send.worker, size);
        }
    }

    #[test]
    fn tile_queue_counts_a_cancelled_worker_tile_without_claiming_a_send() {
        let mut queue = LoupeTileQueue::new(1, 6);
        queue.ready(0, 16, 16, 1024);
        assert_eq!(queue.before_send.worker, 1024);
        assert_eq!(queue.before_send.queued, 0);
        assert_eq!(queue.sent, 0);
        assert_eq!(queue.peak_bytes, 0);
        assert!(queue.tail.is_empty());
    }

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
