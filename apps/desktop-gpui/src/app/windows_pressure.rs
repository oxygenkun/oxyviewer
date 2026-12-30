//! Windows memory notifications are level-triggered. Wait for recovery after
//! low memory, never repeatedly wake on a condition that is still true.
use oxy_core::resources::neighbors::MemoryPressure;
use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    sync::Arc,
    thread,
};
use windows::Win32::{
    Foundation::{HANDLE, WAIT_EVENT, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::{
        Memory::{
            CreateMemoryResourceNotification, HighMemoryResourceNotification,
            LowMemoryResourceNotification, MEMORY_RESOURCE_NOTIFICATION_TYPE,
        },
        Threading::{CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects},
    },
};

fn notification(kind: MEMORY_RESOURCE_NOTIFICATION_TYPE) -> io::Result<OwnedHandle> {
    // SAFETY: success transfers one CloseHandle-compatible handle to us.
    unsafe {
        Ok(OwnedHandle::from_raw_handle(
            CreateMemoryResourceNotification(kind)?.0,
        ))
    }
}

fn event() -> io::Result<OwnedHandle> {
    // SAFETY: unnamed manual-reset event with default security, owned on success.
    unsafe {
        Ok(OwnedHandle::from_raw_handle(
            CreateEventW(None, true, false, None)?.0,
        ))
    }
}

fn signal(event: &OwnedHandle) {
    // SAFETY: the borrowed event stays open throughout the call.
    let _ = unsafe { SetEvent(HANDLE(event.as_raw_handle())) };
}

pub(super) struct Monitor(Arc<OwnedHandle>);

impl Monitor {
    pub(super) fn start(handler: impl Fn(MemoryPressure) + Send + 'static) -> Option<Self> {
        let subscribe = || {
            Self::attach(
                notification(LowMemoryResourceNotification)?,
                notification(HighMemoryResourceNotification)?,
                handler,
            )
        };
        subscribe()
            .inspect_err(|e| eprintln!("Memory notifications unavailable: {e}"))
            .ok()
    }

    fn attach(
        low: OwnedHandle,
        high: OwnedHandle,
        handler: impl Fn(MemoryPressure) + Send + 'static,
    ) -> io::Result<Self> {
        let monitor = Self(Arc::new(event()?));
        let stop = Arc::clone(&monitor.0);
        thread::Builder::new()
            .name("memory-pressure".into())
            .spawn(move || {
                use MemoryPressure::{Critical, Normal, Warning};
                let stop = HANDLE(stop.as_raw_handle());
                let low = HANDLE(low.as_raw_handle());
                let high = HANDLE(high.as_raw_handle());
                let mut level = Normal;
                loop {
                    // Windows exposes only low and high. Pause distant work first,
                    // then trim if low is still signalled after a one-second grace
                    // period. In the neutral band keep the current admission limit.
                    let (handles, timeout) = match level {
                        Normal => ([stop, low], INFINITE),
                        Warning => ([stop, high], 1000),
                        Critical => ([stop, high], INFINITE),
                    };
                    // SAFETY: all three owners live on this thread until it exits.
                    // Stop is first so it wins ties, including during the grace period.
                    let mut result = unsafe { WaitForMultipleObjects(&handles, false, timeout) };
                    if result == WAIT_TIMEOUT {
                        // SAFETY: same live handles. If neither condition holds,
                        // sleep until one does, without starting another timer.
                        result =
                            unsafe { WaitForMultipleObjects(&[stop, high, low], false, INFINITE) };
                    }
                    level = match result {
                        WAIT_OBJECT_0 => break,
                        WAIT_EVENT(1) if level == Normal => Warning,
                        WAIT_EVENT(1) => Normal,
                        WAIT_EVENT(2) => Critical,
                        _ => {
                            if level != Normal {
                                handler(Normal);
                            }
                            break;
                        }
                    };
                    handler(level);
                }
            })?;
        Ok(monitor)
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        // Never join a running service callback on the UI thread.
        signal(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc, time::Duration};
    use windows::Win32::System::Threading::ResetEvent;

    #[test]
    fn windows_pressure_coalesces_sustained_low_recovers_and_stops() {
        use MemoryPressure::{Critical, Normal, Warning};
        let low = event().unwrap();
        let high = event().unwrap();
        let (tx, rx) = mpsc::channel::<MemoryPressure>();
        let monitor = Monitor::attach(
            low.try_clone().unwrap(),
            high.try_clone().unwrap(),
            move |level| {
                let _ = tx.send(level);
            },
        )
        .unwrap();
        let next = || rx.recv_timeout(Duration::from_secs(4));
        signal(&low);
        assert_eq!(next(), Ok(Warning));
        signal(&low);
        assert_eq!(next(), Ok(Critical));
        // SAFETY: each reset uses the original live manual-reset event.
        unsafe { ResetEvent(HANDLE(low.as_raw_handle())) }.unwrap();
        signal(&high);
        assert_eq!(next(), Ok(Normal));
        // SAFETY: the high event remains owned by this test.
        unsafe { ResetEvent(HANDLE(high.as_raw_handle())) }.unwrap();
        signal(&low);
        assert_eq!(next(), Ok(Warning));
        drop(monitor);
        assert_eq!(next(), Err(mpsc::RecvTimeoutError::Disconnected));
    }

    #[test]
    fn dropping_windows_system_subscription_wakes_the_waiter() {
        let (tx, rx) = mpsc::channel::<MemoryPressure>();
        let monitor = Monitor::start(move |_| {
            let _ = &tx;
        })
        .unwrap();
        drop(monitor);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(4)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
    }
}
