//! The single neighbor worker can hand an in-progress JPEG to selected Full.
//! Only the producer owns the conversion. The cache retains no extra pixels.
use super::{Warm, recent::Identity};
use oxy_media::NativePixels;
use std::{
    sync::{Arc, OnceLock, mpsc},
    time::Duration,
};

pub(crate) struct Decoding {
    key: Identity,
    input: Arc<Vec<u8>>,
    pub(crate) consumer: OnceLock<(usize, mpsc::SyncSender<NativePixels>)>,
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
            consumer: OnceLock::new(),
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
        let generation = {
            let state = self.0.lock().unwrap();
            if !state.decoding.ptr_eq(&Arc::downgrade(&decoding)) {
                return None;
            }
            decoding.consumer.set((id, tx)).ok()?;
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
        None
    }
}
