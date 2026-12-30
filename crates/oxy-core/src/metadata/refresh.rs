//! Limit outstanding post-edit reads for hosts which consume updates in batches.
//! The edit worker is the only waiter. Neither the reader nor the host's shared
//! event thread waits for space.
use crate::runtime::CoreRuntime;
use std::sync::{Arc, Condvar, Mutex};

#[derive(Debug)]
struct Slots {
    available: Mutex<Option<usize>>,
    changed: Condvar,
}

#[derive(Clone)]
pub struct EditRefreshWindow(Arc<Slots>);

/// Shared by the queued read and its outstanding notifications. Replacing a
/// notification or discarding an invalidated request releases its share.
#[derive(Debug)]
pub struct EditRefresh {
    slots: Arc<Slots>,
}

impl EditRefreshWindow {
    pub fn new(runtime: &CoreRuntime, capacity: usize) -> Self {
        let slots = Arc::new(Slots {
            available: Mutex::new(Some(capacity.max(1))),
            changed: Condvar::new(),
        });
        let wake = Arc::downgrade(&slots);
        runtime.on_stop(move || {
            if let Some(slots) = wake.upgrade() {
                *slots
                    .available
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
                slots.changed.notify_all();
            }
        });
        Self(slots)
    }

    pub(crate) fn reserve(&self) -> Result<Arc<EditRefresh>, String> {
        let slots = &self.0;
        let available = slots
            .available
            .lock()
            .expect("edit refresh window poisoned");
        let mut available = slots
            .changed
            .wait_while(available, |n| *n == Some(0))
            .expect("edit refresh window poisoned");
        let remaining = available.as_mut().ok_or("application is shutting down")?;
        *remaining -= 1;
        Ok(Arc::new(EditRefresh {
            slots: Arc::clone(slots),
        }))
    }
}

impl Drop for EditRefresh {
    fn drop(&mut self) {
        if let Some(n) = self
            .slots
            .available
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_mut()
        {
            *n += 1;
            self.slots.changed.notify_one();
        }
    }
}
