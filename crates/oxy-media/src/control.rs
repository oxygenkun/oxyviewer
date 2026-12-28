//! Cooperative controls shared by media work and its callers.

use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering},
};
use std::time::Instant;

/// Maximum concurrent image workers, based on the CPUs available to this process.
pub fn image_worker_count() -> usize {
    static COUNT: std::sync::LazyLock<usize> =
        std::sync::LazyLock::new(|| std::thread::available_parallelism().map_or(1, usize::from));
    *COUNT
}

/// Full rendering has independent capacity, including a slot for a replacement
/// selection while a cancelled native call unwinds.
pub const fn loupe_worker_count() -> usize {
    2
}

/// Cloneable cooperative cancellation shared by queues and blocking workers.
#[derive(Debug, Clone, Default)]
pub struct CancellationToken {
    cancelled: Arc<AtomicBool>,
    first_cancel: Option<Arc<OnceLock<Instant>>>,
}

impl CancellationToken {
    /// Explicit timing probes can observe the first cancellation without
    /// sampling a worker or changing its native cancellation flag.
    pub fn timed() -> Self {
        Self {
            first_cancel: Some(Arc::default()),
            ..Self::default()
        }
    }

    pub fn cancelled_at(&self) -> Option<Instant> {
        self.first_cancel.as_ref()?.get().copied()
    }

    pub fn cancel(&self) {
        if let Some(first) = &self.first_cancel {
            first.get_or_init(Instant::now);
        }
        self.cancelled.store(true, Ordering::Release);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    /// Share cancellation with native adapters that poll an atomic flag.
    pub fn shared_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.cancelled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_timed_tokens_share_the_first_cancellation_instant() {
        let plain = CancellationToken::default();
        plain.cancel();
        assert!(plain.cancelled_at().is_none());

        let token = CancellationToken::timed();
        let worker = token.clone();
        assert!(worker.cancelled_at().is_none());
        token.cancel();
        let first = worker.cancelled_at().unwrap();
        worker.cancel();
        assert_eq!(token.cancelled_at(), Some(first));
        assert!(worker.shared_flag().load(Ordering::Acquire));
    }
}
