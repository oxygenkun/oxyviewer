//! Optional diagnostics for ownership of published tiles. The cache encoder
//! and a reader that has already taken a tile may still own the same pixels.

use super::{
    ActiveSession, HeifDecodeService, HeifTileAccess, HeifTileData, ServiceState, StoredTile,
};
use std::sync::{Arc, OnceLock};

type Callback = dyn Fn(&str, u64, &'static str, usize, HeifStoreUsage) + Send + Sync;

/// Payload visible through one session's tile store. The two peaks are
/// independent. Shared display bytes are already included in the byte peak.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HeifStoreUsage {
    pub peak_tiles: usize,
    pub peak_bytes: usize,
    pub unread_bytes: usize,
    pub shared_frame_bytes: usize,
}

enum Payload {
    Tile(usize),
    Display(usize),
}

fn payload(tile: &StoredTile) -> Payload {
    match tile {
        StoredTile::Ready(tile) => match &tile.payload {
            HeifTileData::Rgba { bytes, .. } | HeifTileData::Jpeg(bytes) => {
                Payload::Tile(bytes.len())
            }
        },
        #[cfg(any(target_os = "macos", windows))]
        StoredTile::Native(image) => Payload::Tile(image.as_raw().len()),
        StoredTile::Display { image, .. } => Payload::Display(image.as_bytes().len()),
    }
}

pub(super) struct Observer {
    callback: Arc<Callback>,
    current: Option<Arc<Notice>>,
    complete: bool,
    usage: HeifStoreUsage,
    display_refs: usize,
}

// A release may race a publication, or happen inside its callback. Both
// scopes keep this notice until their locks and discarded tiles are gone.
pub(super) struct Notice {
    callback: Arc<Callback>,
    id: String,
    generation: u64,
    release: OnceLock<(&'static str, usize, HeifStoreUsage)>,
}

impl Drop for Notice {
    fn drop(&mut self) {
        if let Some(&(reason, unread, usage)) = self.release.get() {
            // Diagnostics must not turn a completed publication into a failure,
            // including when releasing a guard during unwinding.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                (self.callback)(&self.id, self.generation, reason, unread, usage);
            }));
        }
    }
}

impl Observer {
    fn added(&mut self, item: Payload, count: usize) {
        let usage = &mut self.usage;
        match item {
            Payload::Tile(bytes) => usage.unread_bytes += bytes,
            Payload::Display(bytes) => {
                // All Display regions in one session point at the same frame.
                if self.display_refs == 0 {
                    usage.unread_bytes += bytes;
                    usage.shared_frame_bytes = bytes;
                }
                self.display_refs += 1;
            }
        }
        usage.peak_tiles = usage.peak_tiles.max(count);
        usage.peak_bytes = usage.peak_bytes.max(usage.unread_bytes);
    }

    fn removed(&mut self, tile: &StoredTile) {
        match payload(tile) {
            Payload::Tile(bytes) => self.usage.unread_bytes -= bytes,
            Payload::Display(bytes) => {
                self.display_refs -= 1;
                if self.display_refs == 0 {
                    self.usage.unread_bytes -= bytes;
                }
            }
        }
    }

    fn release(&mut self, reason: &'static str, unread: usize) -> Option<Arc<Notice>> {
        // Only the owner under the store lock can claim this session.
        let notice = self.current.take()?;
        let _ = notice.release.set((reason, unread, self.usage));
        Some(notice)
    }
}

