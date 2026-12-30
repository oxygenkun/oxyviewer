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
    if std::env::var_os("OXY_PREVIEW_TRACE").as_deref() != Some("1".as_ref()) {
        return None;
    }
    let trace = Trace::default();
    // Keep the normal trace budget available to long folder replays.
    if std::env::var_os("OXY_PREVIEW_LEASE_TRACE").as_deref() == Some("1".as_ref())
        && oxy_media::shared_resource_registry().observe_leases(|serial, action| {
            record(|| resource_event(serial, action));
        })
    {
        trace.record("event=lease_begin".into());
    }
    Some(trace)
});

fn resource_event(serial: u64, action: oxy_media::ResourceLeaseEvent) -> String {
    // The bytes may come from a cached file on a different volume. Keep
    // actual reads separate from both producer starts and lease lifetimes.
    match action {
        oxy_media::ResourceLeaseEvent::FileRead {
            volume,
            token,
            mapped,
            bytes,
            elapsed_us,
            outcome,
        } => {
            let outcome = std::fmt::from_fn(|f| match outcome {
                oxy_media::FileReadOutcome::Cancelled { copied_bytes } => {
                    write!(f, "Cancelled copied_bytes={copied_bytes}")
                }
                _ => write!(f, "{outcome:?}"),
            });
            format!(
                "event=file_read serial={serial} token={token} volume={volume:?} mapped={mapped} bytes={bytes} elapsed_us={elapsed_us} outcome={outcome}"
            )
        }
        _ => format!("event=lease serial={serial} action={action:?}"),
    }
}

pub(super) fn serial(result: Option<&oxy_media::types::PreviewResult>) -> Option<u64> {
    oxy_media::ResourceRegistry::diagnostic_serial(&result?.resource.as_ref()?.resource_id)
}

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

pub(in crate::resources) fn enabled() -> bool {
    TRACE.is_some()
}

// A session worker can outlive its last tile, or leave shared protocol
// tiles behind. Only the store knows when its own entries are gone.
pub(crate) fn heif_service() -> oxy_media::HeifDecodeService {
    if !enabled() {
        return oxy_media::HeifDecodeService::default();
    }
    oxy_media::HeifDecodeService::with_store_usage_observer(
        |session, generation, reason, discarded, usage| {
            record(|| {
                format!(
                    "event=heif_store_released session={session} generation={generation} reason={reason} discarded={discarded} peak_tiles={} peak_bytes={} discarded_bytes={} shared_frame_bytes={}",
                    usage.peak_tiles,
                    usage.peak_bytes,
                    usage.unread_bytes,
                    usage.shared_frame_bytes,
                )
            });
        },
    )
}

pub(crate) fn record(line: impl FnOnce() -> String) {
    if let Some(trace) = &*TRACE {
        trace.record(line());
    }
}

// Several errors contain private paths or backend-provided text. Keep only
// the final failure category, even when multiple adapters were attempted.
pub(super) fn media_failure(error: &oxy_media::MediaError) -> &'static str {
    use oxy_media::MediaError;
    match error {
        MediaError::BackendAttempts { source, .. } => media_failure(source),
        MediaError::Cancelled => "cancelled",
        MediaError::StaleCacheGeneration => "stale_cache",
        MediaError::StaleSourceRevision => "stale_source",
        MediaError::ResourceBudgetExhausted { .. } => "budget",
        MediaError::Io(_) => "io",
        MediaError::CacheManifest(_) | MediaError::CacheArtifact(_) => "cache",
        MediaError::NativeDecoderUnavailable => "unavailable",
        MediaError::NativeDecode { .. }
        | MediaError::Heif { .. }
        | MediaError::LibRaw { .. }
        | MediaError::Image(_)
        | MediaError::PreviewGenerationFailed { .. } => "decode",
        MediaError::Color(_) => "color",
        _ => "other",
    }
}

// Capture admission before unlocking. The worker can start before the host
// formats the enqueue row, so row order alone cannot measure queue time.
pub(super) fn queued_us() -> Option<u128> {
    TRACE
        .as_ref()
        .map(|trace| trace.start.elapsed().as_micros())
}

pub(crate) fn session_id(value: &str) -> Option<String> {
    TRACE.as_ref().map(|_| id(value).to_owned())
}

pub(in crate::resources) fn timestamp_us(instant: Option<Instant>) -> Option<u128> {
    Some(
        instant?
            .checked_duration_since(TRACE.as_ref()?.start)?
            .as_micros(),
    )
}

// Use a single cancellation snapshot for both the tail and its start.
pub(super) fn cancellation(token: &CancellationToken) -> String {
    let at = token.cancelled_at();
    let tail = at.map(|instant| instant.elapsed().as_micros());
    let cancelled = timestamp_us(at);
    format!(
        "cancelled={} tail_us={tail:?} cancelled_us={cancelled:?}",
        at.is_some()
    )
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
    // HEIF's base thumbnail prefixes its selected Full request. Keep the
    // prefix in the trace so the two consumers never share an identity.
    let parent = value.strip_prefix("base-").unwrap_or(value);
    if value.len() > 64 {
        return "other";
    }
    let uuid = parent.len() == 36
        && parent.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        });
    let base = value
        .strip_prefix("base-full-")
        .is_some_and(|n| n.parse::<usize>().is_ok());
    let native = ["grid-", "loupe-", "neighbor-", "full-"]
        .iter()
        .any(|prefix| {
            value
                .strip_prefix(prefix)
                .is_some_and(|suffix| suffix.split('-').all(|part| part.parse::<usize>().is_ok()))
        });
    if uuid || base || native {
        value
    } else {
        "other"
    }
}

