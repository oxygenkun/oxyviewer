mod embedded;
mod embedded_batch;
mod exiftool_session;
pub mod provider;
mod refresh;
mod service;
mod sidecar;
pub mod types;
use crate::files::sidecar_path;
pub use crate::resources::metadata::SummaryWake;
use crate::resources::types::{MetadataProjection, ResourceLoadStatus};
use oxy_media::types::{AssetKind, CaptureMetadata, EditableMetadata, FocusInfo, PickLabel};
pub use refresh::{EditRefresh, EditRefreshWindow};
use serde_json::Value;
pub use service::MetadataService;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;
use std::{
    collections::HashMap,
    ffi::OsString,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::{
        Arc, RwLock,
        atomic::{AtomicU64, Ordering},
    },
};
use thiserror::Error;

mod burst;
mod text;
pub use burst::*;

#[cfg(test)]
use oxy_media::metadata::xmp::xmp_array_values;
use oxy_media::metadata::xmp::{
    editable_from_sidecar_xml, normalize_color_label, parse_pick_label,
};
pub use oxy_media::metadata::{
    MetadataDocument, MetadataReader, NativeMetadataReader, RawMetadataTag,
};
use oxy_media::metadata::{editable_from_embedded_xmp, heif_summary_xmp};

#[derive(Debug, Error)]
pub enum MetadataError {
    #[error("Video metadata is read-only")]
    VideoReadOnly,
    #[error(transparent)]
    Native(#[from] oxy_media::metadata::MetadataReadError),
    #[error("ExifTool was not found; install it or set OXY_EXIFTOOL_PATH")]
    EmbeddedWorkerUnavailable,
    #[error("invalid rating {0}; expected 0 through 5")]
    InvalidRating(u8),
    #[error("metadata sidecar was not found for {0}")]
    SidecarUnavailable(PathBuf),
    #[error("XMP changed during editing: {0}")]
    SidecarChanged(PathBuf),
    #[error("metadata edit cancelled")]
    EditCancelled,
    #[error("metadata read failed: {0}")]
    Read(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Stable application boundary for metadata providers. All reads stay
/// in-process; the configured ExifTool executable is consulted only for an
/// explicit embedded write or as a batch compatibility fallback.
#[derive(Debug, Clone, Default)]
pub struct MetadataFacade {
    exiftool: Arc<RwLock<Option<PathBuf>>>,
    sidecar_locks: Option<Arc<PathBuf>>,
    summary_cache: Arc<RwLock<HashMap<PathBuf, CachedSummaryMetadata>>>,
    next_observation: Arc<AtomicU64>,
    next_state_revision: Arc<AtomicU64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CachedSummaryMetadata {
    fingerprint: SummaryMetadataFingerprint,
    valid_at: u64,
    state_revision: u64,
    rating: Option<u8>,
    color_label: Option<String>,
    pick_label: Option<PickLabel>,
    status: ResourceLoadStatus,
    error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SummaryMetadataFingerprint {
    source_modified_at_ms: u64,
    source_size_bytes: u64,
    sidecar_modified_at_ns: Option<u128>,
    sidecar_size_bytes: Option<u64>,
    source_identity: Option<u64>,
    metadata_digest: Option<u64>,
}

#[derive(Debug, Clone)]
pub(crate) struct SummaryMetadataSource {
    pub(crate) fingerprint: SummaryMetadataFingerprint,
    xmp: Option<Arc<SummaryXmp>>,
    pub(crate) original: Option<oxy_media::source::FileObservation>,
}

#[derive(Debug)]
enum SummaryXmp {
    Sidecar(std::io::Result<SidecarSnapshot>),
    Embedded(String),
}

#[derive(Debug)]
pub(crate) struct SidecarSnapshot {
    bytes: Vec<u8>,
    pub(crate) revision: String,
}

impl SidecarSnapshot {
    pub(crate) fn text(&self) -> Result<&str, MetadataError> {
        std::str::from_utf8(&self.bytes)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error).into())
    }

    fn read(path: &Path) -> std::io::Result<Self> {
        let (mut file, observed) = oxy_media::source::open_observed(path)?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(Self {
            bytes,
            revision: observed.revision_id(),
        })
    }
}

impl SummaryMetadataSource {
    pub(crate) fn xmp_capacity(&self) -> usize {
        match self.xmp.as_deref() {
            Some(SummaryXmp::Sidecar(Ok(snapshot))) => snapshot.bytes.capacity(),
            Some(SummaryXmp::Embedded(packet)) => packet.capacity(),
            Some(SummaryXmp::Sidecar(Err(_))) | None => 0,
        }
    }

    pub(crate) fn sidecar(&self) -> Option<&SidecarSnapshot> {
        match self.xmp.as_deref() {
            Some(SummaryXmp::Sidecar(Ok(snapshot))) => Some(snapshot),
            _ => None,
        }
    }

    pub(crate) fn current(&self, path: &Path) -> bool {
        if self.original.as_ref().is_some_and(|original| {
            oxy_media::source::observe_media_file(path).as_ref().ok() != Some(original)
        }) {
            return false;
        }
        if let Some(snapshot) = self.sidecar() {
            return oxy_media::source::observe_media_file(&sidecar_path(path))
                .is_ok_and(|current| current.revision_id() == snapshot.revision);
        }
        self.fingerprint.sidecar_size_bytes.is_some() || !sidecar_path(path).is_file()
    }

    pub(crate) fn with_sidecar(
        &self,
        native: Result<MetadataDocument, MetadataError>,
    ) -> Result<MetadataDocument, MetadataError> {
        let Some(SummaryXmp::Sidecar(snapshot)) = self.xmp.as_deref() else {
            return native;
        };
        apply_sidecar(native, sidecar_text(snapshot)?)
    }

    pub(crate) fn sidecar_editable(&self) -> Result<Option<EditableMetadata>, MetadataError> {
        match self.xmp.as_deref() {
            Some(SummaryXmp::Sidecar(bytes)) => parse_summary_sidecar(bytes).map(Some),
            _ => Ok(None),
        }
    }
}

fn apply_sidecar(
    native: Result<MetadataDocument, MetadataError>,
    xml: &str,
) -> Result<MetadataDocument, MetadataError> {
    let mut document = native.unwrap_or_else(|error| MetadataDocument {
        diagnostics: vec![format!("failed to read embedded metadata: {error}")],
        ..MetadataDocument::default()
    });
    document.apply_sidecar(xml)?;
    Ok(document)
}

fn sidecar_text(snapshot: &std::io::Result<SidecarSnapshot>) -> Result<&str, MetadataError> {
    let snapshot = snapshot
        .as_ref()
        .map_err(|error| std::io::Error::new(error.kind(), error.to_string()))?;
    snapshot.text()
}

fn parse_summary_sidecar(
    snapshot: &std::io::Result<SidecarSnapshot>,
) -> Result<EditableMetadata, MetadataError> {
    Ok(editable_from_sidecar_xml(sidecar_text(snapshot)?))
}

/// Read lease bound to the source identity and logical time observed when the
/// request entered the coordinator, rather than when its worker completes.
#[derive(Debug, Clone)]
pub struct MetadataObservation {
    asset: crate::browse::types::AssetSummary,
    pub(crate) source: SummaryMetadataSource,
    valid_at: u64,
}

impl MetadataObservation {
    pub(crate) fn from_source(
        asset: &crate::browse::types::AssetSummary,
        source: SummaryMetadataSource,
        valid_at: u64,
    ) -> Self {
        Self {
            asset: asset.clone(),
            source,
            valid_at,
        }
    }
}

impl MetadataFacade {
    pub fn new(exiftool: Option<PathBuf>) -> Self {
        Self {
            exiftool: Arc::new(RwLock::new(exiftool)),
            sidecar_locks: None,
            summary_cache: Arc::new(RwLock::new(HashMap::new())),
            next_observation: Arc::new(AtomicU64::new(1)),
            next_state_revision: Arc::new(AtomicU64::new(1)),
        }
    }

    pub fn set_exiftool(&self, executable: Option<PathBuf>) {
        *self
            .exiftool
            .write()
            .expect("metadata provider lock poisoned") = executable;
    }

    pub fn exiftool(&self) -> Option<PathBuf> {
        self.exiftool
            .read()
            .expect("metadata provider lock poisoned")
            .clone()
    }

    pub fn read_metadata(
        &self,
        path: &Path,
        kind: AssetKind,
    ) -> Result<EditableMetadata, MetadataError> {
        Ok(self.read_document(path, kind, None)?.editable)
    }

    /// Reads all normalized and raw metadata through one format-neutral parse.
    /// An adjacent sidecar overrides editable markings and corresponding
    /// capture fields; fields absent from its XMP retain their embedded value.
    pub fn read_document(
        &self,
        path: &Path,
        _kind: AssetKind,
        display_dimensions: Option<(u32, u32)>,
    ) -> Result<MetadataDocument, MetadataError> {
        if oxy_media::video::is_video_candidate(path) {
            return Err(MetadataError::VideoReadOnly);
        }
        let native = NativeMetadataReader
            .read(path, display_dimensions)
            .map_err(Into::into);
        let sidecar = sidecar_path(path);
        if sidecar.is_file() {
            apply_sidecar(native, &fs::read_to_string(sidecar)?)
        } else {
            native
        }
    }

    /// Reads a document and publishes its editable projection into the same
    /// versioned state used by grid enrichment and metadata filtering.
    pub fn read_document_for_asset(
        &self,
        asset: &crate::browse::types::AssetSummary,
        display_dimensions: Option<(u32, u32)>,
    ) -> Result<(MetadataDocument, MetadataProjection), MetadataError> {
        let observation = self.observe_asset(asset);
        self.read_document_observation(&observation, display_dimensions)
    }

    pub fn observe_asset(&self, asset: &crate::browse::types::AssetSummary) -> MetadataObservation {
        self.observe_asset_at(asset, self.begin_observation())
    }

    pub fn observe_asset_at(
        &self,
        asset: &crate::browse::types::AssetSummary,
        valid_at: u64,
    ) -> MetadataObservation {
        MetadataObservation::from_source(asset, summary_metadata_source(asset), valid_at)
    }

    pub fn restore_projection(
        &self,
        observation: &MetadataObservation,
        projection: &MetadataProjection,
    ) {
        self.next_state_revision.fetch_max(
            projection.state_revision.saturating_add(1),
            Ordering::Relaxed,
        );
        self.summary_cache
            .write()
            .expect("metadata summary cache lock poisoned")
            .insert(
                observation.asset.path.clone(),
                CachedSummaryMetadata {
                    fingerprint: observation.source.fingerprint,
                    valid_at: projection.valid_at,
                    state_revision: projection.state_revision,
                    rating: projection.rating,
                    color_label: projection.color_label.clone(),
                    pick_label: projection.pick_label,
                    status: projection.status,
                    error: projection.error.clone(),
                },
            );
    }

    pub fn read_document_observation(
        &self,
        observation: &MetadataObservation,
        display_dimensions: Option<(u32, u32)>,
    ) -> Result<(MetadataDocument, MetadataProjection), MetadataError> {
        if observation.asset.kind == AssetKind::Video {
            return Err(MetadataError::VideoReadOnly);
        }
        let native = NativeMetadataReader.read(&observation.asset.path, display_dimensions);
        let document = observation
            .source
            .with_sidecar(native.map_err(Into::into))?;
        let projection = self.project_editable(observation, &document.editable);
        Ok((document, projection))
    }

    pub fn read_summary_observation(
        &self,
        observation: &MetadataObservation,
    ) -> Result<MetadataProjection, MetadataError> {
        self.read_editable_observation(observation, || None)
            .map(|(_, projection)| projection)
    }

    /// Summary markings and keywords need only the adjacent XMP when present.
    /// Keep a slow or unsupported native image read out of this sidecar path.
    pub(crate) fn read_editable_observation(
        &self,
        observation: &MetadataObservation,
        cached_embedded: impl FnOnce() -> Option<EditableMetadata>,
    ) -> Result<(EditableMetadata, MetadataProjection), MetadataError> {
        let asset = &observation.asset;
        let editable = match observation.source.xmp.as_deref() {
            Some(SummaryXmp::Sidecar(bytes)) => parse_summary_sidecar(bytes)?,
            Some(SummaryXmp::Embedded(xml)) => editable_from_embedded_xmp(xml),
            None => match cached_embedded() {
                Some(editable) => editable,
                None => NativeMetadataReader.read(&asset.path, None)?.editable,
            },
        };
        let projection = self.project_editable(observation, &editable);
        Ok((editable, projection))
    }

    pub(crate) fn project_editable(
        &self,
        observation: &MetadataObservation,
        editable: &EditableMetadata,
    ) -> MetadataProjection {
        self.merge_summary_observation(
            &observation.asset,
            observation.source.fingerprint,
            observation.valid_at,
            editable.rating,
            editable.color_label.clone(),
            editable.pick_label,
        )
    }

    pub fn mark_observation_loading(
        &self,
        observation: &MetadataObservation,
    ) -> MetadataProjection {
        self.transition_observation(observation, ResourceLoadStatus::Loading, None)
    }

    pub fn fail_observation(
        &self,
        observation: &MetadataObservation,
        error: String,
    ) -> MetadataProjection {
        self.transition_observation(observation, ResourceLoadStatus::Error, Some(error))
    }

    fn transition_observation(
        &self,
        observation: &MetadataObservation,
        status: ResourceLoadStatus,
        error: Option<String>,
    ) -> MetadataProjection {
        let mut cache = self
            .summary_cache
            .write()
            .expect("metadata summary cache lock poisoned");
        if let Some(current) = cache
            .get(&observation.asset.path)
            .filter(|current| current.valid_at > observation.valid_at)
        {
            return projection_from_cache(&observation.asset, current);
        }
        let (rating, color_label, pick_label) = cache
            .get(&observation.asset.path)
            .filter(|current| current.fingerprint == observation.source.fingerprint)
            .map_or_default(|current| {
                (
                    current.rating,
                    current.color_label.clone(),
                    current.pick_label,
                )
            });
        let state_revision = self.next_state_revision.fetch_add(1, Ordering::Relaxed);
        cache.insert(
            observation.asset.path.clone(),
            CachedSummaryMetadata {
                fingerprint: observation.source.fingerprint,
                valid_at: observation.valid_at,
                state_revision,
                rating,
                color_label,
                pick_label,
                status,
                error,
            },
        );
        projection_from_cache(
            &observation.asset,
            cache
                .get(&observation.asset.path)
                .expect("inserted projection transition"),
        )
    }

    pub fn enrich_summaries(
        &self,
        assets: &mut [crate::browse::types::AssetSummary],
    ) -> Result<(), MetadataError> {
        self.enrich_summaries_with_projections(assets).map(|_| ())
    }

    /// Enriches summaries and returns the accepted authoritative projection
    /// for every asset in input order.
    pub fn enrich_summaries_with_projections(
        &self,
        assets: &mut [crate::browse::types::AssetSummary],
    ) -> Result<Vec<MetadataProjection>, MetadataError> {
        let fingerprints = assets
            .iter()
            .map(summary_metadata_fingerprint)
            .collect::<Vec<_>>();
        let cached = self
            .summary_cache
            .read()
            .expect("metadata summary cache lock poisoned");
        let mut misses = Vec::new();
        let mut projections = vec![None; assets.len()];
        for (index, asset) in assets.iter_mut().enumerate() {
            match cached.get(&asset.path) {
                Some(entry)
                    if entry.fingerprint == fingerprints[index]
                        && entry.status == ResourceLoadStatus::Ready =>
                {
                    asset.rating = entry.rating;
                    asset.color_label.clone_from(&entry.color_label);
                    asset.pick_label = entry.pick_label;
                    projections[index] = Some(projection_from_cache(asset, entry));
                }
                _ => misses.push((index, asset.clone(), self.begin_observation())),
            }
        }
        drop(cached);

        if misses.is_empty() {
            return Ok(projections.into_iter().flatten().collect());
        }

        let executable = self.exiftool();
        let mut uncached_assets = misses
            .iter()
            .map(|(_, asset, _)| asset.clone())
            .collect::<Vec<_>>();
        enrich_summaries_with_exiftool(&mut uncached_assets, executable.as_deref())?;

        for ((index, original, valid_at), enriched) in misses.into_iter().zip(uncached_assets) {
            let projection = self.merge_summary_observation(
                &original,
                fingerprints[index],
                valid_at,
                enriched.rating,
                enriched.color_label,
                enriched.pick_label,
            );
            projections[index] = Some(projection);
            if let Some(current) = self
                .summary_cache
                .read()
                .expect("metadata summary cache lock poisoned")
                .get(&original.path)
                .filter(|entry| entry.fingerprint == fingerprints[index])
            {
                assets[index].rating = current.rating;
                assets[index].color_label.clone_from(&current.color_label);
                assets[index].pick_label = current.pick_label;
            }
        }
        Ok(projections.into_iter().flatten().collect())
    }

    fn begin_observation(&self) -> u64 {
        self.next_observation.fetch_add(1, Ordering::Relaxed)
    }

    fn merge_summary_observation(
        &self,
        asset: &crate::browse::types::AssetSummary,
        fingerprint: SummaryMetadataFingerprint,
        valid_at: u64,
        rating: Option<u8>,
        color_label: Option<String>,
        pick_label: Option<PickLabel>,
    ) -> MetadataProjection {
        let mut cache = self
            .summary_cache
            .write()
            .expect("metadata summary cache lock poisoned");
        if let Some(current) = cache
            .get(&asset.path)
            .filter(|current| current.valid_at > valid_at)
        {
            return projection_from_cache(asset, current);
        }
        let state_revision = self.next_state_revision.fetch_add(1, Ordering::Relaxed);
        cache.insert(
            asset.path.clone(),
            CachedSummaryMetadata {
                fingerprint,
                valid_at,
                state_revision,
                rating,
                color_label,
                pick_label,
                status: ResourceLoadStatus::Ready,
                error: None,
            },
        );
        projection_from_cache(asset, cache.get(&asset.path).expect("inserted projection"))
    }

    pub(crate) fn cached_projection(
        &self,
        asset: &crate::browse::types::AssetSummary,
        fingerprint: SummaryMetadataFingerprint,
    ) -> Option<MetadataProjection> {
        self.summary_cache
            .read()
            .expect("metadata summary cache lock poisoned")
            .get(&asset.path)
            .filter(|entry| entry.fingerprint == fingerprint)
            .map(|entry| projection_from_cache(asset, entry))
    }

    /// Drops cached rating/color/flag projections for one directory. The cache is
    /// shared by grid enrichment and metadata-aware filtering.
    pub fn invalidate_summary_directory(&self, directory: &Path) {
        self.summary_cache
            .write()
            .expect("metadata summary cache lock poisoned")
            .retain(|path, _| path.parent() != Some(directory));
    }

    pub fn patch_metadata(
        &self,
        path: &Path,
        _kind: AssetKind,
        patch: &crate::metadata::types::MetadataPatch,
    ) -> Result<PathBuf, MetadataError> {
        self.edit_sidecar(path, || false)?.patch(patch)
    }

    pub fn sync_metadata_to_embedded(&self, path: &Path) -> Result<PathBuf, MetadataError> {
        self.sync_embedded_file(path, &mut None, &|| false)
            .map_err(|error| error.error)?;
        Ok(path.to_path_buf())
    }

    pub(crate) fn invalidate_summary_path(&self, path: &Path) {
        self.summary_cache
            .write()
            .expect("metadata summary cache lock poisoned")
            .remove(path);
    }

    pub fn exiftool_version(&self) -> Result<String, MetadataError> {
        let executable = self.exiftool();
        probe_exiftool(executable.as_deref())
    }
}

fn summary_metadata_fingerprint(
    asset: &crate::browse::types::AssetSummary,
) -> SummaryMetadataFingerprint {
    summary_metadata_source(asset).fingerprint
}

pub(crate) fn summary_metadata_source(
    asset: &crate::browse::types::AssetSummary,
) -> SummaryMetadataSource {
    let original = oxy_media::source::observe_media_file(&asset.path).ok();
    let sidecar = sidecar_path(&asset.path);
    let sidecar_metadata = (asset.kind != AssetKind::Video)
        .then(|| fs::metadata(&sidecar).ok())
        .flatten();
    let (metadata_digest, xmp) = if sidecar_metadata.as_ref().is_some_and(fs::Metadata::is_file) {
        let snapshot = SidecarSnapshot::read(&sidecar);
        let digest = snapshot
            .as_ref()
            .ok()
            .map(|snapshot| stable_bytes_digest(&snapshot.bytes));
        (digest, Some(SummaryXmp::Sidecar(snapshot)))
    } else if sidecar_metadata.is_none() && has_hif_extension(&asset.path) {
        let (digest, packet) = heif_summary_xmp(&asset.path);
        (digest, packet.map(SummaryXmp::Embedded))
    } else {
        (None, None)
    };
    // Include inode/file identity independently of the XMP digest. A replacement
    // may preserve both file length and modification time.
    let fingerprint = SummaryMetadataFingerprint {
        source_identity: original
            .as_ref()
            .map(|file| stable_bytes_digest(file.revision_id().as_bytes())),
        source_modified_at_ms: asset.modified_at_ms,
        source_size_bytes: asset.size_bytes,
        sidecar_modified_at_ns: sidecar_metadata
            .as_ref()
            .and_then(|metadata| metadata.modified().ok())
            .and_then(|modified| modified.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|duration| duration.as_nanos()),
        sidecar_size_bytes: sidecar_metadata.map(|metadata| metadata.len()),
        metadata_digest,
    };
    SummaryMetadataSource {
        fingerprint,
        xmp: xmp.map(Arc::new),
        original,
    }
}

pub fn metadata_source_revision(asset: &crate::browse::types::AssetSummary) -> String {
    summary_metadata_fingerprint(asset).source_revision()
}

impl SummaryMetadataFingerprint {
    pub(crate) fn source_revision(self) -> String {
        format!(
            "{}:{}:{}:{}:{}:{}",
            self.source_modified_at_ms,
            self.source_size_bytes,
            self.sidecar_modified_at_ns.unwrap_or_default(),
            self.sidecar_size_bytes.unwrap_or_default(),
            self.source_identity.unwrap_or_default(),
            self.metadata_digest.unwrap_or_default()
        )
    }
}

fn stable_bytes_digest(bytes: &[u8]) -> u64 {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(bytes);
    u64::from_be_bytes(
        digest[..8]
            .try_into()
            .expect("SHA-256 prefix is eight bytes"),
    )
}

fn projection_from_cache(
    asset: &crate::browse::types::AssetSummary,
    cached: &CachedSummaryMetadata,
) -> MetadataProjection {
    MetadataProjection {
        path: asset.path.clone(),
        source_revision: cached.fingerprint.source_revision(),
        state_revision: cached.state_revision,
        valid_at: cached.valid_at,
        status: cached.status,
        rating: cached.rating,
        color_label: cached.color_label.clone(),
        pick_label: cached.pick_label,
        error: cached.error.clone(),
    }
}

/// Reads editable metadata from an adjacent XMP sidecar first. Without a
/// sidecar, all supported formats, including RAW, try embedded XMP.
pub fn read_metadata(path: &Path, kind: AssetKind) -> Result<EditableMetadata, MetadataError> {
    read_metadata_with_exiftool(path, kind, None)
}

/// Compatibility entry point retained for callers that previously selected an
/// ExifTool executable. Reads now always use the native unified engine.
pub fn read_metadata_with_exiftool(
    path: &Path,
    kind: AssetKind,
    exiftool: Option<&Path>,
) -> Result<EditableMetadata, MetadataError> {
    let _ = exiftool;
    Ok(MetadataFacade::default()
        .read_document(path, kind, None)?
        .editable)
}

/// Enriches summaries in-place. A single ExifTool process is used per chunk so
/// metadata filtering does not spawn a worker for every JPEG/HEIF file.
pub fn enrich_summaries(
    assets: &mut [crate::browse::types::AssetSummary],
) -> Result<(), MetadataError> {
    enrich_summaries_with_exiftool(assets, None)
}

pub fn enrich_summaries_with_exiftool(
    assets: &mut [crate::browse::types::AssetSummary],
    exiftool: Option<&Path>,
) -> Result<(), MetadataError> {
    let embedded = assets
        .iter()
        .filter(|asset| asset.kind != AssetKind::Video && !sidecar_path(&asset.path).is_file())
        .map(|asset| asset.path.clone())
        .collect::<Vec<_>>();
    let embedded_values = match read_embedded_batch(&embedded, exiftool) {
        Ok(values) => values,
        Err(MetadataError::EmbeddedWorkerUnavailable) => HashMap::new(),
        Err(error) => return Err(error),
    };
    for asset in assets {
        if asset.kind == AssetKind::Video {
            continue;
        }
        let metadata = if sidecar_path(&asset.path).is_file() {
            read_sidecar(&asset.path)?
        } else {
            embedded_values
                .get(&asset.path)
                .cloned()
                .unwrap_or_default()
        };
        asset.rating = metadata.rating;
        asset.color_label = metadata.color_label;
        asset.pick_label = metadata.pick_label;
    }
    Ok(())
}

pub fn patch_metadata(
    path: &Path,
    kind: AssetKind,
    patch: &crate::metadata::types::MetadataPatch,
) -> Result<PathBuf, MetadataError> {
    patch_metadata_to_sidecar(path, kind, patch)
}

pub fn patch_metadata_to_sidecar(
    path: &Path,
    _kind: AssetKind,
    patch: &crate::metadata::types::MetadataPatch,
) -> Result<PathBuf, MetadataError> {
    patch_sidecar(path, patch)
}

fn validate_patch(patch: &crate::metadata::types::MetadataPatch) -> Result<(), MetadataError> {
    if let Some(Some(rating)) = patch.rating
        && rating > 5
    {
        return Err(MetadataError::InvalidRating(rating));
    }
    Ok(())
}

pub(crate) fn read_sidecar(asset_path: &Path) -> Result<EditableMetadata, MetadataError> {
    if oxy_media::video::is_video_candidate(asset_path) {
        return Err(MetadataError::VideoReadOnly);
    }
    let path = sidecar_path(asset_path);
    if !path.is_file() {
        return Ok(EditableMetadata::default());
    }
    let xml = fs::read_to_string(path)?;
    Ok(editable_from_sidecar_xml(&xml))
}

fn read_embedded_batch(
    paths: &[PathBuf],
    exiftool: Option<&Path>,
) -> Result<HashMap<PathBuf, EditableMetadata>, MetadataError> {
    let mut result = HashMap::new();
    for paths in paths.chunks(64) {
        if paths.is_empty() {
            continue;
        }
        let mut exiftool_paths = Vec::with_capacity(paths.len());
        for path in paths {
            match NativeMetadataReader.read(path, None) {
                Ok(document) => {
                    result.insert(path.clone(), document.editable);
                }
                Err(_) => exiftool_paths.push(path),
            }
        }
        if exiftool_paths.is_empty() {
            continue;
        }
        let mut command = exiftool_command(exiftool);
        command.args([
            "-json",
            "-n",
            "-XMP:Rating",
            "-XMP:Label",
            "-XMP-digiKam:PickLabel",
            "-XMP:Title",
            "-XMP:Description",
            "-XMP:Creator",
            "-XMP:Copyright",
            "-XMP:Subject",
            "-XMP-lr:HierarchicalSubject",
        ]);
        command.args(&exiftool_paths);
        let output = exiftool_output(&mut command)?;
        if !output.status.success() {
            return Err(MetadataError::Read(
                String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            ));
        }
        let rows: Vec<Value> = serde_json::from_slice(&output.stdout)
            .map_err(|error| MetadataError::Read(error.to_string()))?;
        for (index, row) in rows.into_iter().enumerate() {
            let Some(source) = row.get("SourceFile").and_then(Value::as_str) else {
                continue;
            };
            let metadata = metadata_from_json(&row);
            result.insert(PathBuf::from(source), metadata.clone());
            // ExifTool renders Windows paths with forward slashes. Keep the
            // original input spelling as an alias so Unicode drive paths and
            // separator normalization cannot make the metadata lookup miss.
            if let Some(path) = exiftool_paths.get(index) {
                result.insert((*path).clone(), metadata);
            }
        }
    }
    Ok(result)
}

fn has_hif_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|value| value.to_str())
        .is_some_and(|value| value.eq_ignore_ascii_case("hif"))
}

fn metadata_from_json(row: &Value) -> EditableMetadata {
    let rating_value = row.get("Rating");
    EditableMetadata {
        rating: rating_value
            .and_then(|value| value.as_u64().or_else(|| value.as_str()?.parse().ok()))
            .and_then(|value| u8::try_from(value).ok()),
        color_label: string_value(row.get("Label")).and_then(normalize_color_label),
        pick_label: string_value(row.get("PickLabel"))
            .as_deref()
            .and_then(parse_pick_label)
            .or_else(|| {
                rating_value
                    .filter(|value| value.as_i64() == Some(-1) || value.as_str() == Some("-1"))
                    .map(|_| PickLabel::Rejected)
            }),
        title: string_value(row.get("Title")),
        description: string_value(row.get("Description")),
        creator: string_value(row.get("Creator")),
        copyright: string_value(row.get("Copyright")),
        keywords: match row.get("Subject") {
            Some(Value::Array(values)) => values
                .iter()
                .filter_map(|value| string_value(Some(value)))
                .collect(),
            value => string_value(value).into_iter().collect(),
        },
        hierarchical_keywords: match row.get("HierarchicalSubject") {
            Some(Value::Array(values)) => values
                .iter()
                .filter_map(|value| string_value(Some(value)))
                .collect(),
            value => string_value(value).into_iter().collect(),
        },
    }
}

fn pick_label_xmp_value(value: PickLabel) -> &'static str {
    match value {
        PickLabel::Rejected => "1",
        PickLabel::Pending => "2",
        PickLabel::Accepted => "3",
    }
}

