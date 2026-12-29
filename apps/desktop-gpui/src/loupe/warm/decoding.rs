//! The single neighbor worker can hand an in-progress JPEG to selected Full.
//! Only the producer owns the conversion. The cache retains no extra pixels.
use super::{
    Warm,
    recent::{Identity, Selection},
};
use oxy_media::NativePixels;
use std::{
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};

pub(crate) struct Decoding {
    key: Identity,
    input: Arc<Vec<u8>>,
    claim: Mutex<Claim>,
}

enum Claim {
    Open,
    Waiting(usize, Selection, mpsc::SyncSender<NativePixels>),
    Finished,
}

impl Decoding {
    pub(crate) fn owner(&self) -> Option<usize> {
        // join() takes the cache lock first. Release the claim before
        // consulting the selection on both producer paths.
        let (id, selection) = match &*self.claim.lock().unwrap() {
            Claim::Waiting(id, selection, _) => (*id, selection.clone()),
            _ => return None,
        };
        selection.current().then_some(id)
    }

    // Seal the handoff even if the producer finished during a byte comparison.
    pub(crate) fn finish(&self) -> Option<(usize, mpsc::SyncSender<NativePixels>)> {
        let claim = std::mem::replace(&mut *self.claim.lock().unwrap(), Claim::Finished);
        let Claim::Waiting(id, selection, tx) = claim else {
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
        bytes: &[u8],
        cancelled: impl Fn() -> bool,
    ) -> Option<NativePixels> {
        let decoding = self.0.lock().unwrap().decoding.upgrade()?;
        if &decoding.key != key || decoding.input.as_slice() != bytes || cancelled() {
            return None;
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let producer = Arc::downgrade(&decoding);
        let selection = {
            let state = self.0.lock().unwrap();
            if !state.decoding.ptr_eq(&producer) {
                return None;
            }
            let mut claim = decoding.claim.lock().unwrap();
            if !matches!(*claim, Claim::Open) {
                return None;
            }
            // A validated claim belongs to selected Full. Disabling prefetch
            // closes admission, while a new selection or a clear cancels it.
            let selection = state.recent.selection(self);
            *claim = Claim::Waiting(id, selection.clone(), tx);
            selection
        };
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
        // Rapid reversals can outlive the waiter while native decode runs.
        // Give up only this pending claim, without retaining the producer.
        if let Some(decoding) = producer.upgrade() {
            let mut claim = decoding.claim.lock().unwrap();
            if matches!(*claim, Claim::Waiting(owner, ..) if owner == id) {
                *claim = Claim::Open;
            }
        }
        None
    }
}
