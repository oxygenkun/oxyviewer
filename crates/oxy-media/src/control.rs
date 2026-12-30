//! Cooperative controls shared by media work and its callers.

use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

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

/// Trace identity of the job that produced a reused, private JPEG.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReusedJpeg {
    Raw(u64),
    Hsp(u64),
}

#[derive(Debug, Default)]
struct Timings {
    job: OnceLock<u64>,
    reused_jpeg: OnceLock<ReusedJpeg>,
    cancel: OnceLock<Instant>,
    source: OnceLock<Instant>,
    decode: OnceLock<Instant>,
    raw_permit: OnceLock<Box<[Instant; 3]>>,
    tiff: OnceLock<Box<TiffProbe>>,
}

/// A packed TIFF strip has no native decode step. Track the conversion
/// permit and staged output separately from decoding the resulting PNG.
#[derive(Debug, Default)]
pub(crate) struct TiffProbe {
    pub stage: OnceLock<Instant>,
    pub wait: OnceLock<Instant>,
    pub source: OnceLock<Instant>,
    pub encode: OnceLock<Instant>,
    pub writes: OnceLock<TiffWrites>,
    pub written: OnceLock<Instant>,
    pub published: OnceLock<Instant>,
}

/// Wall time in file writes and bytes accepted by the staged PNG file.
/// These writes are a subset of the streaming interval.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TiffWrites {
    pub elapsed: Duration,
    pub bytes: u64,
}

#[derive(Debug, Default)]
struct CancelSignal {
    lock: parking_lot::Mutex<()>,
    ready: parking_lot::Condvar,
}

/// Cloneable cooperative cancellation shared by queues and blocking workers.
#[derive(Debug, Clone, Default)]
pub struct CancellationToken {
    cancelled: Arc<AtomicBool>,
    #[cfg(all(test, windows))]
    pub(crate) wic_copy_started: Arc<AtomicBool>,
    timings: Option<Arc<Timings>>,
    signal: Option<Arc<CancelSignal>>,
}

impl CancellationToken {
    /// Explicit timing probes can observe the first cancellation without
    /// sampling a worker or changing its native cancellation flag.
    pub fn timed() -> Self {
        Self {
            timings: Some(Arc::default()),
            ..Self::default()
        }
    }

    /// Enable interruptible waits before cloning the session token.
    /// Ordinary decode jobs only need the atomic flag.
    pub fn with_wait_signal(mut self) -> Self {
        self.signal.get_or_insert_default();
        self
    }

    pub(crate) fn wait_for_cancel(&self, interval: Duration) {
        if let Some(signal) = &self.signal {
            let mut guard = signal.lock.lock();
            signal
                .ready
                .wait_while_for(&mut guard, |_| !self.is_cancelled(), interval);
        } else if !self.is_cancelled() {
            std::thread::sleep(interval);
        }
    }

    pub fn cancelled_at(&self) -> Option<Instant> {
        self.timings.as_ref()?.cancel.get().copied()
    }

    /// Process-local trace identity. Never used for matching or admission.
    pub fn set_trace_job(&self, job: u64) {
        if let Some(timings) = &self.timings {
            let _ = timings.job.set(job);
        }
    }

    #[cfg(any(target_os = "macos", windows))]
    pub(crate) fn trace_job(&self) -> Option<u64> {
        self.timings.as_ref()?.job.get().copied()
    }

    #[cfg(any(target_os = "macos", windows))]
    pub(crate) fn record_jpeg_reuse(&self, source: ReusedJpeg) {
        if let Some(timings) = &self.timings {
            let _ = timings.reused_jpeg.set(source);
        }
    }

    /// Only recorded after the receiver successfully publishes the result.
    pub fn reused_jpeg(&self) -> Option<ReusedJpeg> {
        self.timings.as_ref()?.reused_jpeg.get().copied()
    }

    /// Original decoder of a successfully published, reused RAW development.
    pub fn reused_raw_job(&self) -> Option<u64> {
        match self.reused_jpeg()? {
            ReusedJpeg::Raw(job) => Some(job),
            ReusedJpeg::Hsp(_) => None,
        }
    }

    /// First instrumented source access, including a reused mapping.
    pub fn source_started_at(&self) -> Option<Instant> {
        self.timings.as_ref()?.source.get().copied()
    }

    /// First instrumented native pixel decode. Encoded delivery may skip it.
    pub fn decode_started_at(&self) -> Option<Instant> {
        self.timings.as_ref()?.decode.get().copied()
    }

    pub(crate) fn raw_permit_returned(&self, queued: Instant, granted: Instant) {
        if let Some(timings) = &self.timings {
            timings
                .raw_permit
                .get_or_init(|| Box::new([queued, granted, Instant::now()]));
        }
    }