fn string_value(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(value) if !value.is_empty() => Some(value.clone()),
        Value::Number(value) => Some(value.to_string()),
        Value::Array(values) => values.first().and_then(|value| string_value(Some(value))),
        _ => None,
    }
}

fn embedded_command(
    path: &Path,
    patch: &crate::metadata::types::MetadataPatch,
    exiftool: Option<&Path>,
) -> Result<Command, MetadataError> {
    let mut command = exiftool_command(exiftool);
    command.args(["-overwrite_original", "-P"]);
    let sony_hif = has_hif_extension(path) && oxy_media::metadata::is_sony_hif(path)?;
    if sony_hif {
        // Imaging Edge Viewer expects its HIF rating fields in shorthand XMP
        // and uses lowercase color names plus explicit zero/None sentinels.
        command.args(["-api", "Compact=AllFormat"]);
    }
    add_patch_args(&mut command, patch, sony_hif)?;
    command.arg(path);
    Ok(command)
}

fn add_patch_args(
    command: &mut Command,
    patch: &crate::metadata::types::MetadataPatch,
    sony_hif: bool,
) -> Result<(), MetadataError> {
    if let Some(value) = patch.rating {
        let empty = if sony_hif { "0" } else { "" };
        command.arg(format!(
            "-XMP:Rating={}",
            value.map_or_else(|| empty.to_owned(), |value| value.to_string())
        ));
    }
    if let Some(value) = &patch.color_label {
        let value = if sony_hif {
            match value.as_deref() {
                None => "None",
                Some(value) if value.eq_ignore_ascii_case("red") => "red",
                Some(value) if value.eq_ignore_ascii_case("yellow") => "yellow",
                Some(value) if value.eq_ignore_ascii_case("green") => "green",
                Some(value) if value.eq_ignore_ascii_case("blue") => "blue",
                Some(value) if value.eq_ignore_ascii_case("purple") => "purple",
                Some(value) => value,
            }
        } else {
            value.as_deref().unwrap_or_default()
        };
        command.arg(format!("-XMP:Label={value}"));
    }
    if let Some(value) = patch.pick_label {
        command.arg(format!(
            "-XMP-digiKam:PickLabel={}",
            value.map_or("0", pick_label_xmp_value)
        ));
    }
    if let Some(values) = &patch.keywords {
        add_exiftool_list_args(command, "XMP:Subject", values);
    }
    if let Some(values) = &patch.hierarchical_keywords {
        add_exiftool_list_args(command, "XMP-lr:HierarchicalSubject", values);
    }
    Ok(())
}

