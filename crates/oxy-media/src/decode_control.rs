//! Media-specific decode admission and source-work coalescing.
//! This is not the runtime request queue and does not preempt active decoders.

use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc, Condvar, LazyLock, Mutex, Weak,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

// Thumbnail extraction and full rendering have independent admission capacity.
// RAW development additionally serializes its large native working set.
static RAW_FULL_DECODE_GATE: DecodeGate = DecodeGate::with_capacity(1);
static THUMBNAIL_DECODE_GATE: LazyLock<DecodeGate> =
    LazyLock::new(|| DecodeGate::with_capacity(crate::control::image_worker_count()));
static FULL_DECODE_GATE: LazyLock<DecodeGate> =
    LazyLock::new(|| DecodeGate::with_capacity(crate::control::loupe_worker_count()));
pub(crate) const CONVERSION_BYTES: usize = 256 * 1024 * 1024;
static BYTE_POOLS: LazyLock<BytePools> = LazyLock::new(|| {
    BytePools::new(std::env::var_os("OXY_PREVIEW_TRACE").as_deref() == Some("1".as_ref()))
});
// A stale selection may finish writing its rebuildable JPEG without blocking
// the foreground decode gate needed by the newly selected HEIF.
static HEIF_SESSION_CACHE_WRITE_LOCK: Mutex<()> = Mutex::new(());

// Per-source locks coalesce duplicate cache work across render levels.
type SourceLock = parking_lot::Mutex<()>;
static DECODE_LOCKS: LazyLock<Mutex<HashMap<String, Weak<SourceLock>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static DECODE_LOCK_ACQUISITIONS: AtomicUsize = AtomicUsize::new(0);

/// Priority for the unified decode gate. Higher priorities jump ahead of
/// lower-priority waiters but never preempt a running decode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DecodePriority {
    /// Overscan/off-screen thumbnails — served only when nothing else wants the gate.
    Background,
    /// On-screen thumbnails and filmstrip — served before background work.
    Visible,
    /// The currently-selected loupe image — served first.
    Foreground,
}

impl From<crate::types::PreviewPriority> for DecodePriority {
    fn from(priority: crate::types::PreviewPriority) -> Self {
        use crate::types::PreviewPriority;
        match priority {
            PreviewPriority::Preload | PreviewPriority::Nearby => Self::Background,
            PreviewPriority::Visible => Self::Visible,
            PreviewPriority::Loupe => Self::Foreground,
        }
    }
}

/// Process-wide admission estimates. Shared mappings can be charged by
/// multiple permits. These peaks do not measure resident memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecodePoolStats {
    pub byte_limit: usize,
    pub slot_limit: usize,
    pub active_bytes: usize,
    pub active: usize,
    pub peak_bytes: usize,
    /// Permits held when the byte peak was first reached.
    pub active_at_peak_bytes: usize,
    pub peak_active: usize,
}

/// The two byte pools can reach their peaks at different times. Decoder
/// lanes that only limit concurrency have no byte reservations to report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecodeBudgetStats {
    pub conversion: DecodePoolStats,
    pub pixel_input: DecodePoolStats,
}

/// Take one consistent snapshot. Disabled tracing and busy pools yield None.
pub fn decode_budget_stats() -> Option<DecodeBudgetStats> {
    BYTE_POOLS.try_stats()
}

struct BytePools {
    conversion: DecodeGate,
    pixel_input: DecodeGate,
}

impl BytePools {
    fn new(trace: bool) -> Self {
        Self {
            conversion: DecodeGate::with_budget(2, CONVERSION_BYTES, trace),
            // The coefficient estimate for a 60 MP camera JPEG may exceed
            // the conversion budget. Give person analysis its own slot.
            pixel_input: DecodeGate::with_budget(1, 512 * 1024 * 1024, trace),
        }
    }

    fn try_stats(&self) -> Option<DecodeBudgetStats> {
        if !self.conversion.track_peaks {
            return None;
        }
        let conversion = self.conversion.state.try_lock().ok()?;
        let pixel_input = self.pixel_input.state.try_lock().ok()?;
        Some(DecodeBudgetStats {
            conversion: self.conversion.stats(&conversion),
            pixel_input: self.pixel_input.stats(&pixel_input),
        })
    }
}

