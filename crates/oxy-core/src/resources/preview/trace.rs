//! Explicit replay only. Bounded, best-effort and path-free. Producers reserve
//! distinct slots. Only the host writes the report, outside queue locks.
use crate::jobs::CancellationToken;
use std::sync::{
    LazyLock, OnceLock,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Instant;

const LIMIT: usize = 16_384;
static TRACE: LazyLock<Option<Trace>> = LazyLock::new(|| {
    (std::env::var_os("OXY_PREVIEW_TRACE").as_deref() == Some("1".as_ref())).then(Trace::default)
});

struct Trace {
    start: Instant,
    rows: Box<[OnceLock<(u128, String)>]>,
    next: AtomicUsize,
}

impl Default for Trace {
    fn default() -> Self {
        Self {
            start: Instant::now(),
            rows: (0..LIMIT).map(|_| OnceLock::new()).collect(),
            next: AtomicUsize::new(0),
        }
    }
}

impl Trace {
    fn record(&self, line: String) {
        let slot = self.next.fetch_add(1, Ordering::Relaxed);
        if let Some(row) = self.rows.get(slot) {
            let _ = row.set((self.start.elapsed().as_micros(), line));
        }
    }
}

pub(crate) fn record(line: impl FnOnce() -> String) {
    if let Some(trace) = &*TRACE {
        trace.record(line());
    }
}

pub(super) fn token() -> CancellationToken {
    if TRACE.is_some() {
        CancellationToken::timed()
    } else {
        CancellationToken::default()
    }
}

// Only known host-generated request formats may enter diagnostic output.
pub(crate) fn id(value: &str) -> &str {
    let uuid = value.len() == 36
        && value.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        });
    let native = value.len() <= 64
        && ["grid-", "loupe-", "neighbor-", "full-"]
            .iter()
            .any(|prefix| {
                value.strip_prefix(prefix).is_some_and(|suffix| {
                    suffix.split('-').all(|part| part.parse::<usize>().is_ok())
                })
            });
    if uuid || native { value } else { "other" }
}

pub(crate) fn report() -> Option<String> {
    use std::fmt::Write;
    let trace = TRACE.as_ref()?;
    let count = trace.next.load(Ordering::Relaxed);
    let mut output = String::new();
    let mut written = 0;
    for (time, row) in trace.rows.iter().take(count).filter_map(OnceLock::get) {
        let _ = writeln!(output, "preview_trace us={time} {row}");
        written += 1;
    }
    let _ = writeln!(output, "preview_trace dropped={}", count - written);
    Some(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_arbitrary_ids_and_bounds_recording() {
        assert_eq!(id("loupe-7"), "loupe-7");
        assert_eq!(id("grid-/private/file"), "other");
        assert_eq!(id("folder.jpg"), "other");
        let trace = Trace::default();
        trace.record("first".into());
        trace.next.store(LIMIT, Ordering::Relaxed);
        trace.record("later".into());
        assert_eq!(trace.rows[0].get().unwrap().1, "first");
        assert_eq!(trace.next.load(Ordering::Relaxed), LIMIT + 1);
    }
}
