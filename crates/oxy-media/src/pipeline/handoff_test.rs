//! Real-camera checks for cancellation during a private JPEG handoff.
use crate::{
    AppPreview, MediaError,
    control::{CancellationToken, ReusedJpeg},
    types::{PreviewPriority, PreviewResult},
};
use std::{
    thread,
    time::{Duration, Instant},
};

pub(super) fn settle(preview: AppPreview) -> PreviewResult {
    let registry = crate::shared_resource_registry();
    let id = &preview.result.resource.as_ref().unwrap().resource_id;
    let lease = registry.resolve(id).unwrap();
    registry.release(id);
    lease.validate_current().unwrap();
    drop(lease);
    for completion in preview.completions {
        assert!(matches!(
            completion.recv_timeout(Duration::from_secs(10)).unwrap(),
            crate::PersistenceCompletion::Persisted { .. }
        ));
    }
    preview.result
}

pub(super) fn check_handoff(
    load: impl Fn(PreviewPriority, &CancellationToken) -> Result<AppPreview, MediaError> + Sync,
    expected: fn(u64) -> ReusedJpeg,
) -> PreviewResult {
    check_handoff_between(
        PreviewPriority::Preload,
        PreviewPriority::Loupe,
        load,
        expected,
    )
}

pub(super) fn check_handoff_between(
    priority: PreviewPriority,
    next: PreviewPriority,
    load: impl Fn(PreviewPriority, &CancellationToken) -> Result<AppPreview, MediaError> + Sync,
    expected: fn(u64) -> ReusedJpeg,
) -> PreviewResult {
    let producer = CancellationToken::timed();
    producer.set_trace_job(19);
    let selected = CancellationToken::timed();
    selected.set_trace_job(27);
    let (old, current) = thread::scope(|scope| {
        let worker = scope.spawn(|| load(priority, &producer));
        // Switch on actual native entry. Queued jobs can be cancelled
        // without ever occupying the decoder.
        let deadline = Instant::now() + Duration::from_secs(10);
        #[cfg(windows)]
        let started = || {
            if matches!(expected(19), ReusedJpeg::Hsp(_)) {
                return producer.decode_started_at().is_some();
            }
            producer
                .wic_copy_started
                .load(std::sync::atomic::Ordering::Acquire)
        };
        #[cfg(target_os = "macos")]
        let started = || producer.decode_started_at().is_some();
        while !started() {
            assert!(!worker.is_finished() && Instant::now() < deadline);
            thread::sleep(Duration::from_millis(1));
        }
        producer.cancel();
        #[cfg(windows)]
        if matches!(expected(19), ReusedJpeg::Hsp(_)) {
            // A selection without a thumbnail waits for the SDR layer.
            thread::sleep(Duration::from_millis(125));
        }
        let current = load(next, &selected);
        (worker.join().unwrap(), current)
    });
    let old = old.map(settle);
    let full = settle(current.unwrap());
    assert!(matches!(old, Err(MediaError::Cancelled)));
    assert_eq!(producer.reused_jpeg(), None);
    assert_eq!(selected.reused_jpeg(), Some(expected(19)));
    assert_eq!(
        selected.decode_started_at(),
        None,
        "the next Full started a second decode"
    );
    full
}