struct DecodeGate {
    state: Mutex<DecodeGateState>,
    ready: Condvar,
    capacity: usize,
    byte_capacity: usize,
    track_peaks: bool,
}

struct DecodeGateState {
    active: usize,
    active_bytes: usize,
    peak_bytes: usize,
    active_at_peak_bytes: usize,
    peak_active: usize,
    next_ticket: u64,
    waiters: VecDeque<DecodeWaiter>,
}

impl DecodeGateState {
    const fn new() -> Self {
        Self {
            active: 0,
            active_bytes: 0,
            peak_bytes: 0,
            active_at_peak_bytes: 0,
            peak_active: 0,
            next_ticket: 0,
            waiters: VecDeque::new(),
        }
    }
}

struct DecodeWaiter {
    ticket: u64,
    priority: DecodePriority,
    queued_at: Instant,
}

pub(crate) struct DecodePermit<'a> {
    gate: &'a DecodeGate,
    bytes: usize,
}

impl DecodeGate {
    #[cfg(test)]
    const fn new() -> Self {
        Self::with_capacity(1)
    }

    const fn with_capacity(capacity: usize) -> Self {
        Self::with_budget(capacity, usize::MAX, false)
    }

    const fn with_budget(capacity: usize, byte_capacity: usize, track_peaks: bool) -> Self {
        Self {
            state: Mutex::new(DecodeGateState::new()),
            ready: Condvar::new(),
            capacity,
            byte_capacity,
            track_peaks,
        }
    }

    fn stats(&self, state: &DecodeGateState) -> DecodePoolStats {
        DecodePoolStats {
            byte_limit: self.byte_capacity,
            slot_limit: self.capacity,
            active_bytes: state.active_bytes,
            active: state.active,
            peak_bytes: state.peak_bytes,
            active_at_peak_bytes: state.active_at_peak_bytes,
            peak_active: state.peak_active,
        }
    }

    fn acquire(
        &self,
        priority: DecodePriority,
        cancelled: &impl Fn() -> bool,
    ) -> Result<DecodePermit<'_>, crate::MediaError> {
        self.acquire_bytes(priority, 0, cancelled)
    }

    fn acquire_bytes(
        &self,
        priority: DecodePriority,
        bytes: usize,
        cancelled: &impl Fn() -> bool,
    ) -> Result<DecodePermit<'_>, crate::MediaError> {
        if bytes > self.byte_capacity {
            return Err(crate::MediaError::ResourceBudgetExhausted {
                budget: "thumbnail conversion",
                current: 0,
                limit: self.byte_capacity,
                requested: bytes,
            });
        }
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let ticket = state.next_ticket;
        state.next_ticket = state.next_ticket.wrapping_add(1);
        state.waiters.push_back(DecodeWaiter {
            ticket,
            priority,
            queued_at: Instant::now(),
        });
        loop {
            if cancelled() {
                state.waiters.retain(|waiter| waiter.ticket != ticket);
                self.ready.notify_all();
                return Err(crate::MediaError::Cancelled);
            }
            let selected = selected_ticket(&state.waiters);
            if state.active < self.capacity
                && selected == Some(ticket)
                && bytes <= self.byte_capacity - state.active_bytes
            {
                state.waiters.retain(|waiter| waiter.ticket != ticket);
                state.active += 1;
                state.active_bytes += bytes;
                // Only admission can raise either peak. Shrink and drop
                // already reduce the live counters under this same lock.
                if self.track_peaks {
                    state.peak_active = state.peak_active.max(state.active);
                    if state.active_bytes > state.peak_bytes {
                        state.peak_bytes = state.active_bytes;
                        state.active_at_peak_bytes = state.active;
                    }
                }
                return Ok(DecodePermit { gate: self, bytes });
            }
            let (next, _) = self
                .ready
                .wait_timeout(state, Duration::from_millis(25))
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state = next;
        }
    }
}

fn effective_priority(waiter: &DecodeWaiter) -> u8 {
    let base = match waiter.priority {
        DecodePriority::Background => 0,
        DecodePriority::Visible => 1,
        DecodePriority::Foreground => 2,
    };
    let aging = waiter.queued_at.elapsed().as_secs().min(2) as u8;
    if waiter.priority == DecodePriority::Foreground {
        2
    } else {
        (base + aging).min(1)
    }
}

