//! HEIF request execution, runtime probes, fallback, and diagnostics.
//! Pure candidate ordering and request policy live in `planner`.
pub(crate) mod artifact;
pub(crate) mod planner;
mod sony_thumbnail;

use crate::MediaError;
use crate::types::{AccelerationKind, HeifBackendKind, HeifCapabilities};
use planner::{
    AttemptDiagnostic, AttemptOutcome, BackendProbe, BackendProbes, Platform, ProbeState,
    plan_backends,
};
pub(crate) use planner::{HeifBackend, HeifBackendPlan, HeifOperation};
use std::path::Path;

pub(crate) fn preview(
    path: &Path,
    cache_dir: &Path,
    level: crate::types::RenderLevel,
    priority: crate::decode_control::DecodePriority,
    allow_interim: bool,
    cancellation: &crate::control::CancellationToken,
) -> Result<crate::types::PreviewResult, MediaError> {
    use crate::types::RenderLevel;
    if level == RenderLevel::Full {
        match artifact::full(path, cache_dir, cancellation) {
            Ok(result) => return Ok(result),
            Err(error) if !heif_full_error_allows_fallback(&error) => return Err(error),
            Err(error) => eprintln!(
                "full-detail HEIF artifact attempt failed for {}: {error}",
                path.display()
            ),
        }
    }
    let plan = planner::HeifPreviewPlan::for_level(level);
    artifact::preview(
        path,
        cache_dir,
        plan.max_size,
        if level == RenderLevel::Full {
            crate::decode_control::DecodePriority::Foreground
        } else {
            priority
        },
        plan.try_fast_jpeg,
        true,
        allow_interim,
        plan.require_native_detail,
        cancellation,
    )
}

fn heif_full_error_allows_fallback(error: &MediaError) -> bool {
    if let MediaError::BackendAttempts { source, .. } = error {
        return heif_full_error_allows_fallback(source);
    }
    !matches!(
        error,
        MediaError::Cancelled
            | MediaError::StaleCacheGeneration
            | MediaError::StaleSourceRevision
            | MediaError::ResourceBudgetExhausted { .. }
    )
}

pub(crate) struct BackendExecution<T> {
    pub(crate) value: T,
    pub(crate) backend: HeifBackend,
    pub(crate) diagnostics: Vec<AttemptDiagnostic>,
}

#[derive(Debug)]
pub(crate) struct BackendExecutionError {
    error: MediaError,
    diagnostics: Vec<AttemptDiagnostic>,
}

impl BackendExecutionError {
    pub(crate) fn into_media_error(self) -> MediaError {
        if matches!(self.error, MediaError::Cancelled) {
            return self.error;
        }
        MediaError::BackendAttempts {
            attempts: format_attempt_diagnostics(&self.diagnostics)
                .unwrap_or_else(|| "no compatible HEIF backend".into()),
            source: Box::new(self.error),
        }
    }
}

// -----------------------------------------------------------------------------
// Plan execution and diagnostics
// -----------------------------------------------------------------------------

pub(crate) fn execute_backend_plan<T>(
    plan: &HeifBackendPlan,
    cancelled: impl FnMut() -> bool,
    execute: impl FnMut(HeifBackend) -> Result<T, MediaError>,
) -> Result<BackendExecution<T>, BackendExecutionError> {
    execute_backend_plan_with_fallback_policy(plan, cancelled, || true, execute)
}

