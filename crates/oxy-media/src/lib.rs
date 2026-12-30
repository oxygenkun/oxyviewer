pub mod control;
pub mod drag_image;
pub mod metadata;
pub mod source;
pub mod types;

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
compile_error!("oxy-media supports only Windows, macOS, and Linux");

mod analysis_input;
mod backends;
#[cfg(feature = "bench-tools")]
pub mod benchmark;
mod cache;
mod candidates;
pub use candidates::preview_aspect_matches;
mod decode_control;
mod delivery;
mod error;
mod formats;
mod request;
pub use request::MediaRequest;
mod heif_service;
mod media_source;
mod pipeline;
mod policy;
mod presentation;
mod preview_pixels;
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub use preview_pixels::embedded_heif_base;
pub use preview_pixels::{
    JpegFitStage, LargeJpeg, NativePixels, PackedPreview, copy_bgra_frame, full_artifact_pixels,
    full_artifact_source, full_pixels, full_pixels_cancellable, into_bgra_frame, preview_pixels,
    preview_pixels_cancellable, selected_preview_pixels, tile_pixels, zoom_artifact_source,
};
mod media_input;
mod publication;
mod raw_support;
pub use media_input::MediaReadScope;

pub use analysis_input::{
    AnalysisInput, AnalysisInputService, AnalysisRequirement, prepare_analysis_input,
};
pub use raw_support::{raw_decoder_status, raw_retry_revision, request_raw_retry};

pub use cache::{
    ArtifactLease, ArtifactLocation, ArtifactPresentation, ArtifactRequirement, CacheColorState,
    CacheHit, CacheLookup, CachePublication, CacheRequest, CacheUsage, ColorRequirement,
    DetailRequirement, DiskMediaCache, ImageOrigin, MEDIA_CACHE_POLICY_REVISION, MediaArtifact,
    MediaCache, MemoryMediaCache, OrientationRequirement, OrientationState, PendingArtifact,
    PendingStagedArtifact, PixelDimensions, PresentationRequirement, Satisfaction, SharpeningState,
    SourceRevision, VariantIdentity, satisfies,
};
pub use decode_control::{DecodeBudgetStats, DecodePoolStats, decode_budget_stats};
pub use error::MediaError;
pub use formats::is_hsp;
pub use heif_service::{
    HeifDecodeService, HeifStoreUsage, HeifTile, HeifTileAccess, HeifTileData, HeifTilePublication,
};
pub use media_source::{DisplayDimensions, EncodedDimensions, ImageDimensions, dimensions};
pub use pipeline::dispatcher::{
    AppPreview, preview, preview_for_app, preview_for_app_upgrade, preview_for_app_with_completion,
};
pub use pipeline::heif::artifact::{cached_heif_full_for_display, full_uses_artifact};
pub use pipeline::jpeg::jpeg_interim_base;
pub use pipeline::system::TiffFull;
pub use policy::preview_policy_revision;
pub use publication::{
    ArtifactPublisher, FileReadOutcome, PersistenceCompletion, PersistenceFailure,
    PersistenceStatus, ProducedArtifact, ProducedPayload, PublishedArtifact, ResourceDescriptor,
    ResourceHandle, ResourceLeaseEvent, ResourcePayload, ResourceReadLease, ResourceRegistry,
    ResourceRegistryLimits, ResourceRegistryStats, resource_memory_budget,
    shared_resource_registry,
};

/// Resolves the Sony HIF test fixture, which is archived outside git (see
/// `tests/fixtures/README.md`). `OXY_HIF_FIXTURE` overrides the default
/// `tests/fixtures/DSC00449.HIF` location. Returns `None` when the file is
/// absent so fixture-dependent tests can skip instead of failing.
#[cfg(test)]
pub(crate) fn sony_hif_fixture() -> Option<std::path::PathBuf> {
    let path = std::env::var_os("OXY_HIF_FIXTURE").map_or_else(
        || {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/DSC00449.HIF")
        },
        std::path::PathBuf::from,
    );
    path.is_file().then_some(path)
}

#[cfg(test)]
mod tests;

pub use pipeline::input::{MediaPixels, MediaService};

pub mod video;