fn selected_ticket(waiters: &VecDeque<DecodeWaiter>) -> Option<u64> {
    waiters
        .iter()
        .max_by_key(|waiter| (effective_priority(waiter), u64::MAX - waiter.ticket))
        .map(|waiter| waiter.ticket)
}

impl DecodePermit<'_> {
    /// Return unused working memory without giving up the active slot.
    pub(crate) fn shrink_bytes_to(&mut self, bytes: usize) {
        if bytes >= self.bytes {
            return;
        }
        let mut state = self
            .gate
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.active_bytes -= self.bytes - bytes;
        self.bytes = bytes;
        self.gate.ready.notify_all();
    }
}

impl Drop for DecodePermit<'_> {
    fn drop(&mut self) {
        let mut state = self
            .gate
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.active -= 1;
        state.active_bytes -= self.bytes;
        self.gate.ready.notify_all();
    }
}

#[cfg(test)]
thread_local! {
    // Observe the calling worker's admission without saturating the shared gate.
    pub(crate) static LAST_CONVERSION_PRIORITY: std::cell::Cell<Option<DecodePriority>> =
        const { std::cell::Cell::new(None) };
}

#[cfg(test)]
pub(crate) fn conversion_usage() -> Option<(usize, usize)> {
    let state = BYTE_POOLS.conversion.state.try_lock().ok()?;
    Some((state.active, state.active_bytes))
}

/// Observe a producer's actual handoff without waiting inside the registry.
/// Fixture tests sharing the process-wide observer run one at a time.
#[cfg(test)]
pub(crate) fn conversion_at_publication<T>(publish: impl FnOnce() -> T) -> (T, (usize, usize)) {
    use std::{cell::Cell, sync::Once};

    thread_local! {
        static AT_PUBLICATION: Cell<Option<(usize, usize)>> = const { Cell::new(None) };
    }
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        assert!(
            crate::shared_resource_registry().observe_leases(|_, event| {
                if matches!(event, crate::ResourceLeaseEvent::Published(_))
                    && AT_PUBLICATION.get().is_some()
                {
                    AT_PUBLICATION.set(conversion_usage());
                }
            })
        );
    });
    AT_PUBLICATION.set(Some((0, 0)));
    let result = publish();
    (result, AT_PUBLICATION.take().unwrap())
}

/// Shared admission for thumbnail pixel conversions. Estimated temporary bytes
/// include input, decoder working set and output; retained browser images are
/// intentionally outside this transient budget.
pub(crate) fn acquire_conversion(
    priority: DecodePriority,
    bytes: usize,
    cancelled: &impl Fn() -> bool,
) -> Result<DecodePermit<'static>, crate::MediaError> {
    #[cfg(test)]
    LAST_CONVERSION_PRIORITY.set(Some(priority));
    BYTE_POOLS
        .conversion
        .acquire_bytes(priority, bytes, cancelled)
}

/// One temporary source-preparation frame for explicit background analysis.
/// Model weights and the retained, downscaled frame are owned by its worker.
pub(crate) fn acquire_pixel_input(
    bytes: usize,
    cancelled: &impl Fn() -> bool,
) -> Result<DecodePermit<'static>, crate::MediaError> {
    BYTE_POOLS
        .pixel_input
        .acquire_bytes(DecodePriority::Background, bytes, cancelled)
        .map_err(|error| match error {
            crate::MediaError::ResourceBudgetExhausted {
                current,
                limit,
                requested,
                ..
            } => crate::MediaError::ResourceBudgetExhausted {
                budget: "background media pixels",
                current,
                limit,
                requested,
            },
            error => error,
        })
}

/// Acquire capacity within the requested render lane. Native decoders must
/// observe the same cancellation signal during their work.
pub(crate) fn acquire_poster(
    priority: DecodePriority,
    cancelled: &impl Fn() -> bool,
) -> Result<DecodePermit<'static>, crate::MediaError> {
    // Keep large decoder allocations out of the photo conversion budget.
    static POSTERS: DecodeGate = DecodeGate::with_capacity(2);
    POSTERS.acquire(priority, cancelled)
}

