//! Forward macOS memory pressure changes on the default dispatch queue.
use block2::RcBlock;
use dispatch2::{
    _dispatch_source_type_memorypressure, DispatchObject, DispatchRetained, DispatchSource,
    dispatch_source_memorypressure_flags_t as Flags,
};
use oxy_core::resources::neighbors::MemoryPressure;
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Arc,
};

const NORMAL: usize = Flags::DISPATCH_MEMORYPRESSURE_NORMAL.0 as usize;
const WARNING: usize = Flags::DISPATCH_MEMORYPRESSURE_WARN.0 as usize;
const CRITICAL: usize = Flags::DISPATCH_MEMORYPRESSURE_CRITICAL.0 as usize;

fn pressure(flags: usize) -> Option<MemoryPressure> {
    // If dispatch coalesces events, honor the most restrictive known level.
    if flags & CRITICAL != 0 {
        Some(MemoryPressure::Critical)
    } else if flags & WARNING != 0 {
        Some(MemoryPressure::Warning)
    } else if flags & NORMAL != 0 {
        Some(MemoryPressure::Normal)
    } else {
        None
    }
}

struct Subscription {
    source: DispatchRetained<DispatchSource>,
    handler: Box<dyn Fn(MemoryPressure) + Send + Sync>,
}

pub(super) struct Monitor {
    subscription: Arc<Subscription>,
}

#[cfg(feature = "quality-check")]
impl super::Services {
    pub(crate) fn monitor_offscreen_pressure(&self) -> impl Drop + use<> {
        Monitor::start(self.pressure_handler())
    }
}

impl Monitor {
    pub(super) fn start(handler: impl Fn(MemoryPressure) + Send + Sync + 'static) -> Self {
        // SAFETY: The SDK's static memory pressure type takes a zero handle
        // and a mask of pressure levels. The binding uses a mutable pointer
        // for this read-only type descriptor.
        let source = unsafe {
            DispatchSource::new(
                (&raw const _dispatch_source_type_memorypressure).cast_mut(),
                0,
                NORMAL | WARNING | CRITICAL,
                None,
            )
        };
        let monitor = Self::attach(source, handler);
        oxy_core::resources::diagnostics::PressureEvent::Subscribed.record();
        monitor
    }

    fn attach(
        source: DispatchRetained<DispatchSource>,
        handler: impl Fn(MemoryPressure) + Send + Sync + 'static,
    ) -> Self {
        let subscription = Arc::new(Subscription {
            source,
            handler: Box::new(handler),
        });
        // The source owns the block. A running callback keeps both the source
        // and handler alive across asynchronous cancellation without a cycle.
        let weak = Arc::downgrade(&subscription);
        let block = RcBlock::new(move || {
            let _ = catch_unwind(AssertUnwindSafe(|| {
                if let Some(active) = weak.upgrade()
                    && let Some(level) = pressure(active.source.data())
                {
                    (active.handler)(level);
                }
            }));
        });
        // SAFETY: Dispatch copies the no-argument block before returning.
        // Its only capture is a thread-safe weak reference with no borrows.
        unsafe {
            subscription
                .source
                .set_event_handler_with_block(RcBlock::as_ptr(&block));
        }
        subscription.source.activate();
        Self { subscription }
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.subscription.source.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dispatch2::_dispatch_source_type_data_or;
    use std::{sync::mpsc, time::Duration};

    #[test]
    fn pressure_takes_the_strongest_known_flag() {
        assert_eq!(pressure(0), None);
        assert_eq!(pressure(0x80), None);
        assert_eq!(pressure(NORMAL), Some(MemoryPressure::Normal));
        assert_eq!(pressure(WARNING), Some(MemoryPressure::Warning));
        assert_eq!(pressure(CRITICAL), Some(MemoryPressure::Critical));
        assert_eq!(pressure(NORMAL | WARNING), Some(MemoryPressure::Warning));
        assert_eq!(
            pressure(NORMAL | WARNING | CRITICAL),
            Some(MemoryPressure::Critical)
        );
    }

    #[test]
    fn dropping_monitor_cancels_system_source() {
        let monitor = Monitor::start(|_| {});
        let source = monitor.subscription.source.clone();
        assert_eq!(source.testcancel(), 0);
        drop(monitor);
        assert_ne!(source.testcancel(), 0);
    }

    #[test]
    fn synthetic_dispatch_events_deliver_pressure_and_recovery() {
        // SAFETY: A DATA_OR source takes a zero handle and mask. Only this
        // application-defined source receives synthetic events.
        let source = unsafe {
            DispatchSource::new(
                (&raw const _dispatch_source_type_data_or).cast_mut(),
                0,
                0,
                None,
            )
        };
        let (tx, rx) = mpsc::channel();
        let monitor = Monitor::attach(source, move |level| {
            let _ = tx.send(level);
        });
        for (flags, expected) in [
            (WARNING, MemoryPressure::Warning),
            (CRITICAL, MemoryPressure::Critical),
            (NORMAL, MemoryPressure::Normal),
        ] {
            monitor.subscription.source.merge_data(flags);
            assert_eq!(rx.recv_timeout(Duration::from_secs(2)), Ok(expected));
        }
        drop(monitor);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
    }
}
