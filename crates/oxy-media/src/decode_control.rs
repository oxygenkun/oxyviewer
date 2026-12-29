//! Media-specific decode admission and source-work coalescing.
//! This is not the runtime request queue and does not preempt active decoders.

use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc, Condvar, LazyLock, Mutex, MutexGuard, Weak,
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
static CONVERSION_GATE: DecodeGate = DecodeGate::with_budget(2, CONVERSION_BYTES);
// An explicit person-analysis job may read a 60 MP camera JPEG, whose
// conservative progressive-coefficient estimate exceeds the thumbnail pool.
// Give that work one separately bounded slot instead of raising preview limits.
static PIXEL_INPUT_GATE: DecodeGate = DecodeGate::with_budget(1, 512 * 1024 * 1024);
// A stale selection may finish writing its rebuildable JPEG without blocking
// the foreground decode gate needed by the newly selected HEIF.
static HEIF_SESSION_CACHE_WRITE_LOCK: Mutex<()> = Mutex::new(());

// Per-file locks coalesce duplicate cache work after the global decode gate has
// selected the next source. Shared by every format.
static DECODE_LOCKS: LazyLock<Mutex<HashMap<String, Weak<Mutex<()>>>>> =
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

struct DecodeGate {
    state: Mutex<DecodeGateState>,
    ready: Condvar,
    capacity: usize,
    byte_capacity: usize,
}

struct DecodeGateState {
    active: usize,
    active_bytes: usize,
    next_ticket: u64,
    waiters: VecDeque<DecodeWaiter>,
}

impl DecodeGateState {
    const fn new() -> Self {
        Self {
            active: 0,
            active_bytes: 0,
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
        Self::with_budget(capacity, usize::MAX)
    }

    const fn with_budget(capacity: usize, byte_capacity: usize) -> Self {
        Self {
            state: Mutex::new(DecodeGateState::new()),
            ready: Condvar::new(),
            capacity,
            byte_capacity,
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

/// Shared admission for thumbnail pixel conversions. Estimated temporary bytes
/// include input, decoder working set and output; retained browser images are
/// intentionally outside this transient budget.
pub(crate) fn acquire_conversion(
    priority: DecodePriority,
    bytes: usize,
    cancelled: &impl Fn() -> bool,
) -> Result<DecodePermit<'static>, crate::MediaError> {
    CONVERSION_GATE.acquire_bytes(priority, bytes, cancelled)
}

/// One temporary source-preparation frame for explicit background analysis.
/// Model weights and the retained, downscaled frame are owned by its worker.
pub(crate) fn acquire_pixel_input(
    bytes: usize,
    cancelled: &impl Fn() -> bool,
) -> Result<DecodePermit<'static>, crate::MediaError> {
    PIXEL_INPUT_GATE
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
pub(crate) fn file_lock(cache_key: &str) -> Arc<Mutex<()>> {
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
    let lock = Arc::new(Mutex::new(()));
    locks.insert(cache_key.to_owned(), Arc::downgrade(&lock));
    lock
}

fn reclaim_file_locks(locks: &mut HashMap<String, Weak<Mutex<()>>>) {
    locks.retain(|_, lock| lock.strong_count() > 0);
}

pub(crate) fn acquire_file_lock<'a>(
    lock: &'a Mutex<()>,
    cancelled: &impl Fn() -> bool,
) -> Result<MutexGuard<'a, ()>, crate::MediaError> {
    loop {
        if cancelled() {
            return Err(crate::MediaError::Cancelled);
        }
        match lock.try_lock() {
            Ok(guard) => return Ok(guard),
            Err(std::sync::TryLockError::Poisoned(poisoned)) => {
                return Ok(poisoned.into_inner());
            }
            Err(std::sync::TryLockError::WouldBlock) => {
                std::thread::sleep(Duration::from_millis(25));
            }
        }
    }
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
    fn conversion_budget_cancellation_and_unwind_return_capacity() {
        let gate = DecodeGate::with_budget(2, 100);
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
        let first_guard = first.lock().unwrap();
        assert!(matches!(
            first.try_lock(),
            Err(std::sync::TryLockError::WouldBlock)
        ));
        // Acquiring another source while the first is held must not retain
        // the registry mutex or accidentally serialize all source work.
        let other = file_lock("test-file-lock-identity-b");
        let other_guard = other.lock().unwrap();
        assert!(!Arc::ptr_eq(&first, &other));
        drop(other_guard);
        drop(first_guard);

        let again = file_lock("test-file-lock-identity-a");
        let again_guard = again.lock().unwrap();
        assert!(Arc::ptr_eq(&first, &again));
        assert!(matches!(
            first.try_lock(),
            Err(std::sync::TryLockError::WouldBlock)
        ));
        drop(again_guard);
        assert!(first.try_lock().is_ok());
    }

    #[test]
    fn file_lock_recovers_after_a_source_decode_panics() {
        let result = std::panic::catch_unwind(|| {
            let source = file_lock("test-file-lock-poison");
            let _guard = source.lock().unwrap();
            panic!("simulate a failed source decode");
        });
        assert!(result.is_err());
        let source = file_lock("test-file-lock-poison");
        let guard = source
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // The weak registry may reclaim the poisoned mutex when the panicking
        // owner drops its final Arc; either way, subsequent work can proceed.
        assert!(matches!(
            source.try_lock(),
            Err(std::sync::TryLockError::WouldBlock)
        ));
        drop(guard);
    }

    #[test]
    fn waiting_for_source_lock_observes_cancellation() {
        let source = file_lock("test-file-lock-cancellation");
        let _guard = source.lock().unwrap();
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