fn add_exiftool_list_args(command: &mut Command, name: &str, values: &[String]) {
    if values.is_empty() {
        command.arg(format!("-{name}="));
    } else {
        for value in values {
            command.arg(format!("-{name}={value}"));
        }
    }
}

fn exiftool_command(configured: Option<&Path>) -> Command {
    let executable = configured
        .map(Path::as_os_str)
        .map(OsString::from)
        .or_else(|| std::env::var_os("OXY_EXIFTOOL_PATH"))
        .unwrap_or_else(|| OsString::from("exiftool"));
    let mut command = platform_exiftool_command(executable);
    command.env("LC_ALL", "C").env("LANG", "C");
    command
}

/// Validates the selected provider and returns its version string.
pub fn probe_exiftool(executable: Option<&Path>) -> Result<String, MetadataError> {
    let output = exiftool_output(exiftool_command(executable).arg("-ver"))?;
    if !output.status.success() {
        return Err(MetadataError::Read(
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        ));
    }
    let version = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if version.is_empty() {
        return Err(MetadataError::Read(
            "ExifTool returned an empty version".into(),
        ));
    }
    Ok(version)
}

#[cfg(target_os = "windows")]
fn platform_exiftool_command(executable: OsString) -> Command {
    let mut command = Command::new(executable);
    // The packaged application uses the Windows GUI subsystem, but ExifTool is
    // a console executable. Without this flag Windows briefly creates a console
    // window whenever metadata is read or written.
    command.creation_flags(0x0800_0000);
    command
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn platform_exiftool_command(executable: OsString) -> Command {
    Command::new(executable)
}

fn exiftool_output(command: &mut Command) -> Result<Output, MetadataError> {
    command.output().map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            MetadataError::EmbeddedWorkerUnavailable
        } else {
            MetadataError::Io(error)
        }
    })
}