pub(crate) fn acquire_decode<F: Fn() -> bool>(
    level: crate::types::RenderLevel,
    priority: DecodePriority,
    cancelled: &F,
) -> Result<DecodePermit<'static>, crate::MediaError> {
    if level == crate::types::RenderLevel::Full {
        FULL_DECODE_GATE.acquire(priority, cancelled)
    } else {
        THUMBNAIL_DECODE_GATE.acquire(priority, cancelled)
    }
}

pub(crate) fn try_acquire_heif_session_cache_write() -> Option<impl Drop> {
    match HEIF_SESSION_CACHE_WRITE_LOCK.try_lock() {
        Ok(guard) => Some(guard),
        Err(std::sync::TryLockError::WouldBlock) => None,
        Err(std::sync::TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
    }
}

/// Returns the shared lock for one source. The registry stores only weak
/// references, so browsing new files cannot retain one mutex per source for
/// the lifetime of the process. Callers own the `Arc` while locking it.
pub(crate) fn file_lock(cache_key: &str) -> Arc<SourceLock> {
    let mut locks = DECODE_LOCKS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if DECODE_LOCK_ACQUISITIONS
        .fetch_add(1, Ordering::Relaxed)
        .is_multiple_of(64)
    {
        reclaim_file_locks(&mut locks);
    }
    if let Some(lock) = locks.get(cache_key).and_then(Weak::upgrade) {
        return lock;
    }
    let lock = Arc::new(SourceLock::new(()));
    locks.insert(cache_key.to_owned(), Arc::downgrade(&lock));
    lock
}

fn reclaim_file_locks(locks: &mut HashMap<String, Weak<SourceLock>>) {
    locks.retain(|_, lock| lock.strong_count() > 0);
}

pub(crate) fn acquire_file_lock<'a>(
    lock: &'a SourceLock,
    cancelled: &impl Fn() -> bool,
) -> Result<parking_lot::MutexGuard<'a, ()>, crate::MediaError> {
    // Wake on release. The timeout bounds how long a waiter can go
    // without checking cancellation while a decoder still owns the lock.
    while !cancelled() {
        if let Some(guard) = lock.try_lock_for(Duration::from_millis(25)) {
            if cancelled() {
                break;
            }
            return Ok(guard);
        }
    }
    Err(crate::MediaError::Cancelled)
}