impl HeifDecodeService {
    /// Report when the store has finished with a session. The callback receives
    /// its internal ID, generation, reason and number of discarded unread tiles.
    /// A single consumer reports `taken` once publication and removal both
    /// finish, or `cancelled` when abandoning unread tiles. Shared tiles can
    /// be revisited after cancellation and wait for `replaced` or `shutdown`.
    pub fn with_store_observer(
        observer: impl Fn(&str, u64, &'static str, usize) + Send + Sync + 'static,
    ) -> Self {
        Self::with_store_usage_observer(move |id, generation, reason, unread, _| {
            observer(id, generation, reason, unread);
        })
    }

    /// Report the high water marks and remaining payload at the same release.
    pub fn with_store_usage_observer(
        observer: impl Fn(&str, u64, &'static str, usize, HeifStoreUsage) + Send + Sync + 'static,
    ) -> Self {
        let mut service = Self::default();
        service.state.get_mut().unwrap().observer = Some(Box::new(Observer {
            callback: Arc::new(observer),
            current: None,
            complete: false,
            usage: HeifStoreUsage::default(),
            display_refs: 0,
        }));
        service
    }
}

impl ServiceState {
    pub(super) fn store_tile(&mut self, key: (String, u64, u32, u32), tile: StoredTile) {
        let Some(observer) = self.observer.as_mut() else {
            self.tiles.insert(key, tile);
            return;
        };
        let item = payload(&tile);
        if let Some(previous) = self.tiles.insert(key, tile) {
            observer.removed(&previous);
        }
        observer.added(item, self.tiles.len());
    }

    pub(super) fn observe_removal(&mut self, tile: &StoredTile) -> Option<Arc<Notice>> {
        self.observer.as_mut()?.removed(tile);
        self.observe_taken()
    }

    pub(super) fn observe_replacement(&mut self, next: &ActiveSession) -> Option<Arc<Notice>> {
        let observer = self.observer.as_mut()?;
        let previous = observer.release("replaced", self.tiles.len());
        observer.current = Some(Arc::new(Notice {
            callback: Arc::clone(&observer.callback),
            id: next.id.clone(),
            generation: next.generation,
            release: OnceLock::new(),
        }));
        observer.complete = false;
        observer.usage = HeifStoreUsage::default();
        observer.display_refs = 0;
        previous
    }

    pub(super) fn observe_publication(&self) -> Option<Arc<Notice>> {
        self.observer.as_ref()?.current.clone()
    }

    pub(super) fn observe_completion(&mut self) -> Option<Arc<Notice>> {
        self.observer.as_mut()?.complete = true;
        self.observe_taken().or_else(|| self.observe_publication())
    }

    pub(super) fn observe_taken(&mut self) -> Option<Arc<Notice>> {
        let observer = self.observer.as_mut()?;
        if observer.complete
            && self.tiles.is_empty()
            && self.active.as_ref()?.access == HeifTileAccess::Take
        {
            observer.release("taken", 0)
        } else {
            None
        }
    }

    pub(super) fn observe_cancel(&mut self) -> Option<Arc<Notice>> {
        self.observer
            .as_mut()?
            .release("cancelled", self.tiles.len())
    }
}

impl Drop for ServiceState {
    fn drop(&mut self) {
        if let Some(observer) = &mut self.observer {
            let notice = observer.release("shutdown", self.tiles.len());
            self.tiles.clear();
            drop(notice);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::heif_service::*;
    use std::sync::{Weak, mpsc};

    fn install(
        service: &HeifDecodeService,
        generation: u64,
        access: HeifTileAccess,
    ) -> (HeifDecodeSession, Arc<AtomicBool>) {
        let file = tempfile::NamedTempFile::new().unwrap();
        let token = CancellationToken::default();
        let flag = token.shared_flag();
        let backend_plan = HeifBackendPlan::cached_artifact();
        let backend = backend_plan.first();
        let session = HeifDecodeSession {
            id: format!("heif-{generation}"),
            generation,
            width: 2,
            height: 1,
            tile_size: 1,
            expected_tiles: 2,
            backend: backend.kind(),
            acceleration: backend.acceleration(),
            status: HeifDecodeStatus::Decoding,
        };
        service
            .install(ActiveSession {
                id: session.id.clone(),
                generation,
                access,
                path: file.path().to_owned(),
                decode_path: file.path().to_owned(),
                source_revision: crate::cache::SourceRevision::observe(file.path()).unwrap(),
                display_sharpening: false,
                cancellation: token,
                backend_plan,
            })
            .unwrap();
        (session, flag)
    }

    fn diagnostics(session: &HeifDecodeSession) -> HeifDiagnostics {
        HeifDiagnostics {
            backend: session.backend,
            acceleration: session.acceleration,
            codec: None,
            queue_wait_ms: 0,
            decode_ms: 0,
            tile_publish_ms: 0,
            total_ms: 0,
            fallback_reason: None,
        }
    }

    fn tile() -> HeifTile {
        HeifTile {
            width: 1,
            height: 1,
            payload: HeifTileData::Rgba {
                stride: 4,
                bytes: Arc::from([1, 2, 3, 255]),
            },
        }
    }

    #[test]
    fn usage_tracks_replaced_payloads_and_resets_after_a_session_change() {
        let (tx, rx) = mpsc::channel();
        let service =
            HeifDecodeService::with_store_usage_observer(move |_, generation, reason, n, usage| {
                tx.send((generation, reason, n, usage)).unwrap();
            });
        let (first, flag) = install(&service, 1, HeifTileAccess::Shared);
        let put = |x, value| assert!(service.insert_tile_if_current(&first, &flag, x, 0, value));
        put(0, tile());
        put(1, tile());
        put(
            0,
            HeifTile {
                payload: HeifTileData::Jpeg(Arc::from([1, 2, 3])),
                ..tile()
            },
        );
        assert!(service.tile(&first.id, 1, 0, 0).is_some());
        assert!(service.cancel(&first.id));
        assert!(rx.try_recv().is_err());
        let (next, _) = install(&service, 2, HeifTileAccess::Take);
        assert_eq!(
            rx.try_recv().unwrap(),
            (
                1,
                "replaced",
                2,
                HeifStoreUsage {
                    peak_tiles: 2,
                    peak_bytes: 8,
                    unread_bytes: 7,
                    shared_frame_bytes: 0,
                }
            )
        );
        assert!(service.cancel(&next.id));
        assert_eq!(
            rx.try_recv().unwrap(),
            (2, "cancelled", 0, HeifStoreUsage::default())
        );
    }

    #[test]
    fn usage_counts_one_display_frame_until_its_last_region_leaves() {
        let (tx, rx) = mpsc::channel();
        let service = HeifDecodeService::with_store_usage_observer(move |_, _, _, n, usage| {
            tx.send((n, usage)).unwrap();
        });
        let image = Arc::new(DynamicImage::ImageRgba8(RgbaImage::new(2, 1)));
        for generation in 1..=2 {
            let (session, flag) = install(&service, generation, HeifTileAccess::Take);
            for x in 0..2 {
                assert!(service.publish_tile_if_current(
                    &session,
                    &flag,
                    StoredTile::Display {
                        image: Arc::clone(&image),
                        width: 1,
                        height: 1
                    },
                    tile_event(&session, x, 0, 1, 1, false),
                    &mut |_| {},
                ));
            }
            assert!(
                service
                    .take_tile(&session.id, generation + 1, 0, 0)
                    .is_none()
            );
            for x in 0..generation as u32 {
                assert!(service.take_tile(&session.id, generation, x, 0).is_some());
            }
            assert!(service.cancel(&session.id));
            assert_eq!(
                rx.try_recv().unwrap(),
                (
                    2 - generation as usize,
                    HeifStoreUsage {
                        peak_tiles: 2,
                        peak_bytes: 8,
                        unread_bytes: if generation == 1 { 8 } else { 0 },
                        shared_frame_bytes: 8,
                    }
                )
            );
        }
    }

    #[test]
    fn last_take_before_during_or_after_complete_reports_once() {
        let (tx, rx) = mpsc::channel();
        let service = HeifDecodeService::with_store_observer(move |id, generation, reason, n| {
            tx.send((id.to_owned(), generation, reason, n)).unwrap();
        });
        for generation in 1..=3 {
            let (session, flag) = install(&service, generation, HeifTileAccess::Take);
            let take = |x| assert!(service.take_tile(&session.id, generation, x, 0).is_some());
            assert!(service.insert_tile_if_current(&session, &flag, 0, 0, tile()));
            take(0);
            assert!(rx.try_recv().is_err());
            assert!(service.insert_tile_if_current(&session, &flag, 1, 0, tile()));
            if generation == 1 {
                take(1);
                assert!(rx.try_recv().is_err());
            }
            assert!(service.complete_if_current(
                &session,
                &flag,
                diagnostics(&session),
                &mut |_| {
                    if generation == 2 {
                        take(1);
                    }
                    assert!(rx.try_recv().is_err());
                }
            ));
            if generation == 3 {
                assert!(rx.try_recv().is_err());
                take(1);
            }
            assert!(service.cancel(&session.id));
            assert_eq!(rx.try_recv().unwrap(), (session.id, generation, "taken", 0));
        }
        drop(service);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn cancellation_in_publish_releases_the_frame_and_both_locks_before_reentry() {
        let (tx, rx) = mpsc::channel();
        let image = Arc::new(DynamicImage::new_rgba8(1, 1));
        let pixels = Arc::downgrade(&image);
        let service = Arc::new_cyclic(|weak: &Weak<HeifDecodeService>| {
            let weak = weak.clone();
            HeifDecodeService::with_store_observer(move |id, generation, reason, n| {
                let service = weak.upgrade().unwrap();
                assert!(service.state.try_lock().is_ok());
                assert!(service.publication.try_lock().is_ok());
                assert!(pixels.upgrade().is_none());
                assert!(service.cancel(id));
                tx.send((generation, reason, n)).unwrap();
            })
        });
        let (session, flag) = install(&service, 4, HeifTileAccess::Take);
        assert!(service.publish_tile_if_current(
            &session,
            &flag,
            StoredTile::Display {
                image,
                width: 1,
                height: 1
            },
            tile_event(&session, 0, 0, 1, 1, false),
            &mut |_| {
                assert!(service.cancel(&session.id));
                assert!(rx.try_recv().is_err());
            },
        ));
        assert_eq!(rx.try_recv().unwrap(), (4, "cancelled", 1));
        assert!(!service.insert_tile_if_current(&session, &flag, 1, 0, tile()));
        drop(service);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn shared_cancel_waits_for_replacement_or_shutdown() {
        let (tx, rx) = mpsc::channel();
        let service = HeifDecodeService::with_store_observer(move |_, generation, reason, n| {
            tx.send((generation, reason, n)).unwrap();
        });
        let (shared, flag) = install(&service, 5, HeifTileAccess::Shared);
        assert!(service.insert_tile_if_current(&shared, &flag, 0, 0, tile()));
        assert!(service.complete_if_current(&shared, &flag, diagnostics(&shared), &mut |_| {}));
        assert!(service.cancel(&shared.id));
        assert!(service.tile(&shared.id, 5, 0, 0).is_some());
        assert!(rx.try_recv().is_err());
        let (empty, _) = install(&service, 6, HeifTileAccess::Take);
        assert_eq!(rx.try_recv().unwrap(), (5, "replaced", 1));
        assert!(!service.cancel(&shared.id));
        assert!(!service.complete_if_current(
            &shared,
            &AtomicBool::new(false),
            diagnostics(&shared),
            &mut |_| {},
        ));
        assert!(service.cancel(&empty.id));
        assert_eq!(rx.try_recv().unwrap(), (6, "cancelled", 0));
        let (last, flag) = install(&service, 7, HeifTileAccess::Shared);
        assert!(service.insert_tile_if_current(&last, &flag, 0, 0, tile()));
        assert!(service.cancel(&last.id));
        assert!(rx.try_recv().is_err());
        drop(service);
        assert_eq!(rx.try_recv().unwrap(), (7, "shutdown", 1));
        assert!(rx.try_recv().is_err());
    }
}