fn patch_sidecar(
    asset_path: &Path,
    patch: &crate::metadata::types::MetadataPatch,
) -> Result<PathBuf, MetadataError> {
    MetadataFacade::default()
        .edit_sidecar(asset_path, || false)?
        .patch(patch)
}

fn patch_xml(
    mut xml: String,
    patch: &crate::metadata::types::MetadataPatch,
) -> Result<String, MetadataError> {
    if let Some(value) = patch.rating {
        xml = set_xmp_attribute(
            &xml,
            "Rating",
            value.map(|value| value.to_string()).as_deref(),
        )?;
    }
    if let Some(value) = &patch.color_label {
        xml = set_xmp_attribute(&xml, "Label", value.as_deref())?;
    }
    if let Some(value) = patch.pick_label {
        xml = set_prefixed_xmp_attribute(
            &xml,
            "digiKam",
            "http://www.digikam.org/ns/1.0/",
            "PickLabel",
            value.map(pick_label_xmp_value),
        )?;
    }
    for (name, field) in [
        ("title", &patch.title),
        ("description", &patch.description),
        ("creator", &patch.creator),
        ("rights", &patch.copyright),
    ] {
        if let Some(value) = field {
            text::patch(
                &mut xml,
                name,
                &escape_xml(value.as_deref().unwrap_or_default()),
            )?;
        }
    }
    if let Some(values) = &patch.keywords {
        xml = set_xmp_array(
            &xml,
            "dc",
            "http://purl.org/dc/elements/1.1/",
            "subject",
            values,
        )?;
    }
    if let Some(values) = &patch.hierarchical_keywords {
        xml = set_xmp_array(
            &xml,
            "lr",
            "http://ns.adobe.com/lightroom/1.0/",
            "hierarchicalSubject",
            values,
        )?;
    }
    Ok(xml)
}

fn write_sidecar_atomically(
    destination: &Path,
    xml: &str,
    original: Option<&[u8]>,
) -> Result<(), MetadataError> {
    let parent = destination.parent().unwrap_or_else(|| Path::new("."));
    let mut builder = tempfile::Builder::new();
    builder.prefix(".oxyviewer-xmp-").suffix(".tmp");
    #[cfg(unix)]
    builder.permissions(fs::metadata(destination).map_or_else(
        |_| fs::Permissions::from_mode(0o666),
        |metadata| metadata.permissions(),
    ));
    let mut temporary = builder.tempfile_in(parent)?;
    temporary.write_all(xml.as_bytes())?;
    if let Some(original) = original {
        // Catch external writers that do not participate in our lock protocol.
        // Re-check bytes even when the replacement has the same size and mtime.
        if fs::read(destination)? != original {
            return Err(MetadataError::SidecarChanged(destination.to_owned()));
        }
        temporary.persist(destination)
    } else {
        temporary.persist_noclobber(destination)
    }
    .map_err(|error| MetadataError::Io(error.error))?;
    Ok(())
}

fn set_xmp_attribute(xml: &str, name: &str, value: Option<&str>) -> Result<String, MetadataError> {
    set_prefixed_xmp_attribute(xml, "xmp", "http://ns.adobe.com/xap/1.0/", name, value)
}

fn set_prefixed_xmp_attribute(
    xml: &str,
    prefix: &str,
    namespace: &str,
    name: &str,
    value: Option<&str>,
) -> Result<String, MetadataError> {
    let start = xml
        .find("<rdf:Description")
        .ok_or_else(|| MetadataError::Read("XMP has no rdf:Description element".into()))?;
    let end = xml[start..]
        .find('>')
        .map(|offset| start + offset)
        .ok_or_else(|| MetadataError::Read("XMP rdf:Description is not terminated".into()))?;
    let mut opening = xml[start..end].to_owned();
    let needle = format!(" {prefix}:{name}=\"");
    if let Some(attribute_start) = opening.find(&needle) {
        let value_start = attribute_start + needle.len();
        let value_end = opening[value_start..]
            .find('"')
            .map(|offset| value_start + offset)
            .ok_or_else(|| MetadataError::Read(format!("invalid xmp:{name} attribute")))?;
        opening.replace_range(attribute_start..=value_end, "");
        if let Some(value) = value {
            insert_description_attribute(&mut opening, prefix, name, value);
        }
        return Ok(format!("{}{}{}", &xml[..start], opening, &xml[end..]));
    }

    let element_open = format!("<{prefix}:{name}>");
    let element_close = format!("</{prefix}:{name}>");
    if let Some(element_start) = xml.find(&element_open)
        && let Some(relative_end) = xml[element_start + element_open.len()..].find(&element_close)
    {
        let content_start = element_start + element_open.len();
        let element_end = content_start + relative_end + element_close.len();
        let replacement = value
            .map_or_default(|value| format!("{element_open}{}{element_close}", escape_xml(value)));
        return Ok(format!(
            "{}{}{}",
            &xml[..element_start],
            replacement,
            &xml[element_end..]
        ));
    }

    if let Some(value) = value {
        if !xml.contains(&format!("xmlns:{prefix}=\"")) {
            insert_description_attribute(&mut opening, "xmlns", prefix, namespace);
        }
        insert_description_attribute(&mut opening, prefix, name, value);
    }
    Ok(format!("{}{}{}", &xml[..start], opening, &xml[end..]))
}

