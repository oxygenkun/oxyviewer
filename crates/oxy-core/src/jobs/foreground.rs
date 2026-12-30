use parking_lot::{Condvar, Mutex};
use std::time::{Duration, Instant};

/// Cooperative I/O admission. Running OS reads are never interrupted.
pub struct ForegroundGate {
    state: Mutex<State>,
    changed: Condvar,
}

struct State {
    stopped: bool,
    active: usize,
    quiet_after: Instant,
}

impl Default for ForegroundGate {
    fn default() -> Self {
        Self {
            state: Mutex::new(State {
                stopped: false,
                active: 0,
                quiet_after: Instant::now(),
            }),
            changed: Condvar::new(),
        }
    }
}

impl ForegroundGate {
    pub(crate) const QUIET_PERIOD: Duration = Duration::from_millis(300);

    /// Limit the delay for one unit of work even when foreground reads never
    /// stop. The cancellation check must not acquire the foreground lock.
    pub(crate) fn admit_background(&self, budget: Duration, cancelled: &impl Fn() -> bool) -> bool {
        let deadline = Instant::now() + budget;
        self.wait_for_background_or_cancel(&|| cancelled() || Instant::now() >= deadline);
        !cancelled() && !self.is_stopped()
    }

    /// Only a scan that yielded through continuous pressure earns a short
    /// slice for adjacent entries. Idle scans recheck on every entry.
    /// The caller still checks cancellation after each checkpoint.
    pub(crate) fn admit_scan_slice(&self, cancelled: &impl Fn() -> bool) -> Option<Instant> {
        const SLICE: Duration = Duration::from_millis(8);
        (self.is_busy() && self.admit_background(Self::QUIET_PERIOD, cancelled) && self.is_busy())
            .then(|| Instant::now() + SLICE)
    }

    pub fn enter(&self) -> ForegroundGuard<'_> {
        self.state.lock().active += 1;
        ForegroundGuard {
            gate: self,
            extend_quiet_period: true,
        }
    }

    /// Protect follow-up reads without restarting the producer's quiet period.
    /// Automatic paging and selected file reads can outlive the original work.
    pub(crate) fn enter_continuation(&self) -> ForegroundGuard<'_> {
        self.state.lock().active += 1;
        ForegroundGuard {
            gate: self,
            extend_quiet_period: false,
        }
    }

    pub fn is_busy(&self) -> bool {
        let state = self.state.lock();
        state.active > 0 || Instant::now() < state.quiet_after
    }

    pub fn stop(&self) {
        self.state.lock().stopped = true;
        self.changed.notify_all();
    }

    pub fn is_stopped(&self) -> bool {
        self.state.lock().stopped
    }

    pub fn wait_for_background(&self) {
        self.wait_for_background_operation(None);
    }

    pub(crate) fn wait_for_background_or_cancel(&self, cancelled: &impl Fn() -> bool) {
        self.wait_for_background_operation(Some(cancelled));
    }

    fn wait_for_background_operation(&self, cancelled: Option<&dyn Fn() -> bool>) {
        let mut state = self.state.lock();
        loop {
            if state.stopped || cancelled.is_some_and(|cancelled| cancelled()) {
                return;
            }
            if state.active > 0 {
                if cancelled.is_some() {
                    self.changed.wait_for(&mut state, Duration::from_millis(30));
                } else {
                    self.changed.wait(&mut state);
                }
            } else if let Some(remaining) = state.quiet_after.checked_duration_since(Instant::now())
            {
                let interval = if cancelled.is_some() {
                    remaining.min(Duration::from_millis(30))
                } else {
                    remaining
                };
                self.changed.wait_for(&mut state, interval);
            } else {
                return;
            }
        }
    }
}

pub struct ForegroundGuard<'a> {
    gate: &'a ForegroundGate,
    extend_quiet_period: bool,
}

impl Drop for ForegroundGuard<'_> {
    fn drop(&mut self) {
        let mut state = self.gate.state.lock();
        state.active -= 1;
        if self.extend_quiet_period {
            state.quiet_after = Instant::now() + ForegroundGate::QUIET_PERIOD;
        }
        self.gate.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn continuation_blocks_only_while_reading_and_preserves_the_first_page_deadline() {
        let gate = ForegroundGate::default();
        let first = gate.enter_continuation();
        let second = gate.enter_continuation();
        drop(first);
        assert!(gate.is_busy());
        drop(second);
        assert!(!gate.is_busy());

        let page = gate.enter_continuation();
        let started = Instant::now();
        drop(gate.enter());
        let deadline = gate.state.lock().quiet_after;
        assert!(deadline >= started + Duration::from_millis(300));
        drop(page);
        for _ in 0..400 {
            drop(gate.enter_continuation());
        }
        assert_eq!(gate.state.lock().quiet_after, deadline);
    }

    #[test]
    fn background_waits_for_all_foreground_consumers() {
        let gate = ForegroundGate::default();
        let first = gate.enter();
        let second = gate.enter();
        drop(first);
        assert!(gate.is_busy());
        drop(second);
        gate.wait_for_background();
        assert!(!gate.is_busy());
    }

    #[test]
    fn stop_wakes_background_even_while_a_foreground_guard_survives() {
        let gate = std::sync::Arc::new(ForegroundGate::default());
        let _foreground = gate.enter();
        let background = std::sync::Arc::clone(&gate);
        let (finished, receiver) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            background.wait_for_background();
            finished.send(()).unwrap();
        });
        gate.stop();
        receiver.recv_timeout(Duration::from_secs(1)).unwrap();
        worker.join().unwrap();
    }
}