/// A streaming consumer can forbid fallback once pixels have been published.
/// Another backend may have a different tile layout or color presentation.
pub(crate) fn execute_backend_plan_with_fallback_policy<T>(
    plan: &HeifBackendPlan,
    mut cancelled: impl FnMut() -> bool,
    mut allow_fallback: impl FnMut() -> bool,
    mut execute: impl FnMut(HeifBackend) -> Result<T, MediaError>,
) -> Result<BackendExecution<T>, BackendExecutionError> {
    let mut diagnostics = Vec::new();
    let mut planned_diagnostics = plan.diagnostics.iter().peekable();
    let mut last_error = None;
    for (candidate_index, backend) in plan.candidates.iter().enumerate() {
        while planned_diagnostics
            .peek()
            .is_some_and(|planned| planned.before_candidate <= candidate_index)
        {
            diagnostics.push(planned_diagnostics.next().unwrap().diagnostic.clone());
        }
        if cancelled() {
            return Err(BackendExecutionError {
                error: MediaError::Cancelled,
                diagnostics,
            });
        }
        match execute(*backend) {
            Ok(value) => {
                // Native calls are not necessarily preemptible. Reject their
                // late result rather than publishing it or starting cache work.
                if cancelled() {
                    return Err(BackendExecutionError {
                        error: MediaError::Cancelled,
                        diagnostics,
                    });
                }
                return Ok(BackendExecution {
                    value,
                    backend: *backend,
                    diagnostics,
                });
            }
            Err(MediaError::Cancelled) => {
                return Err(BackendExecutionError {
                    error: MediaError::Cancelled,
                    diagnostics,
                });
            }
            Err(error) => {
                diagnostics.push(AttemptDiagnostic {
                    backend: *backend,
                    outcome: classify_error(&error),
                    message: error.to_string(),
                });
                // Cancellation terminates the plan. It must not be interpreted
                // as permission to try a slower compatibility backend.
                if cancelled() {
                    return Err(BackendExecutionError {
                        error: MediaError::Cancelled,
                        diagnostics,
                    });
                }
                if !allow_fallback() {
                    return Err(BackendExecutionError { error, diagnostics });
                }
                last_error = Some(error);
            }
        }
    }
    diagnostics.extend(planned_diagnostics.map(|planned| planned.diagnostic.clone()));
    Err(BackendExecutionError {
        error: last_error.unwrap_or(MediaError::NativeDecoderUnavailable),
        diagnostics,
    })
}

pub(crate) fn format_attempt_diagnostics(diagnostics: &[AttemptDiagnostic]) -> Option<String> {
    (!diagnostics.is_empty()).then(|| {
        diagnostics
            .iter()
            .map(|attempt| {
                format!(
                    "{} {}: {}",
                    attempt.backend.label(),
                    attempt.outcome.label(),
                    attempt.message
                )
            })
            .collect::<Vec<_>>()
            .join("; ")
    })
}

// -----------------------------------------------------------------------------
// Backend planning
// -----------------------------------------------------------------------------

pub(crate) fn probe_backend_plan(path: &Path, operation: HeifOperation) -> HeifBackendPlan {
    plan_backends(
        current_platform(),
        operation,
        production_probes(path, operation),
    )
}

pub(crate) fn capabilities() -> Vec<HeifCapabilities> {
    vec![
        platform_capability(),
        ffmpeg_capability(),
        libheif_capability(),
    ]
}

fn production_probes(path: &Path, operation: HeifOperation) -> BackendProbes {
    let unused_platform =
        || BackendProbe::supported(HeifBackend::Platform(platform_backend_kind()));
    let unused_ffmpeg = || BackendProbe::supported(HeifBackend::Ffmpeg);
    match current_platform() {
        Platform::Macos => {
            let platform = actual_platform_probe(path);
            let ffmpeg = if matches!(platform.state, ProbeState::Supported) {
                unused_ffmpeg()
            } else {
                actual_ffmpeg_probe(path)
            };
            BackendProbes { platform, ffmpeg }
        }
        Platform::Windows => {
            let ffmpeg = actual_ffmpeg_probe(path);
            let platform = if operation != HeifOperation::FullArtifact
                && !matches!(ffmpeg.state, ProbeState::Supported)
            {
                actual_platform_probe(path)
            } else {
                unused_platform()
            };
            BackendProbes { platform, ffmpeg }
        }
        Platform::Linux => BackendProbes {
            platform: unused_platform(),
            ffmpeg: actual_ffmpeg_probe(path),
        },
    }
}

fn actual_ffmpeg_probe(path: &Path) -> BackendProbe {
    // This file probe validates the required ffprobe JSON contract. Keep the
    // generic executable capability commands for explicit capability reporting;
    // running them here adds two process launches to the first selected image.
    // A missing/incompatible decoder still fails through the execution plan.
    support_probe(
        HeifBackend::Ffmpeg,
        crate::backends::ffmpeg_heif::can_decode(path),
    )
}