fn insert_description_attribute(opening: &mut String, prefix: &str, name: &str, value: &str) {
    let self_closing_insertion = opening.trim_end().strip_suffix('/').map(str::len);
    let insertion = self_closing_insertion.unwrap_or(opening.len());
    let trailing_space = if self_closing_insertion.is_some() {
        " "
    } else {
        ""
    };
    let attribute = format!(" {prefix}:{name}=\"{}\"{trailing_space}", escape_xml(value));
    opening.insert_str(insertion, &attribute);
}

fn set_xmp_array(
    xml: &str,
    prefix: &str,
    namespace: &str,
    name: &str,
    values: &[String],
) -> Result<String, MetadataError> {
    let items = values
        .iter()
        .map(|value| format!("<rdf:li>{}</rdf:li>", escape_xml(value)))
        .collect::<String>();
    let property = format!("<{prefix}:{name}><rdf:Bag>{items}</rdf:Bag></{prefix}:{name}>");
    let element_open = format!("<{prefix}:{name}");
    let element_close = format!("</{prefix}:{name}>");
    if let Some(start) = xml.find(&element_open)
        && let Some(relative_end) = xml[start..].find(&element_close)
    {
        let end = start + relative_end + element_close.len();
        return Ok(format!("{}{}{}", &xml[..start], property, &xml[end..]));
    }
    let description_start = xml
        .find("<rdf:Description")
        .ok_or_else(|| MetadataError::Read("XMP has no rdf:Description element".into()))?;
    let description_open_end = xml[description_start..]
        .find('>')
        .map(|offset| description_start + offset)
        .ok_or_else(|| MetadataError::Read("XMP rdf:Description is not terminated".into()))?;
    let mut opening = xml[description_start..description_open_end].to_owned();
    if !opening.contains(&format!("xmlns:{prefix}=\"")) {
        insert_description_attribute(&mut opening, "xmlns", prefix, namespace);
    }
    if opening.trim_end().ends_with('/') {
        let slash = opening
            .rfind('/')
            .expect("self-closing description has slash");
        opening.replace_range(slash.., "");
        return Ok(format!(
            "{}{}>{}</rdf:Description>{}",
            &xml[..description_start],
            opening,
            property,
            &xml[description_open_end + 1..]
        ));
    }
    let description_end = xml[description_open_end..]
        .find("</rdf:Description>")
        .map(|offset| description_open_end + offset)
        .ok_or_else(|| MetadataError::Read("XMP rdf:Description is self-closing".into()))?;
    Ok(format!(
        "{}{}>{}{}{}",
        &xml[..description_start],
        opening,
        &xml[description_open_end + 1..description_end],
        property,
        &xml[description_end..]
    ))
}

/// Reads shooting focus information through the format-neutral native engine.
pub fn read_focus_info(
    path: &Path,
    display_dimensions: Option<(u32, u32)>,
) -> Result<Option<FocusInfo>, MetadataError> {
    Ok(NativeMetadataReader.read(path, display_dimensions)?.focus)
}

/// Reads immutable shooting values and focus data in one in-process,
/// format-neutral parse. This does not depend on the optional ExifTool worker.
pub fn read_capture_details(
    path: &Path,
    display_dimensions: Option<(u32, u32)>,
) -> Result<(CaptureMetadata, Option<FocusInfo>), MetadataError> {
    let document = NativeMetadataReader.read(path, display_dimensions)?;
    Ok((document.capture, document.focus))
}

pub fn write_metadata(
    path: &Path,
    _kind: AssetKind,
    metadata: &EditableMetadata,
) -> Result<PathBuf, MetadataError> {
    write_sidecar(path, metadata)
}

pub fn write_raw_sidecar(
    raw_path: &Path,
    metadata: &EditableMetadata,
) -> Result<PathBuf, MetadataError> {
    write_sidecar(raw_path, metadata)
}

pub fn write_sidecar(
    asset_path: &Path,
    metadata: &EditableMetadata,
) -> Result<PathBuf, MetadataError> {
    MetadataFacade::default()
        .edit_sidecar(asset_path, || false)?
        .write(&serialize_xmp(metadata))
}

fn serialize_xmp(metadata: &EditableMetadata) -> String {
    let keywords = metadata
        .keywords
        .iter()
        .map(|value| format!("<rdf:li>{}</rdf:li>", escape_xml(value)))
        .collect::<Vec<_>>()
        .join("");
    let hierarchical_keywords = metadata
        .hierarchical_keywords
        .iter()
        .map(|value| format!("<rdf:li>{}</rdf:li>", escape_xml(value)))
        .collect::<Vec<_>>()
        .join("");
    format!(
        r#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/">
  <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
    <rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:lr="http://ns.adobe.com/lightroom/1.0/" xmlns:photoshop="http://ns.adobe.com/photoshop/1.0/" xmlns:digiKam="http://www.digikam.org/ns/1.0/" xmp:Rating="{rating}" xmp:Label="{label}" digiKam:PickLabel="{pick_label}" photoshop:Credit="{creator}">
      <dc:title><rdf:Alt><rdf:li xml:lang="x-default">{title}</rdf:li></rdf:Alt></dc:title>
      <dc:description><rdf:Alt><rdf:li xml:lang="x-default">{description}</rdf:li></rdf:Alt></dc:description>
      <dc:rights><rdf:Alt><rdf:li xml:lang="x-default">{copyright}</rdf:li></rdf:Alt></dc:rights>
      <dc:subject><rdf:Bag>{keywords}</rdf:Bag></dc:subject>
      <lr:hierarchicalSubject><rdf:Bag>{hierarchical_keywords}</rdf:Bag></lr:hierarchicalSubject>
    </rdf:Description>
  </rdf:RDF>
</x:xmpmeta>
<?xpacket end="w"?>"#,
        rating = metadata.rating.unwrap_or_default(),
        label = escape_xml(metadata.color_label.as_deref().unwrap_or_default()),
        pick_label = metadata.pick_label.map_or("0", pick_label_xmp_value),
        creator = escape_xml(metadata.creator.as_deref().unwrap_or_default()),
        title = escape_xml(metadata.title.as_deref().unwrap_or_default()),
        description = escape_xml(metadata.description.as_deref().unwrap_or_default()),
        copyright = escape_xml(metadata.copyright.as_deref().unwrap_or_default()),
        hierarchical_keywords = hierarchical_keywords,
    )
}