/// Keep the single large RAW working set separate from source decoding.
/// A selected photo can pass waiting analysis or prefetch work, but never
/// interrupts the running decoder. Release wakes waiters immediately.
pub(crate) fn acquire_raw_full_decode(
    priority: DecodePriority,
    cancelled: &impl Fn() -> bool,
) -> Result<DecodePermit<'static>, crate::MediaError> {
    RAW_FULL_DECODE_GATE.acquire(priority, cancelled)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::mpsc,
        thread,
        time::{Duration, Instant},
    };

    #[test]
    fn full_admission_is_independent_of_saturated_thumbnail_capacity() {
        let thumbnail = DecodeGate::with_capacity(2);
        let full = DecodeGate::with_capacity(2);
        let _thumbnail_a = thumbnail
            .acquire(DecodePriority::Visible, &|| false)
            .unwrap();
        let _thumbnail_b = thumbnail
            .acquire(DecodePriority::Visible, &|| false)
            .unwrap();
        let started = Instant::now();
        let _full = full
            .acquire(DecodePriority::Foreground, &|| {
                started.elapsed() > Duration::from_secs(1)
            })
            .unwrap();
        assert_eq!(thumbnail.state.lock().unwrap().active, 2);
        assert_eq!(full.state.lock().unwrap().active, 1);
    }

    #[test]
    fn maps_domain_priority_to_private_gate_priority() {
        use crate::types::PreviewPriority;

        assert_eq!(
            DecodePriority::from(PreviewPriority::Preload),
            DecodePriority::Background
        );
        assert_eq!(
            DecodePriority::from(PreviewPriority::Nearby),
            DecodePriority::Background
        );
        assert_eq!(
            DecodePriority::from(PreviewPriority::Visible),
            DecodePriority::Visible
        );
        assert_eq!(
            DecodePriority::from(PreviewPriority::Loupe),
            DecodePriority::Foreground
        );
    }

    #[test]
    fn cancelled_raw_waiter_never_takes_the_running_sensor_slot() {
        let active = acquire_raw_full_decode(DecodePriority::Background, &|| false).unwrap();
        // Let the selected request join the queue before cancelling it.
        let checks = AtomicUsize::new(0);
        let waiting = acquire_raw_full_decode(DecodePriority::Foreground, &|| {
            checks.fetch_add(1, Ordering::Relaxed) > 0
        });
        assert!(matches!(waiting, Err(crate::MediaError::Cancelled)));
        drop(active);
        let _next = acquire_raw_full_decode(DecodePriority::Foreground, &|| false).unwrap();
    }

    #[test]
    fn analysis_input_has_one_bounded_slot_independent_of_thumbnail_admission() {
        let permit = acquire_pixel_input(404_075_487, &|| false).unwrap();
        let foreground = acquire_conversion(DecodePriority::Foreground, 1024, &|| false).unwrap();
        assert!(matches!(
            acquire_pixel_input(1024, &|| true),
            Err(crate::MediaError::Cancelled)
        ));
        drop(permit);
        drop(foreground);
        assert!(matches!(
            acquire_pixel_input(512 * 1024 * 1024 + 1, &|| false),
            Err(crate::MediaError::ResourceBudgetExhausted {
                budget: "background media pixels",
                ..
            })
        ));
    }

    #[test]
    fn decode_budget_peaks_track_overlapping_permits_after_shrink_and_release() {
        let pools = BytePools::new(true);
        let mut first = pools
            .conversion
            .acquire_bytes(DecodePriority::Visible, 90, &|| false)
            .unwrap();
        first.shrink_bytes_to(10);
        let analysis = pools
            .pixel_input
            .acquire_bytes(DecodePriority::Background, 400, &|| false)
            .unwrap();
        // Overlap another worker's reservation without timing a race.
        thread::scope(|scope| {
            scope.spawn(|| {
                let _second = pools
                    .conversion
                    .acquire_bytes(DecodePriority::Foreground, 80, &|| false)
                    .unwrap();
                let stats = pools.try_stats().unwrap();
                assert_eq!(
                    stats.conversion,
                    DecodePoolStats {
                        byte_limit: CONVERSION_BYTES,
                        slot_limit: 2,
                        active_bytes: 90,
                        active: 2,
                        peak_bytes: 90,
                        active_at_peak_bytes: 1,
                        peak_active: 2,
                    }
                );
                assert_eq!(stats.pixel_input.active_bytes, 400);
            });
        });
        assert_eq!(pools.try_stats().unwrap().conversion.active_bytes, 10);
        let third = pools
            .conversion
            .acquire_bytes(DecodePriority::Visible, 95, &|| false)
            .unwrap();
        drop((first, third, analysis));
        let stats = pools.try_stats().unwrap();
        assert_eq!(stats.conversion.active, 0);
        assert_eq!(stats.conversion.active_bytes, 0);
        assert_eq!(stats.conversion.peak_bytes, 105);
        assert_eq!(stats.conversion.active_at_peak_bytes, 2);
        assert_eq!(stats.conversion.peak_active, 2);
        assert_eq!(
            stats.pixel_input,
            DecodePoolStats {
                byte_limit: 512 * 1024 * 1024,
                slot_limit: 1,
                active_bytes: 0,
                active: 0,
                peak_bytes: 400,
                active_at_peak_bytes: 1,
                peak_active: 1,
            }
        );
    }

    #[test]
    fn decode_budget_snapshot_skips_busy_or_disabled_pools() {
        let pools = BytePools::new(true);
        for gate in [&pools.conversion, &pools.pixel_input] {
            let guard = gate.state.lock().unwrap();
            assert!(pools.try_stats().is_none());
            drop(guard);
            assert!(pools.try_stats().is_some());
        }
        let quiet = BytePools::new(false);
        let _permit = quiet
            .conversion
            .acquire_bytes(DecodePriority::Visible, 42, &|| false)
            .unwrap();
        assert!(quiet.try_stats().is_none());
        let state = quiet.conversion.state.lock().unwrap();
        assert_eq!(state.active_bytes, 42);
        assert_eq!((state.peak_active, state.peak_bytes), (0, 0));
    }

    #[test]
    fn conversion_shrink_keeps_the_slot_and_returns_only_unused_bytes() {
        let gate = DecodeGate::with_budget(2, 100, false);
        let mut thumbnail = gate
            .acquire_bytes(DecodePriority::Background, 80, &|| false)
            .unwrap();
        thumbnail.shrink_bytes_to(10);
        thumbnail.shrink_bytes_to(99);
        let attempted = std::cell::Cell::new(false);
        let selected = gate
            .acquire_bytes(DecodePriority::Foreground, 90, &|| attempted.replace(true))
            .unwrap();
        {
            let state = gate.state.lock().unwrap();
            assert_eq!((state.active, state.active_bytes), (2, 100));
        }
        drop(selected);
        assert_eq!(gate.state.lock().unwrap().active_bytes, 10);

        let mut slot = gate.acquire(DecodePriority::Visible, &|| false).unwrap();
        slot.shrink_bytes_to(5);
        thumbnail.shrink_bytes_to(0);
        {
            let state = gate.state.lock().unwrap();
            assert_eq!((state.active, state.active_bytes), (2, 0));
        }
        drop((slot, thumbnail));
        let state = gate.state.lock().unwrap();
        assert_eq!((state.active, state.active_bytes), (0, 0));
    }

    #[test]
    fn conversion_budget_cancellation_and_unwind_return_capacity() {
        let gate = DecodeGate::with_budget(2, 100, false);
        assert!(matches!(
            gate.acquire_bytes(DecodePriority::Visible, 101, &|| false),
            Err(crate::MediaError::ResourceBudgetExhausted { .. })
        ));
        let first = gate
            .acquire_bytes(DecodePriority::Visible, 80, &|| false)
            .unwrap();
        let began = Instant::now();
        assert!(matches!(
            gate.acquire_bytes(DecodePriority::Visible, 30, &|| began.elapsed()
                > Duration::from_millis(30)),
            Err(crate::MediaError::Cancelled)
        ));
        assert_eq!(gate.state.lock().unwrap().active_bytes, 80);
        assert!(gate.state.lock().unwrap().waiters.is_empty());
        drop(first);
        let failure = std::panic::catch_unwind(|| {
            let _permit = gate
                .acquire_bytes(DecodePriority::Visible, 100, &|| false)
                .unwrap();
            panic!("conversion failed");
        });
        assert!(failure.is_err());
        assert_eq!(gate.state.lock().unwrap().active_bytes, 0);
        assert_eq!(gate.state.lock().unwrap().active, 0);
    }

    #[test]
    fn equal_priority_waiters_are_fifo() {
        let now = Instant::now();
        let waiters = VecDeque::from([
            DecodeWaiter {
                ticket: 10,
                priority: DecodePriority::Visible,
                queued_at: now,
            },
            DecodeWaiter {
                ticket: 11,
                priority: DecodePriority::Visible,
                queued_at: now,
            },
        ]);
        assert_eq!(selected_ticket(&waiters), Some(10));
    }

    #[test]
    fn aging_prevents_background_starvation() {
        let waiter = DecodeWaiter {
            ticket: 0,
            priority: DecodePriority::Background,
            queued_at: Instant::now() - Duration::from_secs(2),
        };
        assert_eq!(effective_priority(&waiter), 1);
    }

    #[test]
    fn decode_permit_releases_gate_during_unwind() {
        let gate = DecodeGate::new();
        let result = std::panic::catch_unwind(|| {
            let _permit = gate.acquire(DecodePriority::Foreground, &|| false).unwrap();
            panic!("simulate a failed decode");
        });
        assert!(result.is_err());
        assert_eq!(gate.state.lock().unwrap().active, 0);
        let permit = gate.acquire(DecodePriority::Background, &|| false).unwrap();
        assert_eq!(gate.state.lock().unwrap().active, 1);
        drop(permit);
        assert_eq!(gate.state.lock().unwrap().active, 0);
    }

    #[test]
    fn multiple_decodes_leave_capacity_for_selected_image() {
        let gate = DecodeGate::with_capacity(3);
        let first = gate.acquire(DecodePriority::Visible, &|| false).unwrap();
        let second = gate.acquire(DecodePriority::Background, &|| false).unwrap();
        let selected = gate.acquire(DecodePriority::Foreground, &|| false).unwrap();
        assert_eq!(gate.state.lock().unwrap().active, 3);
        drop((first, second, selected));
        assert_eq!(gate.state.lock().unwrap().active, 0);
    }

    #[test]
    fn old_background_never_overtakes_current_selection() {
        let waiters = VecDeque::from([
            DecodeWaiter {
                ticket: 0,
                priority: DecodePriority::Background,
                queued_at: Instant::now() - Duration::from_secs(60),
            },
            DecodeWaiter {
                ticket: 1,
                priority: DecodePriority::Foreground,
                queued_at: Instant::now(),
            },
        ]);
        assert_eq!(selected_ticket(&waiters), Some(1));
    }

    #[test]
    fn file_lock_reuses_identity_and_does_not_block_different_sources() {
        let first = file_lock("test-file-lock-identity-a");
        let first_guard = first.lock();
        assert!(first.try_lock().is_none());
        // Acquiring another source while the first is held must not retain
        // the registry mutex or accidentally serialize all source work.
        let other = file_lock("test-file-lock-identity-b");
        let other_guard = other.lock();
        assert!(!Arc::ptr_eq(&first, &other));
        drop(other_guard);
        drop(first_guard);

        let again = file_lock("test-file-lock-identity-a");
        let again_guard = again.lock();
        assert!(Arc::ptr_eq(&first, &again));
        assert!(first.try_lock().is_none());
        drop(again_guard);
        assert!(first.try_lock().is_some());
    }

    #[test]
    fn file_lock_recovers_after_a_source_decode_panics() {
        // Keep the same lock alive across unwinding.
        let source = file_lock("test-file-lock-poison");
        let result = std::panic::catch_unwind(|| {
            let source = file_lock("test-file-lock-poison");
            let _guard = source.lock();
            panic!("simulate a failed source decode");
        });
        assert!(result.is_err());
        let guard = source.try_lock().expect("decoder left source locked");
        assert!(source.try_lock().is_none());
        drop(guard);
    }

    #[test]
    fn waiting_for_source_lock_observes_cancellation() {
        let source = file_lock("test-file-lock-cancellation");
        let _guard = source.lock();
        let cancelled = std::sync::atomic::AtomicBool::new(false);
        let started = Instant::now();
        let result = acquire_file_lock(&source, &|| {
            if started.elapsed() >= Duration::from_millis(40) {
                cancelled.store(true, Ordering::Release);
            }
            cancelled.load(Ordering::Acquire)
        });

        assert!(matches!(result, Err(crate::MediaError::Cancelled)));
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn source_lock_handoff_rechecks_cancellation() {
        let source = file_lock("test-source-lock-handoff-cancel");
        let neighbor = std::cell::Cell::new(Some(source.lock()));
        let token = crate::control::CancellationToken::default();
        let result = acquire_file_lock(&source, &|| {
            // Selection changes after the waiter samples its flag, just
            // before the previous owner releases this source.
            let cancelled = token.is_cancelled();
            token.cancel();
            drop(neighbor.take());
            cancelled
        });
        assert!(matches!(result, Err(crate::MediaError::Cancelled)));
        assert!(source.try_lock().is_some());
    }

    #[test]
    #[ignore = "isolated release-to-acquisition timing probe"]
    fn source_lock_handoff_latency() {
        let timeout = Duration::from_secs(2);
        for hold_ms in [1, 5, 10] {
            let source = file_lock("test-source-lock-handoff-latency");
            let neighbor = source.lock();
            let selected = Arc::clone(&source);
            let (tx, rx) = mpsc::channel();
            let worker = thread::spawn(move || {
                let ready = std::cell::Cell::new(Some(tx));
                let start = Instant::now();
                let _guard = acquire_file_lock(&selected, &|| {
                    if let Some(ready) = ready.take() {
                        ready.send(()).unwrap();
                    }
                    start.elapsed() >= timeout
                })
                .unwrap();
                Instant::now()
            });
            rx.recv_timeout(timeout).unwrap();
            thread::sleep(Duration::from_millis(hold_ms));
            let released = Instant::now();
            drop(neighbor);
            let delay = worker.join().unwrap().duration_since(released);
            eprintln!("hold_ms={hold_ms} handoff_us={}", delay.as_micros());
        }
    }

    #[test]
    fn file_lock_registry_reclaims_unowned_entries() {
        let key = "test-file-lock-reclamation";
        {
            let _source = file_lock(key);
            assert!(DECODE_LOCKS.lock().unwrap().contains_key(key));
        }
        let mut locks = DECODE_LOCKS.lock().unwrap();
        reclaim_file_locks(&mut locks);
        assert!(!locks.contains_key(key));
    }

    #[test]
    fn decode_gate_prefers_foreground_then_visible_then_background() {
        // The gate is now format-agnostic; the priority contract (loupe first,
        // visible second, overscan last) is preserved unchanged.
        let gate = Arc::new(DecodeGate::new());
        let active = gate.acquire(DecodePriority::Background, &|| false).unwrap();
        let (acquired_tx, acquired_rx) = mpsc::channel();
        let spawn_waiter = |priority| {
            let gate = gate.clone();
            let acquired_tx = acquired_tx.clone();
            thread::spawn(move || {
                let _permit = gate.acquire(priority, &|| false).unwrap();
                acquired_tx.send(priority).unwrap();
            })
        };
        let nearby = spawn_waiter(DecodePriority::Background);
        let visible = spawn_waiter(DecodePriority::Visible);
        let loupe = spawn_waiter(DecodePriority::Foreground);

        let started = Instant::now();
        loop {
            let state = gate
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let foreground = state
                .waiters
                .iter()
                .filter(|waiter| waiter.priority == DecodePriority::Foreground)
                .count();
            let visible = state
                .waiters
                .iter()
                .filter(|waiter| waiter.priority == DecodePriority::Visible)
                .count();
            if foreground == 1 && visible == 1 {
                // Queued higher priorities cannot preempt the active permit.
                assert_eq!(state.active, 1);
                assert!(matches!(
                    acquired_rx.try_recv(),
                    Err(mpsc::TryRecvError::Empty)
                ));
                break;
            }
            drop(state);
            assert!(started.elapsed() < Duration::from_secs(1));
            thread::yield_now();
        }
        drop(active);

        assert_eq!(
            acquired_rx.recv_timeout(Duration::from_secs(1)).unwrap(),
            DecodePriority::Foreground
        );
        assert_eq!(
            acquired_rx.recv_timeout(Duration::from_secs(1)).unwrap(),
            DecodePriority::Visible
        );
        assert_eq!(
            acquired_rx.recv_timeout(Duration::from_secs(1)).unwrap(),
            DecodePriority::Background
        );
        nearby.join().unwrap();
        visible.join().unwrap();
        loupe.join().unwrap();
    }

    #[test]
    fn decode_gate_orders_visible_thumbnail_before_nearby() {
        // Regression for the unified gate: a visible thumbnail that arrives
        // *after* a nearby one must still be served first. This is the core
        // "scroll into view jumps the queue" guarantee for every format.
        let gate = Arc::new(DecodeGate::new());
        let active = gate.acquire(DecodePriority::Foreground, &|| false).unwrap();
        let (acquired_tx, acquired_rx) = mpsc::channel();
        let spawn_waiter = |priority| {
            let gate = gate.clone();
            let acquired_tx = acquired_tx.clone();
            thread::spawn(move || {
                let _permit = gate.acquire(priority, &|| false).unwrap();
                acquired_tx.send(priority).unwrap();
            })
        };
        // Nearby arrives first, visible second.
        let nearby = spawn_waiter(DecodePriority::Background);
        let visible = spawn_waiter(DecodePriority::Visible);

        let started = Instant::now();
        loop {
            let state = gate
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if state
                .waiters
                .iter()
                .filter(|waiter| waiter.priority == DecodePriority::Visible)
                .count()
                == 1
            {
                break;
            }
            drop(state);
            assert!(started.elapsed() < Duration::from_secs(1));
            thread::yield_now();
        }
        drop(active);

        assert_eq!(
            acquired_rx.recv_timeout(Duration::from_secs(1)).unwrap(),
            DecodePriority::Visible
        );
        assert_eq!(
            acquired_rx.recv_timeout(Duration::from_secs(1)).unwrap(),
            DecodePriority::Background
        );
        visible.join().unwrap();
        nearby.join().unwrap();
    }
}