fn actual_platform_probe(path: &Path) -> BackendProbe {
    let backend = HeifBackend::Platform(platform_backend_kind());
    let capability = platform_capability();
    if capability.available {
        platform_support_probe(backend, path)
    } else {
        BackendProbe {
            backend,
            state: ProbeState::Unavailable(
                capability
                    .detail
                    .unwrap_or_else(|| "platform decoder is unavailable".into()),
            ),
        }
    }
}

fn support_probe(backend: HeifBackend, support: Result<(), MediaError>) -> BackendProbe {
    match support {
        Ok(()) => BackendProbe::supported(backend),
        Err(error) => BackendProbe {
            backend,
            state: ProbeState::Unsupported(error.to_string()),
        },
    }
}

fn platform_support_probe(backend: HeifBackend, path: &Path) -> BackendProbe {
    #[cfg(target_os = "windows")]
    return support_probe(backend, crate::backends::windows_wic::can_decode(path));
    #[cfg(target_os = "macos")]
    return support_probe(backend, crate::backends::apple_image_io::can_decode(path));
    #[cfg(target_os = "linux")]
    {
        let _ = path;
        BackendProbe {
            backend,
            state: ProbeState::Unavailable("native HEIF adapter is not built".into()),
        }
    }
}

const fn current_platform() -> Platform {
    #[cfg(target_os = "windows")]
    {
        Platform::Windows
    }
    #[cfg(target_os = "macos")]
    {
        Platform::Macos
    }
    #[cfg(target_os = "linux")]
    {
        Platform::Linux
    }
}

pub(crate) fn ffmpeg_capability() -> HeifCapabilities {
    match crate::backends::ffmpeg_heif::capability() {
        Ok(()) => HeifCapabilities {
            backend: HeifBackendKind::FfmpegSoftware,
            acceleration: AccelerationKind::Software,
            available: true,
            detail: Some("FFmpeg HEIF tile-grid decoder".into()),
        },
        Err(error) => HeifCapabilities {
            backend: HeifBackendKind::FfmpegSoftware,
            acceleration: AccelerationKind::Software,
            available: false,
            detail: Some(error.to_string()),
        },
    }
}

pub(crate) fn libheif_capability() -> HeifCapabilities {
    HeifCapabilities {
        backend: HeifBackendKind::LibheifSoftware,
        acceleration: AccelerationKind::Software,
        available: true,
        detail: Some("portable compatibility backend".into()),
    }
}

const fn platform_backend_kind() -> HeifBackendKind {
    #[cfg(target_os = "windows")]
    {
        HeifBackendKind::WindowsWic
    }
    #[cfg(target_os = "macos")]
    {
        HeifBackendKind::AppleImageIo
    }
    #[cfg(target_os = "linux")]
    {
        HeifBackendKind::LinuxVaapi
    }
}

pub(crate) fn platform_capability() -> HeifCapabilities {
    #[cfg(target_os = "windows")]
    return match crate::backends::windows_wic::capability() {
        Ok(()) => HeifCapabilities {
            backend: HeifBackendKind::WindowsWic,
            acceleration: AccelerationKind::Unknown,
            available: true,
            detail: Some(
                "Windows WIC HEIF decoder installed; GPU acceleration is not verified".into(),
            ),
        },
        Err(error) => HeifCapabilities {
            backend: HeifBackendKind::WindowsWic,
            acceleration: AccelerationKind::Unknown,
            available: false,
            detail: Some(error.to_string()),
        },
    };
    #[cfg(target_os = "macos")]
    return match crate::backends::apple_image_io::capability() {
        Ok(()) => HeifCapabilities {
            backend: HeifBackendKind::AppleImageIo,
            acceleration: AccelerationKind::Unknown,
            available: true,
            detail: Some(
                "Apple ImageIO native HEIF decoder; hardware use is selected internally and cannot be verified".into(),
            ),
        },
        Err(error) => HeifCapabilities {
            backend: HeifBackendKind::AppleImageIo,
            acceleration: AccelerationKind::Unknown,
            available: false,
            detail: Some(error.to_string()),
        },
    };
    #[cfg(target_os = "linux")]
    {
        HeifCapabilities {
            backend: HeifBackendKind::LinuxVaapi,
            acceleration: AccelerationKind::Hardware,
            available: false,
            detail: Some("native hardware adapter is not available in this build".into()),
        }
    }
}