fn escape_xml(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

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
mod tests {
    #[test]
    fn heif_container_xmp_capture_values_are_overlaid_before_sidecar_values() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("photo.HIF");
        fs::write(&path, br#"....ftypSHIF....application/rdf+xml....<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:Temperature="5600" crs:Tint="8" /></rdf:RDF></x:xmpmeta>"#).unwrap();
        let embedded = NativeMetadataReader.read(&path, None).unwrap();
        assert_eq!(
            embedded.capture.color_temperature.as_deref(),
            Some("5600 K")
        );
        assert_eq!(embedded.capture.tint.as_deref(), Some("8"));

        fs::write(crate::metadata::sidecar_path(&path), r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:Temperature="7000" /></rdf:RDF></x:xmpmeta>"#).unwrap();
        let merged = crate::metadata::MetadataFacade::default()
            .read_document(&path, oxy_media::types::AssetKind::Heif, None)
            .unwrap();
        assert_eq!(merged.capture.color_temperature.as_deref(), Some("7000 K"));
        assert_eq!(merged.capture.tint.as_deref(), Some("8"));
    }
    use super::*;
    use tempfile::tempdir;

    fn minimal_raw_with_xmp(rating: u8, label: &str) -> Vec<u8> {
        let xmp = format!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="{rating}" xmp:Label="{label}" /></rdf:RDF></x:xmpmeta>"#
        );
        let xmp = xmp.as_bytes();
        let xmp_offset = 8 + 2 + 12 + 4;
        let mut bytes = Vec::with_capacity(xmp_offset + xmp.len());
        bytes.extend_from_slice(b"II");
        bytes.extend_from_slice(&42_u16.to_le_bytes());
        bytes.extend_from_slice(&8_u32.to_le_bytes());
        bytes.extend_from_slice(&1_u16.to_le_bytes());
        bytes.extend_from_slice(&0x02bc_u16.to_le_bytes());
        bytes.extend_from_slice(&1_u16.to_le_bytes());
        bytes.extend_from_slice(&(xmp.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&(xmp_offset as u32).to_le_bytes());
        bytes.extend_from_slice(&0_u32.to_le_bytes());
        bytes.extend_from_slice(xmp);
        bytes
    }

    #[test]
    fn facade_switches_the_embedded_provider_without_affecting_its_contract() {
        let facade = MetadataFacade::default();
        assert_eq!(facade.exiftool(), None);
        let configured = PathBuf::from("/managed/exiftool");
        facade.set_exiftool(Some(configured.clone()));
        assert_eq!(facade.exiftool(), Some(configured));
    }

    #[test]
    fn facade_shares_summary_metadata_cache_across_callers() {
        let directory = tempdir().unwrap();
        let raw = directory.path().join("photo.nef");
        fs::write(&raw, b"camera image bytes").unwrap();
        patch_metadata(
            &raw,
            AssetKind::Raw,
            &crate::metadata::types::MetadataPatch {
                rating: Some(Some(5)),
                color_label: Some(Some("Blue".into())),
                ..crate::metadata::types::MetadataPatch::default()
            },
        )
        .unwrap();
        let mut assets = crate::files::scan_directory(
            directory.path(),
            &crate::browse::types::AssetQuery::default(),
            0,
        )
        .unwrap()
        .items;
        let facade = MetadataFacade::default();

        facade.enrich_summaries(&mut assets).unwrap();
        assert_eq!(assets[0].rating, Some(5));
        assert_eq!(assets[0].color_label.as_deref(), Some("Blue"));
        assert_eq!(facade.summary_cache.read().unwrap().len(), 1);

        let shared_caller = facade.clone();
        assets[0].rating = None;
        assets[0].color_label = None;
        shared_caller.enrich_summaries(&mut assets).unwrap();
        assert_eq!(assets[0].rating, Some(5));
        assert_eq!(assets[0].color_label.as_deref(), Some("Blue"));
        assert!(Arc::ptr_eq(
            &facade.summary_cache,
            &shared_caller.summary_cache
        ));

        patch_metadata(
            &raw,
            AssetKind::Raw,
            &crate::metadata::types::MetadataPatch {
                rating: Some(Some(2)),
                color_label: Some(Some("Purple".into())),
                ..crate::metadata::types::MetadataPatch::default()
            },
        )
        .unwrap();
        shared_caller.enrich_summaries(&mut assets).unwrap();
        assert_eq!(assets[0].rating, Some(2));
        assert_eq!(assets[0].color_label.as_deref(), Some("Purple"));

        shared_caller.invalidate_summary_directory(directory.path());
        assert!(facade.summary_cache.read().unwrap().is_empty());
    }

    #[test]
    fn same_size_and_time_raster_replacement_invalidates_selected_details() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("photo.jpg");
        fs::write(&path, b"original").unwrap();
        let asset = crate::files::FsCatalog::default().get_asset(&path).unwrap();
        let old = summary_metadata_source(&asset);
        let replacement = directory.path().join("replacement.jpg");
        fs::write(&replacement, b"replaced").unwrap();
        fs::File::options()
            .write(true)
            .open(&replacement)
            .unwrap()
            .set_modified(fs::metadata(&path).unwrap().modified().unwrap())
            .unwrap();
        fs::rename(replacement, &path).unwrap();
        assert!(!old.current(&path));
        assert_ne!(
            old.fingerprint.source_revision(),
            metadata_source_revision(&asset)
        );
    }

    #[test]
    fn summary_rating_and_revision_use_the_same_sidecar_observation() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("photo.hif");
        fs::write(&path, b"unreadable native metadata").unwrap();
        let sidecar = sidecar_path(&path);
        let old_xml = "<rdf:Description xmp:Rating='3' />";
        fs::write(&sidecar, old_xml).unwrap();
        let asset = crate::files::FsCatalog::default().get_asset(&path).unwrap();
        let facade = MetadataFacade::default();
        let observed = facade.observe_asset(&asset);

        fs::write(&sidecar, "<rdf:Description xmp:Rating='5' />").unwrap();

        let old = facade.read_summary_observation(&observed).unwrap();
        assert_eq!(old.rating, Some(3));
        assert!(!observed.source.current(&path));
        let document = observed
            .source
            .with_sidecar(Ok(MetadataDocument::default()))
            .unwrap();
        assert_eq!(document.editable.rating, Some(3));
        assert!(
            old.source_revision
                .ends_with(&format!(":{}", stable_bytes_digest(old_xml.as_bytes())))
        );
        let fresh = facade
            .read_summary_observation(&facade.observe_asset(&asset))
            .unwrap();
        assert_eq!(fresh.rating, Some(5));
        assert_ne!(fresh.source_revision, old.source_revision);
    }

    #[test]
    fn older_observation_cannot_overwrite_a_newer_projection() {
        let directory = tempdir().unwrap();
        let raw = directory.path().join("photo.nef");
        fs::write(&raw, b"camera image bytes").unwrap();
        let asset = crate::files::scan_directory(
            directory.path(),
            &crate::browse::types::AssetQuery::default(),
            0,
        )
        .unwrap()
        .items
        .remove(0);
        let facade = MetadataFacade::default();
        let old_valid_at = facade.begin_observation();
        let new_valid_at = facade.begin_observation();
        let fingerprint = summary_metadata_fingerprint(&asset);

        let selected = facade.merge_summary_observation(
            &asset,
            fingerprint,
            new_valid_at,
            Some(5),
            Some("Red".into()),
            Some(PickLabel::Accepted),
        );
        let late_background = facade.merge_summary_observation(
            &asset,
            fingerprint,
            old_valid_at,
            Some(1),
            Some("Blue".into()),
            Some(PickLabel::Rejected),
        );

        assert_eq!(late_background.state_revision, selected.state_revision);
        assert_eq!(late_background.rating, Some(5));
        assert_eq!(late_background.pick_label, Some(PickLabel::Accepted));
        assert_eq!(late_background.color_label.as_deref(), Some("Red"));
    }

    #[test]
    fn pending_xmp_counts_the_capacity_of_the_retained_packet() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("photo.jpg");
        image::RgbImage::new(8, 8).save(&path).unwrap();
        let asset = crate::files::FsCatalog::default().get_asset(&path).unwrap();
        let mut source = summary_metadata_source(&asset);
        assert_eq!(source.xmp_capacity(), 0);
        let mut packet = String::with_capacity(4096);
        packet.push_str("<x:xmpmeta/>");
        let capacity = packet.capacity();
        source.xmp = Some(Arc::new(SummaryXmp::Embedded(packet)));
        assert_eq!(source.xmp_capacity(), capacity);
        let mut bytes = Vec::with_capacity(8192);
        bytes.extend_from_slice(b"<x:xmpmeta/>");
        let capacity = bytes.capacity();
        source.xmp = Some(Arc::new(SummaryXmp::Sidecar(Ok(SidecarSnapshot {
            bytes,
            revision: String::new(),
        }))));
        assert_eq!(source.xmp_capacity(), capacity);
    }

    #[test]
    fn hif_source_revision_tracks_embedded_xmp_when_file_stat_is_unchanged() {
        let directory = tempdir().unwrap();
        let hif = directory.path().join("photo.HIF");
        let content = |rating| {
            format!(
                "....ftypSHIF....<x:xmpmeta><rdf:RDF><rdf:Description xmp:Rating='{rating}' /></rdf:RDF></x:xmpmeta>"
            )
        };
        fs::write(&hif, content(1)).unwrap();
        let asset = crate::files::scan_directory(
            directory.path(),
            &crate::browse::types::AssetQuery::default(),
            0,
        )
        .unwrap()
        .items
        .remove(0);
        let first = metadata_source_revision(&asset);

        fs::write(&hif, content(2)).unwrap();
        let second = metadata_source_revision(&asset);

        assert_ne!(first, second);
    }

    #[test]
    fn reads_embedded_raw_rating_and_label_without_a_sidecar() {
        let directory = tempdir().unwrap();
        let raw = directory.path().join("photo.ARW");
        fs::write(&raw, minimal_raw_with_xmp(1, "red")).unwrap();

        let metadata = MetadataFacade::default()
            .read_metadata(&raw, AssetKind::Raw)
            .unwrap();

        assert_eq!(metadata.rating, Some(1));
        assert_eq!(metadata.color_label.as_deref(), Some("Red"));
    }

    #[test]
    fn first_raw_rating_edit_preserves_embedded_color_label_in_the_new_sidecar() {
        let directory = tempdir().unwrap();
        let raw = directory.path().join("photo.ARW");
        fs::write(&raw, minimal_raw_with_xmp(1, "red")).unwrap();

        MetadataFacade::default()
            .patch_metadata(
                &raw,
                AssetKind::Raw,
                &crate::metadata::types::MetadataPatch {
                    rating: Some(Some(2)),
                    ..crate::metadata::types::MetadataPatch::default()
                },
            )
            .unwrap();
        let metadata = MetadataFacade::default()
            .read_metadata(&raw, AssetKind::Raw)
            .unwrap();

        assert_eq!(metadata.rating, Some(2));
        assert_eq!(metadata.color_label.as_deref(), Some("Red"));
    }

    #[test]
    fn enriches_raw_summary_from_embedded_xmp_without_a_sidecar() {
        let directory = tempdir().unwrap();
        let raw = directory.path().join("photo.ARW");
        fs::write(&raw, minimal_raw_with_xmp(1, "red")).unwrap();
        let mut assets = crate::files::scan_directory(
            directory.path(),
            &crate::browse::types::AssetQuery::default(),
            0,
        )
        .unwrap()
        .items;

        MetadataFacade::default()
            .enrich_summaries(&mut assets)
            .unwrap();

        assert_eq!(assets[0].rating, Some(1));
        assert_eq!(assets[0].color_label.as_deref(), Some("Red"));
    }

    #[test]
    #[ignore = "requires OXY_RAW_XMP_FIXTURE to point to a RAW with embedded rating/color"]
    fn reads_external_raw_embedded_xmp_without_a_sidecar() {
        let raw = std::env::var_os("OXY_RAW_XMP_FIXTURE")
            .map(PathBuf::from)
            .expect("OXY_RAW_XMP_FIXTURE is required");
        let metadata = MetadataFacade::default()
            .read_metadata(&raw, AssetKind::Raw)
            .unwrap();

        assert!(metadata.rating.is_some());
        assert!(metadata.color_label.is_some());

        let directory = tempdir().unwrap();
        let copy = directory.path().join("fixture.ARW");
        fs::copy(raw, &copy).unwrap();
        MetadataFacade::default()
            .patch_metadata(
                &copy,
                AssetKind::Raw,
                &crate::metadata::types::MetadataPatch {
                    rating: Some(Some(2)),
                    ..crate::metadata::types::MetadataPatch::default()
                },
            )
            .unwrap();
        let patched = MetadataFacade::default()
            .read_metadata(&copy, AssetKind::Raw)
            .unwrap();
        assert_eq!(patched.rating, Some(2));
        assert_eq!(patched.color_label, metadata.color_label);
    }

    #[test]
    fn hif_edits_create_a_sidecar_without_touching_the_asset() {
        let directory = tempdir().unwrap();
        let hif = directory.path().join("photo.HIF");
        fs::write(&hif, b"camera image bytes").unwrap();

        patch_metadata(
            &hif,
            AssetKind::Heif,
            &crate::metadata::types::MetadataPatch {
                rating: Some(Some(4)),
                color_label: Some(Some("Green".into())),
                ..crate::metadata::types::MetadataPatch::default()
            },
        )
        .unwrap();

        assert_eq!(fs::read(&hif).unwrap(), b"camera image bytes");
        let metadata = read_metadata_with_exiftool(
            &hif,
            AssetKind::Heif,
            Some(Path::new("/missing/exiftool")),
        )
        .unwrap();
        assert_eq!(metadata.rating, Some(4));
        assert_eq!(metadata.color_label.as_deref(), Some("Green"));
    }

    #[test]
    fn embedded_sync_requires_an_existing_sidecar() {
        let directory = tempdir().unwrap();
        let hif = directory.path().join("photo.HIF");
        fs::write(&hif, b"camera image bytes").unwrap();

        let result = MetadataFacade::default().sync_metadata_to_embedded(&hif);
        assert!(matches!(result, Err(MetadataError::SidecarUnavailable(_))));
    }

    #[test]
    fn parses_and_normalizes_hif_rating_and_color_label() {
        let metadata = metadata_from_json(&serde_json::json!({
            "SourceFile": "D:/photos/DSC04979.HIF",
            "Rating": 1,
            "Label": "red",
            "PickLabel": 3
        }));

        assert_eq!(metadata.rating, Some(1));
        assert_eq!(metadata.color_label.as_deref(), Some("Red"));
        assert_eq!(metadata.pick_label, Some(PickLabel::Accepted));
    }

    #[test]
    fn maps_standard_rejected_rating_to_a_rejected_flag() {
        let metadata = metadata_from_json(&serde_json::json!({
            "SourceFile": "photo.jpg",
            "Rating": -1,
            "Label": "Green"
        }));

        assert_eq!(metadata.rating, None);
        assert_eq!(metadata.color_label.as_deref(), Some("Green"));
        assert_eq!(metadata.pick_label, Some(PickLabel::Rejected));
    }

    #[test]
    fn treats_sony_hif_none_label_as_unlabeled() {
        let metadata = metadata_from_json(&serde_json::json!({
            "SourceFile": "D:/photos/DSC04979.HIF",
            "Rating": 1,
            "Label": "None"
        }));

        assert_eq!(metadata.rating, Some(1));
        assert_eq!(metadata.color_label, None);
    }

    #[test]
    fn reads_all_sony_hif_embedded_color_labels_without_exiftool() {
        let directory = tempdir().unwrap();
        for (sony_value, normalized) in [
            ("red", "Red"),
            ("yellow", "Yellow"),
            ("green", "Green"),
            ("blue", "Blue"),
            ("purple", "Purple"),
        ] {
            let hif = directory.path().join(format!("{sony_value}.HIF"));
            let xmp = format!(
                "....ftypSHIF....application/rdf+xml....<x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF><rdf:Description xmp:Rating='3' xmp:Label='{sony_value}'/></rdf:RDF></x:xmpmeta>"
            );
            fs::write(&hif, xmp).unwrap();

            let metadata = read_metadata_with_exiftool(
                &hif,
                AssetKind::Heif,
                Some(Path::new("/missing/exiftool")),
            )
            .unwrap();

            assert_eq!(metadata.rating, Some(3));
            assert_eq!(metadata.color_label.as_deref(), Some(normalized));
        }
    }

    #[test]
    fn reads_sony_hif_embedded_none_as_unlabeled() {
        let directory = tempdir().unwrap();
        let hif = directory.path().join("none.HIF");
        fs::write(
            &hif,
            br#"....ftypSHIF....application/rdf+xml....<x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF><rdf:Description xmp:Rating='3' xmp:Label='None'/></rdf:RDF></x:xmpmeta>"#,
        )
        .unwrap();

        let metadata = read_metadata_with_exiftool(
            &hif,
            AssetKind::Heif,
            Some(Path::new("/missing/exiftool")),
        )
        .unwrap();

        assert_eq!(metadata.color_label, None);
    }

    #[test]
    fn adjacent_xmp_overrides_real_hif_capture_fields_and_retains_missing_fields() {
        let Some(fixture) = sony_hif_fixture() else {
            eprintln!("skipping: Sony HIF fixture unavailable (set OXY_HIF_FIXTURE)");
            return;
        };
        let directory = tempdir().unwrap();
        let hif = directory.path().join("photo.HIF");
        fs::copy(&fixture, &hif).unwrap();
        let facade = MetadataFacade::default();
        let original = facade.read_document(&hif, AssetKind::Heif, None).unwrap();

        write_sidecar(
            &hif,
            &EditableMetadata {
                rating: Some(4),
                ..EditableMetadata::default()
            },
        )
        .unwrap();
        let marking_only = facade.read_document(&hif, AssetKind::Heif, None).unwrap();
        assert_eq!(marking_only.capture, original.capture);
        assert_eq!(marking_only.editable.rating, Some(4));

        let xml = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
          <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
            <rdf:Description xmlns:xmp="http://ns.adobe.com/xap/1.0/"
              xmlns:raw="http://ns.adobe.com/camera-raw-settings/1.0/"
              xmlns:tiff="http://ns.adobe.com/tiff/1.0/"
              xmp:Rating="5" raw:Temperature="6500" tiff:Model="Edited camera">
              <raw:Tint>-12</raw:Tint>
            </rdf:Description>
          </rdf:RDF>
        </x:xmpmeta>"#;
        fs::write(sidecar_path(&hif), xml).unwrap();
        let merged = facade.read_document(&hif, AssetKind::Heif, None).unwrap();
        let mut expected_capture = original.capture;
        expected_capture.color_temperature = Some("6500 K".into());
        expected_capture.tint = Some("-12".into());
        expected_capture.camera_model = Some("Edited camera".into());
        assert_eq!(merged.capture, expected_capture);
        assert_eq!(merged.editable.rating, Some(5));
        assert_eq!(merged.embedded_editable, original.embedded_editable);
        assert_eq!(merged.focus, original.focus);
        assert_eq!(fs::read(&hif).unwrap(), fs::read(&fixture).unwrap());
        assert_eq!(fs::read_to_string(sidecar_path(&hif)).unwrap(), xml);
    }

    #[test]
    fn adjacent_sidecar_overrides_sony_hif_embedded_color_label() {
        let directory = tempdir().unwrap();
        let hif = directory.path().join("photo.HIF");
        fs::write(
            &hif,
            br#"....ftypSHIF....application/rdf+xml....<x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF><rdf:Description xmp:Label='red'><dc:subject><rdf:Bag><rdf:li>embedded-only</rdf:li></rdf:Bag></dc:subject><lr:hierarchicalSubject><rdf:Bag><rdf:li>Camera|Embedded</rdf:li></rdf:Bag></lr:hierarchicalSubject></rdf:Description></rdf:RDF></x:xmpmeta>"#,
        )
        .unwrap();
        write_raw_sidecar(
            &hif,
            &EditableMetadata {
                color_label: Some("Purple".into()),
                keywords: vec!["sidecar".into()],
                ..EditableMetadata::default()
            },
        )
        .unwrap();

        let document = MetadataFacade::default()
            .read_document(&hif, AssetKind::Heif, None)
            .unwrap();

        assert_eq!(document.editable.color_label.as_deref(), Some("Purple"));
        assert_eq!(document.editable.keywords, ["sidecar"]);
        assert_eq!(
            document.embedded_editable.color_label.as_deref(),
            Some("Red")
        );
        assert_eq!(document.embedded_editable.keywords, ["embedded-only"]);
        assert_eq!(
            document.embedded_editable.hierarchical_keywords,
            ["Camera|Embedded"]
        );
    }

    #[test]
    fn reads_repository_hif_embedded_rating_without_exiftool() {
        let Some(hif) = crate::metadata::sony_hif_fixture() else {
            eprintln!("skipping: Sony HIF fixture unavailable (set OXY_HIF_FIXTURE)");
            return;
        };
        let metadata = read_metadata_with_exiftool(
            &hif,
            AssetKind::Heif,
            Some(Path::new("/missing/exiftool")),
        )
        .unwrap();

        assert_eq!(metadata.rating, Some(0));
    }

    #[test]
    #[ignore = "requires OXY_HIF_XMP_FIXTURE to point to a Sony HIF with embedded rating/color"]
    fn reads_external_hif_embedded_xmp_without_exiftool() {
        let hif = PathBuf::from(std::env::var_os("OXY_HIF_XMP_FIXTURE").unwrap());
        let metadata = read_metadata_with_exiftool(
            &hif,
            AssetKind::Heif,
            Some(Path::new("/missing/exiftool")),
        )
        .unwrap();

        assert!(metadata.rating.is_some() || metadata.color_label.is_some());
        eprintln!("{}: {metadata:?}", hif.display());
    }

    #[test]
    fn embedded_hif_writes_require_a_verified_sony_brand_for_imaging_edge() {
        use crate::metadata::types::MetadataPatch;
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("photo.HiF");
        let args = |label: Option<&str>| {
            let patch = MetadataPatch {
                rating: Some(None),
                color_label: Some(label.map(str::to_owned)),
                ..MetadataPatch::default()
            };
            embedded_command(&path, &patch, None)
                .unwrap()
                .get_args()
                .map(std::ffi::OsString::from)
                .collect::<Vec<_>>()
        };
        for (header, sony) in [
            (b"\0\0\0\x10ftypSHIF\0\0\0\0".as_slice(), true),
            (b"\0\0\0\x14ftypheic\0\0\0\0SHIF", true),
            (b"\0\0\0\x14ftypheic\0\0\0\0mif1", false),
            (b"\0\0\0\x10ftypheic\0\0\0\0SHIF", false),
            (b"\0\0\0\x18ftypSHIF\0\0\0\0", false),
        ] {
            fs::write(&path, header).unwrap();
            let clear = args(None);
            assert_eq!(clear.contains(&"Compact=AllFormat".into()), sony);
            let (rating, label, red) = if sony {
                ("-XMP:Rating=0", "-XMP:Label=None", "-XMP:Label=red")
            } else {
                ("-XMP:Rating=", "-XMP:Label=", "-XMP:Label=Red")
            };
            assert!(clear.contains(&rating.into()));
            assert!(clear.contains(&label.into()));
            assert!(args(Some("Red")).contains(&red.into()));
        }
    }

    #[test]
    fn supports_all_ui_color_labels_for_sony_hif() {
        for (ui_value, sony_value) in [
            ("Red", "red"),
            ("Yellow", "yellow"),
            ("Green", "green"),
            ("Blue", "blue"),
            ("Purple", "purple"),
        ] {
            let mut command = Command::new("exiftool");
            add_patch_args(
                &mut command,
                &crate::metadata::types::MetadataPatch {
                    color_label: Some(Some(ui_value.into())),
                    ..crate::metadata::types::MetadataPatch::default()
                },
                true,
            )
            .unwrap();
            let args = command
                .get_args()
                .map(|value| value.to_string_lossy().into_owned())
                .collect::<Vec<_>>();

            assert_eq!(args, [format!("-XMP:Label={sony_value}")]);
        }

        let mut clear_command = Command::new("exiftool");
        add_patch_args(
            &mut clear_command,
            &crate::metadata::types::MetadataPatch {
                color_label: Some(None),
                ..crate::metadata::types::MetadataPatch::default()
            },
            true,
        )
        .unwrap();
        let clear_args = clear_command
            .get_args()
            .map(|value| value.to_string_lossy().into_owned())
            .collect::<Vec<_>>();

        assert_eq!(clear_args, ["-XMP:Label=None"]);
    }

    #[test]
    fn reads_and_orients_repository_sony_hif_focus_metadata() {
        let Some(path) = crate::metadata::sony_hif_fixture() else {
            eprintln!("skipping: Sony HIF fixture unavailable (set OXY_HIF_FIXTURE)");
            return;
        };
        let (capture, focus) = read_capture_details(&path, Some((4_672, 7_008))).unwrap();
        let focus = focus.expect("repository HIF fixture has Sony FocusLocation");

        assert_eq!(focus.coordinate_width, 4_672);
        assert_eq!(focus.coordinate_height, 7_008);
        assert_eq!(focus.regions.len(), 1);
        assert_eq!(focus.regions[0].center_x, 2_327);
        assert_eq!(focus.regions[0].center_y, 1_489);
        assert_eq!(focus.regions[0].width, Some(154));
        assert_eq!(focus.regions[0].height, Some(153));
        assert_eq!(capture.camera_make.as_deref(), Some("SONY"));
        assert!(
            capture
                .aperture
                .as_deref()
                .is_some_and(|value| value.starts_with("f/"))
        );
        assert!(
            capture
                .focal_length
                .as_deref()
                .is_some_and(|value| value.ends_with(" mm"))
        );
        assert!(capture.captured_at.is_some());
    }

    #[test]
    #[ignore = "requires OXY_FOCUS_FIXTURE to point to a Sony image with FocusLocation metadata"]
    fn reads_sony_focus_fixture_from_any_supported_container() {
        let path = std::env::var("OXY_FOCUS_FIXTURE").expect("set OXY_FOCUS_FIXTURE");
        let focus = read_focus_info(Path::new(&path), None)
            .expect("parse metadata")
            .expect("Sony FocusLocation");
        assert!(focus.coordinate_width > 0);
        assert!(focus.coordinate_height > 0);
        assert!(!focus.regions.is_empty());
        println!("{focus:?}");
    }

    #[test]
    fn creates_adobe_style_sidecar_with_escaped_values() {
        let directory = tempdir().unwrap();
        let raw = directory.path().join("photo.nef");
        fs::File::create(&raw).unwrap();
        let metadata = EditableMetadata {
            rating: Some(4),
            title: Some("Light & shadow".into()),
            keywords: vec!["travel".into(), "night".into()],
            ..EditableMetadata::default()
        };

        let sidecar = write_raw_sidecar(&raw, &metadata).unwrap();
        let xml = fs::read_to_string(sidecar).unwrap();
        assert!(xml.contains("xmp:Rating=\"4\""));
        assert!(xml.contains("Light &amp; shadow"));
        assert!(xml.contains("<rdf:li>travel</rdf:li>"));
    }

    #[test]
    fn reads_and_patches_lightroom_hierarchical_subjects_without_losing_keywords() {
        let directory = tempdir().unwrap();
        let raw = directory.path().join("photo.nef");
        fs::File::create(&raw).unwrap();
        write_raw_sidecar(
            &raw,
            &EditableMetadata {
                keywords: vec!["external".into(), "Family".into()],
                hierarchical_keywords: vec!["People|Family".into()],
                ..EditableMetadata::default()
            },
        )
        .unwrap();

        patch_sidecar(
            &raw,
            &crate::metadata::types::MetadataPatch {
                keywords: Some(vec!["external".into(), "Friends".into()]),
                hierarchical_keywords: Some(vec!["People|Friends".into()]),
                ..crate::metadata::types::MetadataPatch::default()
            },
        )
        .unwrap();

        let metadata = read_sidecar(&raw).unwrap();
        assert_eq!(metadata.keywords, ["external", "Friends"]);
        assert_eq!(metadata.hierarchical_keywords, ["People|Friends"]);
        let xml = fs::read_to_string(sidecar_path(&raw)).unwrap();
        assert!(xml.contains("xmlns:lr=\"http://ns.adobe.com/lightroom/1.0/\""));
    }

    #[test]
    fn adds_keyword_arrays_to_a_self_closing_description() {
        let xml = r#"<x:xmpmeta><rdf:RDF><rdf:Description xmlns:xmp="http://ns.adobe.com/xap/1.0/" /></rdf:RDF></x:xmpmeta>"#;
        let xml = set_xmp_array(
            xml,
            "lr",
            "http://ns.adobe.com/lightroom/1.0/",
            "hierarchicalSubject",
            &["Places|Coast".into()],
        )
        .unwrap();
        assert_eq!(
            xmp_array_values(&xml, "lr", "hierarchicalSubject"),
            ["Places|Coast"]
        );
        assert!(xml.contains("</rdf:Description>"));
    }

    #[test]
    fn patches_flag_without_losing_standard_rating_label_or_other_xmp() {
        let directory = tempdir().unwrap();
        let raw = directory.path().join("photo.arw");
        fs::File::create(&raw).unwrap();
        fs::write(
            sidecar_path(&raw),
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmlns:custom="urn:test" xmp:Rating="2" xmp:Label="Red" custom:Keep="yes" /></rdf:RDF></x:xmpmeta>"#,
        )
        .unwrap();

        patch_sidecar(
            &raw,
            &crate::metadata::types::MetadataPatch {
                pick_label: Some(Some(PickLabel::Accepted)),
                ..crate::metadata::types::MetadataPatch::default()
            },
        )
        .unwrap();

        let metadata = read_sidecar(&raw).unwrap();
        assert_eq!(metadata.rating, Some(2));
        assert_eq!(metadata.color_label.as_deref(), Some("Red"));
        assert_eq!(metadata.pick_label, Some(PickLabel::Accepted));
        let xml = fs::read_to_string(sidecar_path(&raw)).unwrap();
        assert!(xml.contains("custom:Keep=\"yes\""));
        assert!(xml.contains("xmp:Rating=\"2\""));
        assert!(xml.contains("xmp:Label=\"Red\""));
        assert!(xml.contains("xmlns:digiKam=\"http://www.digikam.org/ns/1.0/\""));
        assert!(xml.contains("digiKam:PickLabel=\"3\""));
    }

    #[test]
    fn clearing_raw_fields_removes_their_attributes() {
        let directory = tempdir().unwrap();
        let raw = directory.path().join("photo.nef");
        fs::File::create(&raw).unwrap();
        write_raw_sidecar(
            &raw,
            &EditableMetadata {
                rating: Some(3),
                color_label: Some("Yellow".into()),
                pick_label: Some(PickLabel::Rejected),
                ..EditableMetadata::default()
            },
        )
        .unwrap();

        patch_sidecar(
            &raw,
            &crate::metadata::types::MetadataPatch {
                rating: Some(None),
                color_label: Some(None),
                pick_label: Some(None),
                ..crate::metadata::types::MetadataPatch::default()
            },
        )
        .unwrap();

        let metadata = read_sidecar(&raw).unwrap();
        assert_eq!(metadata.rating, None);
        assert_eq!(metadata.color_label, None);
        assert_eq!(metadata.pick_label, None);
    }

    #[test]
    fn patches_element_style_raw_xmp_values() {
        let xml = r#"<rdf:Description xmlns:rdf="urn:rdf" xmlns:xmp="urn:xmp"><xmp:Rating>1</xmp:Rating><xmp:Label>Red</xmp:Label></rdf:Description>"#;
        let xml = set_xmp_attribute(xml, "Rating", Some("4")).unwrap();
        let xml = set_xmp_attribute(&xml, "Label", None).unwrap();

        assert!(xml.contains("<xmp:Rating>4</xmp:Rating>"));
        assert!(!xml.contains("xmp:Label"));
    }

    #[test]
    fn atomically_replaces_sidecar_without_leaving_a_temporary_file() {
        let directory = tempdir().unwrap();
        let destination = directory.path().join("photo.xmp");
        fs::write(&destination, "old XMP").unwrap();

        write_sidecar_atomically(&destination, "new XMP", Some(b"old XMP")).unwrap();

        assert_eq!(fs::read_to_string(&destination).unwrap(), "new XMP");
        let names = fs::read_dir(directory.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<Vec<_>>();
        assert_eq!(names, ["photo.xmp"]);
    }
}
