//! The neighbor worker can hand an in-progress original or developed JPEG to selected Full.
//! Only the producer owns the conversion. The cache retains no extra pixels.
use super::{
    VERIFICATION_CHUNK, Warm,
    recent::{Identity, Selection},
};
use oxy_media::NativePixels;
use std::{
    sync::{Arc, Mutex, Weak, mpsc},
    time::Duration,
};

pub(crate) struct Decoding {
    key: Identity,
    input: Arc<Vec<u8>>,
    claim: Mutex<Claim>,
}

enum Claim {
    Open,
    Waiting {
        id: usize,
        selection: Selection,
        centered: bool,
        tx: mpsc::SyncSender<NativePixels>,
    },
    Finished,
}

#[derive(Clone)]
pub(super) struct Waiter {
    producer: Weak<Decoding>,
    owner: usize,
    generation: u64,
}

impl Waiter {
    // Both selection change and the retiring Full worker can get here.
    // Do not reopen a finished decode or withdraw a later claim on return.
    pub(super) fn cancel(self) {
        let Some(producer) = self.producer.upgrade() else {
            return;
        };
        let mut claim = producer.claim.lock().unwrap();
        if matches!(&*claim, Claim::Waiting { id, selection, .. }
            if *id == self.owner && selection.generation == self.generation)
        {
            let old = std::mem::replace(&mut *claim, Claim::Open);
            drop(claim);
            drop(old);
        }
    }
}

impl Decoding {
    // Full and the producer can both be holding a large compressed image.
    // Bound stale work on a switch, including the last partial chunk.
    fn matches_input(&self, full: &Arc<Vec<u8>>, cancelled: impl Fn() -> bool) -> bool {
        if self.input.len() != full.len() || cancelled() {
            return false;
        }
        Arc::ptr_eq(&self.input, full)
            || self
                .input
                .chunks(VERIFICATION_CHUNK)
                .zip(full.chunks(VERIFICATION_CHUNK))
                .all(|(source, selected)| source == selected && !cancelled())
    }

    #[cfg(test)]
    pub(super) fn has_waiter(&self) -> bool {
        matches!(*self.claim.lock().unwrap(), Claim::Waiting { .. })
    }

    pub(crate) fn owner(&self) -> Option<usize> {
        self.current().map(|(id, _)| id)
    }

    pub(crate) fn zoom_owner(&self) -> Option<usize> {
        self.current()
            .and_then(|(id, centered)| centered.then_some(id))
    }

    fn current(&self) -> Option<(usize, bool)> {
        // join() takes the cache lock first. Release the claim before
        // consulting the selection on both producer paths.
        let (id, selection, centered) = match &*self.claim.lock().unwrap() {
            Claim::Waiting {
                id,
                selection,
                centered,
                ..
            } => (*id, selection.clone(), *centered),
            _ => return None,
        };
        selection.current().then_some((id, centered))
    }

    // Seal the handoff even if the producer finished during a byte comparison.
    pub(crate) fn finish(&self) -> Option<(usize, mpsc::SyncSender<NativePixels>)> {
        let claim = std::mem::replace(&mut *self.claim.lock().unwrap(), Claim::Finished);
        let Claim::Waiting {
            id, selection, tx, ..
        } = claim
        else {
            return None;
        };
        selection.current().then_some((id, tx))
    }
}

impl Warm {
    pub(crate) fn decoding(
        &self,
        generation: u64,
        key: Identity,
        input: &Arc<Vec<u8>>,
    ) -> Option<Arc<Decoding>> {
        let mut state = self.0.lock().unwrap();
        if state.generation != generation {
            return None;
        }
        let decoding = Arc::new(Decoding {
            key,
            input: Arc::clone(input),
            claim: Mutex::new(Claim::Open),
        });
        state.decoding = Arc::downgrade(&decoding);
        Some(decoding)
    }

    // Compare the validated Full input outside the cache lock. A source
    // replacement, failed decode or late claim falls back to normal Full.
    pub(crate) fn join(
        &self,
        id: usize,
        key: &Identity,
        bytes: &mut Arc<Vec<u8>>,
        centered: bool,
        cancelled: impl Fn() -> bool,
    ) -> Option<NativePixels> {
        let (decoding, selection) = {
            let state = self.0.lock().unwrap();
            (state.decoding.upgrade()?, state.recent.selection(self))
        };
        if &decoding.key != key || !decoding.matches_input(bytes, &cancelled) {
            return None;
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let producer = Arc::downgrade(&decoding);
        let waiter = {
            let mut state = self.0.lock().unwrap();
            if !state.decoding.ptr_eq(&producer) || state.recent.generation != selection.generation
            {
                return None;
            }
            let mut claim = decoding.claim.lock().unwrap();
            if !matches!(*claim, Claim::Open) {
                return None;
            }
            // A validated claim belongs to selected Full. Disabling prefetch
            // closes admission, while a new selection or a clear cancels it.
            let waiter = Waiter {
                producer,
                owner: id,
                generation: selection.generation,
            };
            *claim = Claim::Waiting {
                id,
                selection: selection.clone(),
                centered,
                tx,
            };
            state.waiter = Some(waiter.clone());
            waiter
        };
        // After the exact match and claim, keep the producer's input for
        // fallback. Release Full's copy outside both locks before waiting.
        // Fit may still own its original buffer until it finishes.
        *bytes = Arc::clone(&decoding.input);
        // A failed or just-finished producer must disconnect the receiver.
        // Do not retain its sender on the waiting Full worker.
        drop(decoding);
        while !cancelled() && selection.current() {
            match rx.recv_timeout(Duration::from_millis(10)) {
                Ok(pixels) => {
                    return (!cancelled() && selection.current()).then_some(pixels);
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
        waiter.cancel();
        None
    }
}