// Process-wide reservations have no selection or frame timestamp. Write them
// alongside the footer, without consuming the worker event buffer.
fn budget_summary(output: &mut String, snapshot: Option<oxy_media::DecodeBudgetStats>) {
    use std::fmt::Write;
    let Some(snapshot) = snapshot else {
        output.push_str("preview_trace event=decode_budget unavailable=true\n");
        return;
    };
    for (pool, stats) in [
        ("conversion", snapshot.conversion),
        ("pixel_input", snapshot.pixel_input),
    ] {
        let _ = writeln!(
            output,
            "preview_trace event=decode_budget pool={pool} slot_limit={} byte_limit={} active={} active_bytes={} peak_active={} peak_bytes={} active_at_peak_bytes={}",
            stats.slot_limit,
            stats.byte_limit,
            stats.active,
            stats.active_bytes,
            stats.peak_active,
            stats.peak_bytes,
            stats.active_at_peak_bytes,
        );
    }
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
    budget_summary(&mut output, oxy_media::decode_budget_stats());
    let _ = writeln!(output, "preview_trace dropped={}", count - written);
    Some(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_budget_summary_keeps_the_two_peaks_and_unavailable_state_separate() {
        let mut report = String::new();
        budget_summary(&mut report, None);
        assert_eq!(
            report,
            "preview_trace event=decode_budget unavailable=true\n"
        );
        report.clear();
        let conversion = oxy_media::DecodePoolStats {
            slot_limit: 2,
            byte_limit: 100,
            active: 1,
            active_bytes: 3,
            peak_active: 2,
            peak_bytes: 98,
            active_at_peak_bytes: 1,
        };
        budget_summary(
            &mut report,
            Some(oxy_media::DecodeBudgetStats {
                conversion,
                pixel_input: oxy_media::DecodePoolStats {
                    slot_limit: 1,
                    byte_limit: 200,
                    peak_active: 1,
                    peak_bytes: 170,
                    ..conversion
                },
            }),
        );
        assert_eq!(
            report,
            concat!(
                "preview_trace event=decode_budget pool=conversion slot_limit=2 byte_limit=100 active=1 active_bytes=3 peak_active=2 peak_bytes=98 active_at_peak_bytes=1\n",
                "preview_trace event=decode_budget pool=pixel_input slot_limit=1 byte_limit=200 active=1 active_bytes=3 peak_active=1 peak_bytes=170 active_at_peak_bytes=1\n",
            )
        );
    }

    #[test]
    fn file_reads_keep_the_pin_and_volume_separate_from_lease_events() {
        use oxy_media::{FileReadOutcome, ResourceLeaseEvent};
        assert_eq!(
            resource_event(8, ResourceLeaseEvent::Read(2)),
            "event=lease serial=8 action=Read(2)"
        );
        let read = |outcome| ResourceLeaseEvent::FileRead {
            volume: Some(u64::MAX),
            token: 2,
            mapped: true,
            bytes: 123,
            elapsed_us: 54,
            outcome,
        };
        for (outcome, expected) in [
            (FileReadOutcome::Complete, "Complete"),
            (FileReadOutcome::Failed, "Failed"),
            (
                FileReadOutcome::Cancelled { copied_bytes: 42 },
                "Cancelled copied_bytes=42",
            ),
        ] {
            assert_eq!(
                resource_event(8, read(outcome)),
                format!(
                    "event=file_read serial=8 token=2 volume=Some(18446744073709551615) mapped=true bytes=123 elapsed_us=54 outcome={expected}"
                )
            );
        }
    }

    #[test]
    fn media_failures_omit_backend_details_and_distinguish_cancellation() {
        use oxy_media::MediaError;
        let error = MediaError::BackendAttempts {
            attempts: "private attempts".into(),
            source: Box::new(MediaError::Heif {
                path: "private.hif".into(),
                message: "private message".into(),
            }),
        };
        assert_eq!(media_failure(&error), "decode");
        assert_eq!(media_failure(&MediaError::Cancelled), "cancelled");
        assert_eq!(
            media_failure(&MediaError::StaleSourceRevision),
            "stale_source"
        );
    }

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

    #[test]
    fn heif_base_ids_keep_only_recognized_full_request_keys() {
        let web = "base-12345678-1234-4321-abcd-1234567890ab";
        assert_eq!(id(web), web);
        assert_eq!(id(&format!("base-full-{}", "0".repeat(100))), "other");
        assert_eq!(id("base-full-9"), "base-full-9");
        assert_eq!(id("base-full-10"), "base-full-10");
        for invalid in [
            "base-grid-9",
            "base-base-full-9",
            "base-full-2-3",
            "base-full-/private",
        ] {
            assert_eq!(id(invalid), "other");
        }
    }
}
