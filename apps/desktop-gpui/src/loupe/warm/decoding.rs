//! The single neighbor worker can hand an in-progress JPEG to selected Full.
//! Only the producer owns the conversion. The cache retains no extra pixels.
use super::{Warm, recent::Identity};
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
    Waiting(usize, mpsc::SyncSender<NativePixels>),
    Finished,
}

impl Decoding {
    pub(crate) fn owner(&self) -> Option<usize> {
        match *self.claim.lock().unwrap() {
            Claim::Waiting(id, _) => Some(id),
            _ => None,
        }
    }

    // Seal the handoff even if the producer finished during a byte comparison.
    pub(crate) fn finish(&self) -> Option<(usize, mpsc::SyncSender<NativePixels>)> {
        match std::mem::replace(&mut *self.claim.lock().unwrap(), Claim::Finished) {
            Claim::Waiting(id, tx) => Some((id, tx)),
            _ => None,
        }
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
        let generation = {
            let state = self.0.lock().unwrap();
            if !state.decoding.ptr_eq(&producer) {
                return None;
            }
            let mut claim = decoding.claim.lock().unwrap();
            if !matches!(*claim, Claim::Open) {
                return None;
            }
            *claim = Claim::Waiting(id, tx);
            state.generation
        };
        // A failed or just-finished producer must disconnect the receiver.
        // Do not retain its sender on the waiting Full worker.
        drop(decoding);
        while !cancelled() && self.available(generation).is_some() {
            match rx.recv_timeout(Duration::from_millis(10)) {
                Ok(pixels) => {
                    return (!cancelled() && self.available(generation).is_some())
                        .then_some(pixels);
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
        // Rapid reversals can outlive the waiter while native decode runs.
        // Give up only this pending claim, without retaining the producer.
        if let Some(decoding) = producer.upgrade() {
            let mut claim = decoding.claim.lock().unwrap();
            if matches!(*claim, Claim::Waiting(owner, _) if owner == id) {
                *claim = Claim::Open;
            }
        }
        None
    }
}