    /// First Full RAW backend to acquire and return the sensor permit.
    /// Samples bracket acquisition and follow release, before publication.
    pub fn raw_permit_times(&self) -> Option<[Instant; 3]> {
        Some(**self.timings.as_ref()?.raw_permit.get()?)
    }

    pub(crate) fn tiff_probe(&self) -> Option<&TiffProbe> {
        Some(self.timings.as_ref()?.tiff.get_or_init(Box::default))
    }

    /// Staging, conversion wait, source open, PNG write, flush and
    /// publication for a successfully streamed Full. Cache hits skip it.
    pub fn tiff_full_stages(&self) -> Option<([Instant; 6], TiffWrites)> {
        let t = self.timings.as_ref()?.tiff.get()?;
        let stages = [
            *t.stage.get()?,
            *t.wait.get()?,
            *t.source.get()?,
            *t.encode.get()?,
            *t.written.get()?,
            *t.published.get()?,
        ];
        Some((stages, *t.writes.get()?))
    }

    /// Logical output discarded when cancellation interrupted PNG streaming.
    pub fn tiff_partial_writes(&self) -> Option<TiffWrites> {
        let t = self.timings.as_ref()?.tiff.get()?;
        if self.is_cancelled() && t.written.get().is_none() {
            t.writes.get().copied()
        } else {
            None
        }
    }

    pub(crate) fn start_source(&self) {
        if let Some(timings) = &self.timings {
            timings.source.get_or_init(Instant::now);
        }
    }

    pub(crate) fn start_decode(&self) {
        if let Some(timings) = &self.timings {
            timings.decode.get_or_init(Instant::now);
        }
    }

    pub fn cancel(&self) {
        if let Some(timings) = &self.timings {
            timings.cancel.get_or_init(Instant::now);
        }
        self.cancelled.store(true, Ordering::Release);
        if let Some(signal) = &self.signal {
            // Pair with the flag check before sleeping. Nobody holds this
            // lock during native work, cache I/O or a session callback.
            let _guard = signal.lock.lock();
            signal.ready.notify_all();
        }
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
    fn only_a_timed_job_reports_the_first_raw_permit() {
        let queued = Instant::now();
        let granted = Instant::now();
        let plain = CancellationToken::default();
        plain.raw_permit_returned(queued, granted);
        assert!(plain.raw_permit_times().is_none());

        let job = CancellationToken::timed();
        let worker = job.clone();
        assert!(job.raw_permit_times().is_none());
        worker.cancel();
        worker.raw_permit_returned(queued, granted);
        let first = job.raw_permit_times().unwrap();
        assert_eq!(first[..2], [queued, granted]);
        assert!(first[2] >= granted);
        worker.raw_permit_returned(Instant::now(), Instant::now());
        assert_eq!(job.raw_permit_times(), Some(first));
    }

    #[test]
    #[cfg(any(target_os = "macos", windows))]
    fn raw_reuse_only_links_traced_jobs() {
        let plain = CancellationToken::default();
        plain.set_trace_job(7);
        plain.record_jpeg_reuse(ReusedJpeg::Raw(4));
        assert_eq!(plain.trace_job(), None);
        assert_eq!(plain.reused_raw_job(), None);

        let current = CancellationToken::timed();
        let worker = current.clone();
        worker.set_trace_job(7);
        worker.record_jpeg_reuse(ReusedJpeg::Raw(4));
        assert_eq!(current.trace_job(), Some(7));
        assert_eq!(current.reused_raw_job(), Some(4));
        assert_eq!(current.decode_started_at(), None);

        let selected = CancellationToken::timed();
        selected.record_jpeg_reuse(ReusedJpeg::Hsp(9));
        assert_eq!(selected.reused_raw_job(), None);
        assert_eq!(selected.reused_jpeg(), Some(ReusedJpeg::Hsp(9)));
        assert_eq!(selected.decode_started_at(), None);
    }

    #[test]
    fn first_media_attempt_is_shared_only_by_timed_tokens() {
        let plain = CancellationToken::default();
        plain.start_source();
        plain.start_decode();
        assert_eq!(plain.source_started_at(), None);
        assert_eq!(plain.decode_started_at(), None);
        assert!(plain.tiff_probe().is_none());

        let token = CancellationToken::timed();
        let worker = token.clone();
        worker.tiff_probe().unwrap().stage.get_or_init(Instant::now);
        assert_eq!(token.tiff_full_stages(), None);
        worker.start_source();
        let source = token.source_started_at().unwrap();
        assert!(token.decode_started_at().is_none());
        worker.start_decode();
        let decode = token.decode_started_at().unwrap();
        assert!(source <= decode);
        worker.start_source();
        worker.start_decode();
        assert_eq!(token.source_started_at(), Some(source));
        assert_eq!(token.decode_started_at(), Some(decode));
        assert!(!token.is_cancelled());
    }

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