// -----------------------------------------------------------------------------
// Error classification
// -----------------------------------------------------------------------------

fn classify_error(error: &MediaError) -> AttemptOutcome {
    match error {
        MediaError::NativeDecoderUnavailable
        | MediaError::AnalysisFormatUnavailable
        | MediaError::InsufficientAnalysisDetail { .. } => AttemptOutcome::Unavailable,
        MediaError::Io(_) => AttemptOutcome::Io,
        MediaError::Image(_) => AttemptOutcome::Corrupt,
        MediaError::BackendAttempts { source, .. } => classify_error(source),
        MediaError::Cancelled
        | MediaError::StaleCacheGeneration
        | MediaError::StaleSourceRevision => AttemptOutcome::Cancelled,
        MediaError::NativeDecode { .. }
        | MediaError::LibRaw { .. }
        | MediaError::Heif { .. }
        | MediaError::Color(_)
        | MediaError::CacheManifest(_)
        | MediaError::CacheArtifact(_)
        | MediaError::ResourceBudgetExhausted { .. }
        | MediaError::PreviewGenerationFailed { .. }
        | MediaError::InvalidAnalysisRequirement
        | MediaError::InvalidMediaRequest
        | MediaError::UnqualifiedFrameRepresentation => AttemptOutcome::DecodeFailed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        cell::Cell,
        io,
        path::PathBuf,
        sync::atomic::{AtomicBool, Ordering},
    };

    fn probe(backend: HeifBackend, state: ProbeState) -> BackendProbe {
        BackendProbe { backend, state }
    }

    fn probes(platform_state: ProbeState, ffmpeg_state: ProbeState) -> BackendProbes {
        BackendProbes {
            platform: probe(
                HeifBackend::Platform(HeifBackendKind::AppleImageIo),
                platform_state,
            ),
            ffmpeg: probe(HeifBackend::Ffmpeg, ffmpeg_state),
        }
    }

    #[test]
    fn semantic_levels_preserve_embedded_preview_and_native_full_fallback() {
        use crate::types::RenderLevel;
        for (level, max_size, embedded, native_detail) in [
            (RenderLevel::Thumbnail, 512, true, false),
            (RenderLevel::Preview, 4_096, true, false),
            (RenderLevel::Full, 8_192, false, true),
        ] {
            let plan = planner::HeifPreviewPlan::for_level(level);
            assert_eq!(
                (
                    plan.max_size,
                    plan.try_fast_jpeg,
                    plan.require_native_detail
                ),
                (max_size, embedded, native_detail)
            );
        }
    }

    #[test]
    fn frame_and_loupe_share_platform_order_and_compatibility_fallbacks() {
        for platform in [Platform::Windows, Platform::Macos, Platform::Linux] {
            for ffmpeg_state in [
                ProbeState::Supported,
                ProbeState::Unsupported("not a grid".into()),
            ] {
                let candidates = |operation| {
                    plan_backends(platform, operation, probes(ProbeState::Supported, ffmpeg_state.clone()))
                        .candidates.into_iter()
                        // This is a tile delivery retry, not another decoder preference.
                        .filter(|backend| *backend != HeifBackend::FfmpegRgbaFallback)
                        .collect::<Vec<_>>()
                };
                assert_eq!(
                    candidates(HeifOperation::Preview),
                    candidates(HeifOperation::Session)
                );
            }
        }
    }

    #[test]
    fn selector_preserves_preview_and_session_backend_order() {
        let supported = || ProbeState::Supported;
        let mac_preview = plan_backends(
            Platform::Macos,
            HeifOperation::Preview,
            probes(supported(), supported()),
        );
        assert_eq!(
            mac_preview.candidates,
            [
                HeifBackend::Platform(HeifBackendKind::AppleImageIo),
                HeifBackend::Ffmpeg,
                HeifBackend::Libheif,
            ]
        );
        let mac_session = plan_backends(
            Platform::Macos,
            HeifOperation::Session,
            probes(supported(), supported()),
        );
        assert_eq!(
            mac_session.candidates,
            [
                HeifBackend::Platform(HeifBackendKind::AppleImageIo),
                HeifBackend::Ffmpeg,
                HeifBackend::Libheif,
            ]
        );
        let windows_session = plan_backends(
            Platform::Windows,
            HeifOperation::Session,
            probes(supported(), supported()),
        );
        assert_eq!(
            windows_session.candidates,
            [
                HeifBackend::Ffmpeg,
                HeifBackend::FfmpegRgbaFallback,
                HeifBackend::Libheif,
            ]
        );
        let linux_session = plan_backends(
            Platform::Linux,
            HeifOperation::Session,
            probes(supported(), supported()),
        );
        assert_eq!(
            linux_session.candidates,
            [HeifBackend::Ffmpeg, HeifBackend::Libheif]
        );
        let mac_artifact = plan_backends(
            Platform::Macos,
            HeifOperation::FullArtifact,
            probes(supported(), supported()),
        );
        assert_eq!(
            mac_artifact.candidates,
            [
                HeifBackend::Platform(HeifBackendKind::AppleImageIo),
                HeifBackend::Ffmpeg,
            ]
        );
    }

    #[test]
    fn unavailable_and_unsupported_backends_are_diagnosed() {
        let plan = plan_backends(
            Platform::Macos,
            HeifOperation::Session,
            probes(
                ProbeState::Unavailable("framework missing".into()),
                ProbeState::Unsupported("codec profile".into()),
            ),
        );
        assert_eq!(plan.candidates, [HeifBackend::Libheif]);
        assert_eq!(plan.diagnostics.len(), 2);
        assert_eq!(
            plan.diagnostics[0].diagnostic.outcome,
            AttemptOutcome::Unavailable
        );
        assert_eq!(
            plan.diagnostics[1].diagnostic.outcome,
            AttemptOutcome::Unsupported
        );
    }

    #[test]
    fn unused_later_backend_is_not_reported_as_a_fallback() {
        let plan = plan_backends(
            Platform::Macos,
            HeifOperation::Session,
            probes(
                ProbeState::Supported,
                ProbeState::Unsupported("not a grid".into()),
            ),
        );
        let result = execute_backend_plan(
            &plan,
            || false,
            |backend| {
                assert!(matches!(backend, HeifBackend::Platform(_)));
                Ok(())
            },
        )
        .unwrap();
        assert!(result.diagnostics.is_empty());
    }

    #[test]
    fn executor_records_failures_and_uses_next_backend() {
        let plan = HeifBackendPlan {
            candidates: vec![HeifBackend::Ffmpeg, HeifBackend::Libheif],
            diagnostics: Vec::new(),
        };
        let result = execute_backend_plan(
            &plan,
            || false,
            |backend| match backend {
                HeifBackend::Ffmpeg => Err(MediaError::Io(io::Error::other("read failed"))),
                HeifBackend::Libheif => Ok(42),
                HeifBackend::CachedArtifact
                | HeifBackend::Platform(_)
                | HeifBackend::FfmpegRgbaFallback => unreachable!(),
            },
        )
        .unwrap();
        assert_eq!(result.value, 42);
        assert_eq!(result.backend, HeifBackend::Libheif);
        assert_eq!(result.diagnostics[0].outcome, AttemptOutcome::Io);
    }

    #[test]
    fn streaming_failure_only_allows_fallback_before_any_tile_is_published() {
        let plan = HeifBackendPlan {
            candidates: vec![HeifBackend::Ffmpeg, HeifBackend::Libheif],
            diagnostics: Vec::new(),
        };
        for publish_first in [false, true] {
            let published = std::cell::Cell::new(false);
            let mut attempted = Vec::new();
            let result = execute_backend_plan_with_fallback_policy(
                &plan,
                || false,
                || !published.get(),
                |backend| {
                    attempted.push(backend);
                    if backend == HeifBackend::Ffmpeg {
                        published.set(publish_first);
                        Err(MediaError::Io(io::Error::other("decoder failed")))
                    } else {
                        Ok(42)
                    }
                },
            );
            if publish_first {
                assert_eq!(attempted, [HeifBackend::Ffmpeg]);
                let error = result.err().unwrap();
                assert_eq!(error.diagnostics.len(), 1);
                assert!(
                    error
                        .into_media_error()
                        .to_string()
                        .contains("decoder failed")
                );
            } else {
                assert_eq!(attempted, [HeifBackend::Ffmpeg, HeifBackend::Libheif]);
                assert_eq!(result.unwrap().value, 42);
            }
        }
    }

    #[test]
    fn executor_classifies_corrupt_input_and_preserves_all_attempts_on_failure() {
        let plan = HeifBackendPlan {
            candidates: vec![HeifBackend::Ffmpeg, HeifBackend::Libheif],
            diagnostics: Vec::new(),
        };
        let error = execute_backend_plan::<()>(
            &plan,
            || false,
            |backend| match backend {
                HeifBackend::Ffmpeg => Err(MediaError::Image(image::ImageError::Decoding(
                    image::error::DecodingError::new(
                        image::error::ImageFormatHint::Unknown,
                        "bad payload",
                    ),
                ))),
                HeifBackend::Libheif => Err(MediaError::Heif {
                    path: PathBuf::from("broken.hif"),
                    message: "invalid item".into(),
                }),
                HeifBackend::CachedArtifact
                | HeifBackend::Platform(_)
                | HeifBackend::FfmpegRgbaFallback => unreachable!(),
            },
        )
        .err()
        .unwrap();
        assert_eq!(error.diagnostics.len(), 2);
        assert_eq!(error.diagnostics[0].outcome, AttemptOutcome::Corrupt);
        assert_eq!(error.diagnostics[1].outcome, AttemptOutcome::DecodeFailed);
        assert!(matches!(
            error.into_media_error(),
            MediaError::BackendAttempts { .. }
        ));
    }

    #[test]
    fn cancellation_short_circuits_fallback_and_discards_late_success() {
        assert_eq!(
            classify_error(&MediaError::Cancelled),
            AttemptOutcome::Cancelled
        );
        let plan = HeifBackendPlan {
            candidates: vec![HeifBackend::Ffmpeg, HeifBackend::Libheif],
            diagnostics: Vec::new(),
        };
        let cancelled = AtomicBool::new(false);
        let calls = Cell::new(0);
        let result = execute_backend_plan(
            &plan,
            || cancelled.load(Ordering::Acquire),
            |backend| {
                calls.set(calls.get() + 1);
                cancelled.store(true, Ordering::Release);
                if backend == HeifBackend::Ffmpeg {
                    Err(MediaError::NativeDecode {
                        backend: "FFmpeg",
                        message: "failed".into(),
                    })
                } else {
                    Ok(())
                }
            },
        );
        assert!(matches!(
            result.err().unwrap().into_media_error(),
            MediaError::Cancelled
        ));
        assert_eq!(calls.get(), 1);

        cancelled.store(false, Ordering::Release);
        let result = execute_backend_plan(
            &plan,
            || cancelled.load(Ordering::Acquire),
            |_| {
                cancelled.store(true, Ordering::Release);
                Ok(())
            },
        );
        assert!(matches!(
            result.err().unwrap().into_media_error(),
            MediaError::Cancelled
        ));
    }
    #[test]
    fn heif_full_generation_and_source_fences_never_fallback() {
        assert!(!heif_full_error_allows_fallback(
            &MediaError::StaleCacheGeneration
        ));
        assert!(!heif_full_error_allows_fallback(
            &MediaError::StaleSourceRevision
        ));
        assert!(!heif_full_error_allows_fallback(&MediaError::Cancelled));
        assert!(!heif_full_error_allows_fallback(
            &MediaError::ResourceBudgetExhausted {
                budget: "entry",
                current: 512,
                limit: 512,
                requested: 1,
            }
        ));
        assert!(heif_full_error_allows_fallback(
            &MediaError::NativeDecoderUnavailable
        ));
    }
}
