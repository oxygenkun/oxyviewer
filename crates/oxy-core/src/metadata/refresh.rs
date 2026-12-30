//! Limit outstanding post-edit reads for hosts which consume updates in batches.
//! The edit worker is the only waiter. Neither the reader nor the host's shared
//! event thread waits for space.
use crate::runtime::CoreRuntime;
use std::sync::{
    Arc, Condvar, Mutex,
    atomic::{AtomicUsize, Ordering},
};

#[derive(Debug, Default)]
struct Usage {
    paths: usize,
    bytes: usize,
}

#[derive(Debug)]
struct Slots {
    used: Mutex<Option<Usage>>,
    limit: Usage,
    changed: Condvar,
}

#[derive(Clone)]
pub struct EditRefreshWindow(Arc<Slots>);

/// Shared by the queued read and its outstanding notifications. Replacing a
/// notification or discarding an invalidated request releases its share.
#[derive(Debug)]
pub struct EditRefresh {
    slots: Arc<Slots>,
    bytes: AtomicUsize,
}

impl EditRefreshWindow {
    pub fn new(runtime: &CoreRuntime, capacity: usize) -> Self {
        Self::with_byte_limit(runtime, capacity, usize::MAX)
    }

    /// Admit a single oversized path when empty. Reads already in flight
    /// can reveal larger values, so this limit governs new admissions only.
    pub fn with_byte_limit(runtime: &CoreRuntime, capacity: usize, bytes: usize) -> Self {
        let slots = Arc::new(Slots {
            used: Mutex::new(Some(Usage::default())),
            limit: Usage {
                paths: capacity.max(1),
                bytes,
            },
            changed: Condvar::new(),
        });
        let wake = Arc::downgrade(&slots);
        runtime.on_stop(move || {
            if let Some(slots) = wake.upgrade() {
                *slots
                    .used
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
                slots.changed.notify_all();
            }
        });
        Self(slots)
    }

    pub(crate) fn reserve(&self, bytes: usize) -> Result<Arc<EditRefresh>, String> {
        let slots = &self.0;
        let used = slots.used.lock().expect("edit refresh window poisoned");
        let mut used = slots
            .changed
            .wait_while(used, |usage| {
                usage.as_ref().is_some_and(|u| {
                    u.paths >= slots.limit.paths
                        || (u.paths > 0 && bytes > slots.limit.bytes.saturating_sub(u.bytes))
                })
            })
            .expect("edit refresh window poisoned");
        let used = used.as_mut().ok_or("application is shutting down")?;
        used.paths += 1;
        used.bytes += bytes;
        Ok(Arc::new(EditRefresh {
            slots: Arc::clone(slots),
            bytes: AtomicUsize::new(bytes),
        }))
    }
}

impl EditRefresh {
    // The host merges by path. Retain the largest observed projection for
    // this read until its last notification is consumed or superseded.
    pub(crate) fn observe_bytes(&self, bytes: usize) {
        let previous = self.bytes.fetch_max(bytes, Ordering::Relaxed);
        if bytes > previous
            && let Some(usage) = self
                .slots
                .used
                .lock()
                .expect("edit refresh window poisoned")
                .as_mut()
        {
            usage.bytes += bytes - previous;
        }
    }
}

impl Drop for EditRefresh {
    fn drop(&mut self) {
        if let Some(used) = self
            .slots
            .used
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_mut()
        {
            used.paths -= 1;
            used.bytes -= *self.bytes.get_mut();
            self.slots.changed.notify_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc, thread, time::Duration};

    #[test]
    fn largest_projection_holds_back_new_reads_until_the_last_receipt() {
        let (runtime, _events) = CoreRuntime::channel();
        let window = EditRefreshWindow::with_byte_limit(&runtime, 8, 1024);
        let first = window.reserve(128).unwrap();
        let second = window.reserve(128).unwrap();
        let tags = Arc::clone(&first);
        first.observe_bytes(768);
        first.observe_bytes(512);
        first.observe_bytes(1024);
        drop(first);
        drop(second);
        assert_eq!(window.0.used.lock().unwrap().as_ref().unwrap().bytes, 1024);

        let (tx, rx) = mpsc::channel();
        let next = window.clone();
        let worker = thread::spawn(move || tx.send(next.reserve(128)).unwrap());
        assert!(matches!(
            rx.recv_timeout(Duration::from_millis(30)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        drop(tags);
        drop(rx.recv_timeout(Duration::from_secs(2)).unwrap().unwrap());
        worker.join().unwrap();
        assert_eq!(window.0.used.lock().unwrap().as_ref().unwrap().bytes, 0);
    }
}
