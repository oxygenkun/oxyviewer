//! Source identity, restoration of live descriptors, and ordered publication.
//! Snapshot map entries before filesystem or SQLite work. Reconcile against
//! the current revision when returning to the map.
use super::RenderQueue;
use crate::resources::types::{ImageProjection, ResourceLoadStatus};
use oxy_media::types::{
    AssetKind, MediaResourceDescriptor, MediaSatisfaction, PreviewResult, RenderLevel,
};
use sha2::{Digest, Sha256};
use std::path::PathBuf;

const PROJECTION_SOURCE_REVISION_VERSION: &str = "projection-source-v1";

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct ProjectionSourceRevision {
    pub(super) path: PathBuf,
    pub(super) media_revision: oxy_media::SourceRevision,
    pub(super) preview_dir: PathBuf,
    pub(super) kind: AssetKind,
    pub(super) level: RenderLevel,
    token: String,
}

impl ProjectionSourceRevision {
    pub(super) fn diagnostic_volume(&self) -> Option<u64> {
        self.media_revision.diagnostic_volume()
    }

    pub(super) fn observe(
        path: &std::path::Path,
        preview_dir: &std::path::Path,
        kind: AssetKind,
        level: RenderLevel,
    ) -> Result<Self, String> {
        let media_revision =
            oxy_media::SourceRevision::observe(path).map_err(|error| error.to_string())?;
        let policy_revision = oxy_media::preview_policy_revision(kind, level);
        let mut hasher = Sha256::new();
        hasher.update(PROJECTION_SOURCE_REVISION_VERSION.as_bytes());
        if kind == AssetKind::Raw && level == RenderLevel::Full {
            hasher.update(
                oxy_media::raw_retry_revision(&media_revision.revision_id)
                    .unwrap_or_default()
                    .to_le_bytes(),
            );
        }
        update_revision_component(&mut hasher, media_revision.revision_id.as_bytes());
        update_revision_component(&mut hasher, preview_dir.to_string_lossy().as_bytes());
        update_revision_component(&mut hasher, policy_revision.as_bytes());
        let token = format!(
            "{PROJECTION_SOURCE_REVISION_VERSION}:{}",
            hex::encode(hasher.finalize())
        );
        Ok(Self {
            path: path.to_owned(),
            media_revision,
            preview_dir: preview_dir.to_owned(),
            kind,
            level,
            token,
        })
    }

    pub(super) fn token(&self) -> &str {
        &self.token
    }

    /// A queued path can name a different file by the time a decoder opens
    /// it. Check the returned pixels' identity without reopening the path.
    pub(super) fn validate_preview(
        &self,
        preview: oxy_media::AppPreview,
    ) -> Result<oxy_media::AppPreview, oxy_media::MediaError> {
        if preview
            .result
            .image_facts
            .as_ref()
            .is_none_or(|facts| facts.source.revision_id != self.media_revision.revision_id)
        {
            oxy_media::shared_resource_registry()
                .release_unpublished_preview(self.kind, &preview.result);
            return Err(oxy_media::MediaError::StaleSourceRevision);
        }
        Ok(preview)
    }
}

fn update_revision_component(hasher: &mut Sha256, value: &[u8]) {
    hasher.update((value.len() as u64).to_le_bytes());
    hasher.update(value);
}

pub(super) struct ProjectionUpdate {
    pub(super) source_revision: ProjectionSourceRevision,
    pub(super) valid_at: u64,
    pub(super) status: ResourceLoadStatus,
    pub(super) result: Option<PreviewResult>,
    pub(super) error: Option<String>,
}

impl RenderQueue {
    /// The memory map and durable projection must both pass the same live
    /// resource and satisfaction checks before admission can skip the queue.
    pub(super) fn cached_projection(
        &self,
        key: &(PathBuf, RenderLevel),
        source: &ProjectionSourceRevision,
    ) -> Result<Option<ImageProjection>, String> {
        let restore = |cached| {
            let restored = self.restore_cached_projection(cached, source)?;
            Ok::<_, String>(
                (restored.source_revision == source.token()
                    && projection_is_terminal(&restored)
                    && restored.result.as_ref().is_some_and(preview_result_is_live))
                .then_some(restored),
            )
        };
        let memory = self
            .projections
            .read()
            .expect("image projection lock poisoned")
            .get(key)
            .filter(|projection| projection.source_revision == source.token())
            .cloned();
        if let Some(cached) = memory
            && let Some(live) = restore(cached)?
        {
            return Ok(Some(live));
        }
        match self
            .persistent
            .image_projection(&source.path, source.level, source.token())
            .map_err(|error| error.to_string())?
        {
            Some(cached) => {
                // SQLite may have blocked. Do not re-register an old result
                // against a replacement that arrived during the lookup.
                if ProjectionSourceRevision::observe(
                    &source.path,
                    &source.preview_dir,
                    source.kind,
                    source.level,
                )? != *source
                {
                    return Err("image source changed during projection lookup".into());
                }
                restore(cached)
            }
            None => Ok(None),
        }
    }

    /// A presentation-ready HEIF full result belongs to this display request.
    /// Do not store a Display variant in the generic (path, level) projections:
    /// those requests still require unsharpened pixels for other consumers.
    pub(super) fn cached_heif_full_projection(
        &self,
        path: &std::path::Path,
        preview_dir: &std::path::Path,
        display_sharpening: bool,
    ) -> Result<Option<ImageProjection>, String> {
        let revision = ProjectionSourceRevision::observe(
            path,
            preview_dir,
            AssetKind::Heif,
            RenderLevel::Full,
        )?;
        let Some(result) =
            oxy_media::cached_heif_full_for_display(path, preview_dir, display_sharpening)
                .map_err(|error| error.to_string())?
        else {
            return Ok(None);
        };
        let observed = oxy_media::SourceRevision::observe(path).map_err(|error| error.to_string());
        if observed.as_ref().ok() != Some(&revision.media_revision) {
            if let Some(resource) = &result.resource {
                oxy_media::shared_resource_registry().release(&resource.resource_id);
            }
            return Err("HEIF source changed during display cache lookup".into());
        }
        let sequence = self
            .persistent
            .next_resource_revision()
            .map_err(|error| error.to_string())?;
        Ok(Some(ImageProjection {
            path: path.to_owned(),
            source_revision: format!("{}:heif-display:{display_sharpening}", revision.token()),
            state_revision: sequence,
            valid_at: sequence,
            status: ResourceLoadStatus::Ready,
            level: RenderLevel::Full,
            result: Some(result),
            error: None,
        }))
    }

    fn restore_cached_projection(
        &self,
        cached: ImageProjection,
        source: &ProjectionSourceRevision,
    ) -> Result<ImageProjection, String> {
        let key = (cached.path.clone(), cached.level);
        // Source and artifact validation can involve filesystem I/O. Keep it
        // outside the global projection lock, then fence its publication.
        let cached = self
            .projections
            .read()
            .expect("image projection lock poisoned")
            .get(&key)
            .filter(|current| current.state_revision >= cached.state_revision)
            .cloned()
            .unwrap_or(cached);
        let old_resource = cached
            .result
            .as_ref()
            .and_then(|result| result.resource.clone());
        let mut restored = restore_projection_resource(cached, source)?;
        let new_resource = restored
            .result
            .as_ref()
            .and_then(|result| result.resource.clone());
        if new_resource != old_resource {
            // Descriptor replacement is an observable projection change. Use
            // the existing authoritative sequence, preserving validAt fences.
            restored = self
                .persistent
                .accept_image_projection(restored)
                .map_err(|error| error.to_string())?;
        }
        let mut projections = self
            .projections
            .write()
            .expect("image projection lock poisoned");
        if let Some(current) = projections.get(&key)
            && current.state_revision >= restored.state_revision
        {
            restored = current.clone();
        }
        projections.insert(key, restored.clone());
        drop(projections);
        // Only a newly registered replacement belongs to this lookup. A
        // retained address can still be in use after a concurrent update.
        if new_resource != old_resource
            && let Some(resource) = new_resource
            && restored
                .result
                .as_ref()
                .and_then(|result| result.resource.as_ref())
                != Some(&resource)
        {
            oxy_media::shared_resource_registry().release(&resource.resource_id);
        }
        Ok(restored)
    }

    pub(super) fn transition(&self, update: ProjectionUpdate) -> Result<ImageProjection, String> {
        self.transition_checked(update, None)
    }

    pub(super) fn transition_checked(
        &self,
        update: ProjectionUpdate,
        cancellation: Option<&crate::jobs::CancellationToken>,
    ) -> Result<ImageProjection, String> {
        let ProjectionUpdate {
            source_revision,
            valid_at,
            status,
            result,
            error,
        } = update;
        let source_revision_token = source_revision.token().to_owned();
        let key = (source_revision.path.clone(), source_revision.level);
        let projections = self
            .projections
            .read()
            .expect("image projection lock poisoned");
        if let Some(current) = projections
            .get(&key)
            .filter(|current| current.valid_at > valid_at)
        {
            return Ok(current.clone());
        }
        let retained_result = result.or_else(|| {
            projections
                .get(&key)
                .filter(|current| current.source_revision == source_revision_token)
                .and_then(|current| current.result.clone())
        });
        drop(projections);
        let projection = ImageProjection {
            path: source_revision.path,
            source_revision: source_revision_token,
            state_revision: 0,
            valid_at,
            status,
            level: source_revision.level,
            result: retained_result,
            error,
        };
        let projection = self
            .persistent
            .accept_image_projection(projection)
            .map_err(|error| error.to_string())?;
        let mut projections = self
            .projections
            .write()
            .expect("image projection lock poisoned");
        // SQLite stores no live descriptor. A cancellation during the write
        // can still prevent this ID from reaching the map or any subscriber.
        if cancellation.is_some_and(crate::jobs::CancellationToken::is_cancelled) {
            return Err("preview request cancelled".to_owned());
        }
        if let Some(current) = projections.get(&key)
            && current.state_revision >= projection.state_revision
        {
            return Ok(current.clone());
        }
        projections.insert(key, projection.clone());
        Ok(projection)
    }

    pub(super) fn transition_interim_upgrade_error(
        &self,
        source_revision: &ProjectionSourceRevision,
        valid_at: u64,
        error: String,
    ) -> Result<ImageProjection, String> {
        self.transition(ProjectionUpdate {
            source_revision: source_revision.clone(),
            valid_at,
            status: ResourceLoadStatus::Error,
            result: None,
            error: Some(error),
        })
    }
}

fn projection_is_terminal(projection: &ImageProjection) -> bool {
    projection.status == ResourceLoadStatus::Ready
        && projection.result.as_ref().is_some_and(|result| {
            projection.level == RenderLevel::Thumbnail
                || result.satisfaction != Some(MediaSatisfaction::Interim)
        })
}

fn restore_projection_resource(
    mut projection: ImageProjection,
    expected_revision: &ProjectionSourceRevision,
) -> Result<ImageProjection, String> {
    if projection.path != expected_revision.path
        || projection.level != expected_revision.level
        || projection.source_revision != expected_revision.token()
    {
        return Err("image projection no longer matches the selected source".into());
    }
    if projection.level == RenderLevel::Thumbnail
        && projection.result.as_ref().is_some_and(|result| {
            if result.width > 512 || result.height > 512 {
                return true;
            }
            let resource = result.resource.as_ref().and_then(|descriptor| {
                oxy_media::shared_resource_registry().resolve(&descriptor.resource_id)
            });
            let length = match resource.as_ref().map(|resource| &resource.payload) {
                Some(oxy_media::ResourcePayload::Encoded(bytes)) => Some(bytes.len() as u64),
                Some(oxy_media::ResourcePayload::File(path)) => {
                    std::fs::metadata(path).ok().map(|metadata| metadata.len())
                }
                None => std::fs::metadata(&result.path)
                    .ok()
                    .map(|metadata| metadata.len()),
            };
            length.is_some_and(|length| length > 2 * 1024 * 1024)
        })
    {
        // Even a same-policy persisted projection must satisfy delivery bounds.
        // Dropping the descriptor causes normal admission to produce a small image.
        projection.result = None;
        return Ok(projection);
    }
    // A speculative Full lookup cannot deliver an interim result. Preview
    // restoration still provides a displayable base while detail loads.
    let pending_full =
        projection.level == RenderLevel::Full && !projection_is_terminal(&projection);
    let Some(result) = projection.result.as_mut() else {
        return Ok(projection);
    };
    if result.image_facts.as_ref().is_none_or(|facts| {
        !facts.is_consistent()
            || facts.display_dimensions.0.width != result.width
            || facts.display_dimensions.0.height != result.height
            || facts.source.revision_id != expected_revision.media_revision.revision_id
    }) {
        projection.result = None;
        return Ok(projection);
    }
    if pending_full {
        // Loading and joined requests can replay an existing viewer's
        // descriptor, but probing it must not extend that viewer's lease.
        if result.resource.as_ref().is_some_and(|resource| {
            !oxy_media::shared_resource_registry().has_ui_lease(&resource.resource_id)
        }) {
            result.resource = None;
        }
        return Ok(projection);
    }
    if result.resource.as_ref().is_some_and(|resource| {
        oxy_media::shared_resource_registry().refresh_publication_grace(&resource.resource_id)
    }) {
        return Ok(projection);
    }
    result.resource = None;
    if !result.path.is_file() {
        return Ok(projection);
    }
    let Some(facts) = result.image_facts.as_ref() else {
        return Ok(projection);
    };
    let origin = facts.source.origin;
    let disk_cache = oxy_media::DiskMediaCache::new(&expected_revision.preview_dir, 256)
        .map_err(|error| error.to_string())?;
    let lease = if result.path.starts_with(disk_cache.root()) {
        let Some(lease) = disk_cache
            .validate_and_lease_path(&result.path, &expected_revision.media_revision, facts)
            .map_err(|error| error.to_string())?
        else {
            return Ok(projection);
        };
        Some(lease)
    } else {
        None
    };
    if lease.is_some() {
        // This request restored a validated disk artifact, not the decoder
        // invocation whose historical timings may be stored in the projection.
        result.diagnostics = Some(oxy_media::types::PreviewDiagnostics {
            backend: Some("cached artifact".into()),
            ..Default::default()
        });
    }
    let handle = oxy_media::shared_resource_registry()
        .register_file_with_lease(
            &result.path,
            media_type_for(&result.path),
            oxy_media::PixelDimensions {
                width: result.width,
                height: result.height,
            },
            origin,
            lease,
        )
        .map_err(|error| error.to_string())?;
    result.resource = Some(MediaResourceDescriptor {
        resource_id: handle.descriptor.resource_id,
        url: handle.descriptor.url,
        media_type: handle.descriptor.media_type,
    });
    Ok(projection)
}

fn media_type_for(path: &std::path::Path) -> &'static str {
    match path
        .extension()
        .and_then(std::ffi::OsStr::to_str)
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => "image/png",
        "webp" => "image/webp",
        _ => "image/jpeg",
    }
}

fn preview_result_is_live(result: &PreviewResult) -> bool {
    result.resource.as_ref().is_some_and(|resource| {
        oxy_media::shared_resource_registry().contains(&resource.resource_id)
    })
}

#[cfg(test)]
mod tests {
    use super::super::{ResourceProjections, tests::thumbnail_queue};
    use super::*;
    use oxy_media::types::{MediaPersistence, PreviewKind};
    use std::sync::Arc;

    fn full_png(
        dir: &std::path::Path,
        token: &crate::jobs::CancellationToken,
    ) -> (ProjectionSourceRevision, PreviewResult) {
        let path = dir.join("photo.png");
        image::RgbImage::new(8, 4).save(&path).unwrap();
        let source = ProjectionSourceRevision::observe(
            &path,
            &dir.join("cache"),
            AssetKind::Png,
            RenderLevel::Full,
        )
        .unwrap();
        let result = oxy_media::preview_for_app(
            &path,
            &source.preview_dir,
            source.level,
            oxy_media::types::PreviewPriority::Loupe,
            source.kind,
            token,
        )
        .unwrap();
        (source, result)
    }

    #[test]
    fn cancellation_at_publication_keeps_only_restorable_facts() {
        let dir = tempfile::tempdir().unwrap();
        let queue = thumbnail_queue(dir.path());
        let token = crate::jobs::CancellationToken::default();
        let (source, result) = full_png(dir.path(), &token);
        let id = result.resource.as_ref().unwrap().resource_id.clone();
        let key = (source.path.clone(), source.level);
        token.cancel();
        assert!(
            queue
                .transition_checked(
                    ProjectionUpdate {
                        source_revision: source.clone(),
                        valid_at: 1,
                        status: ResourceLoadStatus::Ready,
                        result: Some(result.clone()),
                        error: None,
                    },
                    Some(&token)
                )
                .is_err()
        );
        assert!(!queue.projections.read().unwrap().contains_key(&key));
        let registry = oxy_media::shared_resource_registry();
        registry.release_unpublished_preview(AssetKind::Png, &result);
        let restored = queue.cached_projection(&key, &source).unwrap().unwrap();
        let fresh = restored.result.unwrap().resource.unwrap().resource_id;
        assert_ne!(id, fresh);
        registry.release(&fresh);
    }

    #[test]
    fn interim_full_cache_miss_preserves_other_leases_without_republishing() {
        let dir = tempfile::tempdir().unwrap();
        let queue = thumbnail_queue(dir.path());
        let (source, mut result) = full_png(dir.path(), &crate::jobs::CancellationToken::default());
        let key = (source.path.clone(), source.level);
        let id = result.resource.as_ref().unwrap().resource_id.clone();
        result.satisfaction = Some(MediaSatisfaction::Interim);
        queue
            .transition(ProjectionUpdate {
                source_revision: source.clone(),
                valid_at: 1,
                status: ResourceLoadStatus::Ready,
                result: Some(result),
                error: None,
            })
            .unwrap();
        let registry = oxy_media::shared_resource_registry();
        let retained_id = || {
            queue.projections.read().unwrap()[&key]
                .result
                .as_ref()
                .and_then(|result| result.resource.as_ref())
                .map(|resource| resource.resource_id.clone())
        };

        // An existing viewer can still be showing this interim.
        assert!(registry.renew(&id));
        assert!(queue.cached_projection(&key, &source).unwrap().is_none());
        assert!(registry.has_ui_lease(&id));
        assert_eq!(retained_id().as_ref(), Some(&id));

        // A native pin keeps the address alive. The miss must neither
        // renew it nor expose the released address in a loading replay.
        let read = registry.resolve(&id).unwrap();
        registry.release(&id);
        assert!(queue.cached_projection(&key, &source).unwrap().is_none());
        assert!(!registry.has_ui_lease(&id));
        assert_eq!(retained_id(), None);
        drop(read);

        let retained = queue.projections.write().unwrap().remove(&key).unwrap();

        // A restart-safe interim must not acquire a new descriptor either.
        assert!(queue.cached_projection(&key, &source).unwrap().is_none());
        let stored = queue
            .persistent
            .image_projection(&source.path, source.level, source.token())
            .unwrap()
            .unwrap();
        assert_eq!(stored.state_revision, retained.state_revision);
    }

    #[test]
    fn interim_projection_is_displayable_but_not_terminal() {
        let projection = ImageProjection {
            path: PathBuf::from("image.HIF"),
            source_revision: "source".into(),
            state_revision: 1,
            valid_at: 1,
            status: ResourceLoadStatus::Ready,
            level: RenderLevel::Preview,
            result: Some(PreviewResult {
                image_facts: None,
                geometry: None,
                path: PathBuf::new(),
                width: 160,
                height: 120,
                kind: PreviewKind::Embedded,
                render_level: RenderLevel::Preview,
                resource: None,
                satisfaction: Some(MediaSatisfaction::Interim),
                persistence: Some(MediaPersistence::Pending),
                diagnostics: None,
            }),
            error: None,
        };
        assert!(!projection_is_terminal(&projection));
        let mut thumbnail = projection.clone();
        thumbnail.level = RenderLevel::Thumbnail;
        thumbnail.result.as_mut().unwrap().render_level = RenderLevel::Thumbnail;
        assert!(projection_is_terminal(&thumbnail));
        let mut satisfied = projection;
        satisfied.result.as_mut().unwrap().satisfaction = Some(MediaSatisfaction::Satisfied);
        assert!(projection_is_terminal(&satisfied));
    }

    #[test]
    fn failed_interim_upgrade_publishes_a_terminal_error_and_retains_display_result() {
        let state = tempfile::tempdir().unwrap();
        let queue = thumbnail_queue(state.path());
        let path = state.path().join("image.HIF");
        std::fs::write(&path, b"source").unwrap();
        let source_revision = ProjectionSourceRevision::observe(
            &path,
            &state.path().join("previews"),
            AssetKind::Heif,
            RenderLevel::Preview,
        )
        .unwrap();
        let interim = PreviewResult {
            image_facts: None,
            geometry: None,
            path: state.path().join("interim.jpg"),
            width: 160,
            height: 120,
            kind: PreviewKind::Embedded,
            render_level: RenderLevel::Preview,
            resource: None,
            satisfaction: Some(MediaSatisfaction::Interim),
            persistence: Some(MediaPersistence::Pending),
            diagnostics: None,
        };
        queue
            .transition(ProjectionUpdate {
                source_revision: source_revision.clone(),
                valid_at: 1,
                status: ResourceLoadStatus::Ready,
                result: Some(interim.clone()),
                error: None,
            })
            .unwrap();

        let terminal = queue
            .transition_interim_upgrade_error(&source_revision, 1, "decoder failed".into())
            .unwrap();

        assert_eq!(terminal.status, ResourceLoadStatus::Error);
        assert_eq!(terminal.error.as_deref(), Some("decoder failed"));
        assert_eq!(terminal.result, Some(interim));
    }

    #[test]
    fn restored_managed_projection_reports_this_cache_hit_not_historical_decode() {
        use oxy_media::MediaCache;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("source.arw");
        std::fs::write(&path, b"source").unwrap();
        let source = oxy_media::SourceRevision::observe(&path).unwrap();
        let cache = oxy_media::DiskMediaCache::new(directory.path(), 8).unwrap();
        let png: &[u8] = &[
            137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1,
            8, 2, 0, 0, 0, 144, 119, 83, 222, 0, 0, 0, 12, 73, 68, 65, 84, 120, 156, 99, 248, 207,
            192, 0, 0, 3, 1, 1, 0, 201, 254, 146, 239, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96,
            130,
        ];
        let publication = cache
            .publish(oxy_media::PendingArtifact {
                source_revision: source,
                variant: oxy_media::VariantIdentity {
                    presentation: oxy_media::ArtifactPresentation {
                        geometry: None,
                        orientation: oxy_media::OrientationState::Applied,
                        color: oxy_media::CacheColorState::EmbeddedOrUnknown,
                        sharpening: oxy_media::SharpeningState::None,
                    },
                    policy_revision: oxy_media::MEDIA_CACHE_POLICY_REVISION,
                    target: "test".into(),
                },
                facts: serde_json::from_value(serde_json::json!({
                    "exifOrientation": 1,
                    "source": {
                        "exifOrientation": 1, "revisionId": "", "candidateId": "test-preview",
                        "origin": "embeddedPreview", "encodedDimensions": {"width": 1, "height": 1},
                        "displayDimensions": {"width": 1, "height": 1}
                    },
                    "encodedDimensions": {"width": 1, "height": 1},
                    "displayDimensions": {"width": 1, "height": 1},
                    "detail": {"referenceDimensions": {"width": 1, "height": 1},
                        "region": {"x": 0, "y": 0, "width": 1, "height": 1}, "sampledDimensions": {"width": 1, "height": 1}, "sampling": "native"},
                    "processing": [], "byteIntegrity": "unverified"
                })).unwrap(),
                media_type: "image/png".into(),
                extension: "png".into(),
                bytes: Arc::from(png),
                cache_generation: cache.generation().unwrap(),
            })
            .unwrap();
        let oxy_media::ArtifactLocation::Managed(managed_path) = publication.artifact.location
        else {
            panic!("expected managed artifact");
        };
        let source_revision = ProjectionSourceRevision::observe(
            &path,
            directory.path(),
            AssetKind::Raw,
            RenderLevel::Preview,
        )
        .unwrap();
        let projection = ImageProjection {
            path,
            source_revision: source_revision.token().to_owned(),
            state_revision: 1,
            valid_at: 1,
            status: ResourceLoadStatus::Ready,
            level: RenderLevel::Preview,
            result: Some(PreviewResult {
                image_facts: Some(publication.artifact.facts),
                geometry: None,
                path: managed_path,
                width: 1,
                height: 1,
                kind: PreviewKind::Embedded,
                render_level: RenderLevel::Preview,
                resource: None,
                satisfaction: Some(MediaSatisfaction::Interim),
                persistence: Some(MediaPersistence::Persisted),
                diagnostics: Some(oxy_media::types::PreviewDiagnostics {
                    backend: Some("old decoder".into()),
                    decode_ms: Some(3000),
                    ..Default::default()
                }),
            }),
            error: None,
        };
        let restored = restore_projection_resource(projection, &source_revision).unwrap();
        let result = restored.result.unwrap();
        let resource = result.resource.unwrap();
        oxy_media::shared_resource_registry().release(&resource.resource_id);
        assert_eq!(resource.media_type, "image/png");
        let diagnostics = result.diagnostics.unwrap();
        assert_eq!(diagnostics.backend.as_deref(), Some("cached artifact"));
        assert_eq!(diagnostics.decode_ms, None);
    }

    #[test]
    fn restored_projection_registers_a_new_process_resource() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("original.jpg");
        std::fs::write(&path, b"original bytes").unwrap();
        let source_revision = ProjectionSourceRevision::observe(
            &path,
            directory.path(),
            AssetKind::Jpeg,
            RenderLevel::Thumbnail,
        )
        .unwrap();
        let projection = ImageProjection {
            path: path.clone(),
            source_revision: source_revision.token().to_owned(),
            state_revision: 1,
            valid_at: 1,
            status: ResourceLoadStatus::Ready,
            level: RenderLevel::Thumbnail,
            result: Some(PreviewResult {
                image_facts: Some(oxy_media::types::ArtifactFacts {
                    exif_orientation: 1,
                    source: oxy_media::types::SourceImage {
                        exif_orientation: 1,
                        revision_id: source_revision.media_revision.revision_id.clone(),
                        candidate_id: "primary".into(),
                        origin: oxy_media::types::ImageOrigin::PrimaryImage,
                        encoded_dimensions: Some(oxy_media::types::EncodedDimensions(
                            (8, 4).into(),
                        )),
                        display_dimensions: oxy_media::types::DisplayDimensions((8, 4).into()),
                    },
                    encoded_dimensions: oxy_media::types::EncodedDimensions((8, 4).into()),
                    display_dimensions: oxy_media::types::DisplayDimensions((8, 4).into()),
                    detail: oxy_media::types::DetailCoverage {
                        reference_dimensions: oxy_media::types::DisplayDimensions((8, 4).into()),
                        region: oxy_media::types::PreviewContentRect {
                            x: 0,
                            y: 0,
                            width: 8,
                            height: 4,
                        },
                        sampled_dimensions: oxy_media::types::DisplayDimensions((8, 4).into()),
                        sampling: oxy_media::types::Sampling::Native,
                    },
                    processing: Vec::new(),
                    byte_integrity: oxy_media::types::ByteIntegrity::SourceFile,
                }),
                geometry: None,
                path,
                width: 8,
                height: 4,
                kind: PreviewKind::Original,
                render_level: RenderLevel::Thumbnail,
                resource: Some(MediaResourceDescriptor {
                    resource_id: "resource-from-old-process".into(),
                    url: "oxy-media://localhost/resource/resource-from-old-process".into(),
                    media_type: "image/jpeg".into(),
                }),
                satisfaction: Some(MediaSatisfaction::Satisfied),
                persistence: Some(MediaPersistence::NotApplicable),
                diagnostics: None,
            }),
            error: None,
        };
        let queue = thumbnail_queue(directory.path());
        let accepted = ResourceProjections::new(queue.library.store())
            .accept_image_projection(projection)
            .unwrap();
        let mut oversized = accepted.clone();
        oversized.result.as_mut().unwrap().width = 7008;
        assert!(
            restore_projection_resource(oversized, &source_revision)
                .unwrap()
                .result
                .is_none()
        );
        let restored = queue
            .restore_cached_projection(accepted.clone(), &source_revision)
            .unwrap();
        assert!(restored.state_revision > accepted.state_revision);
        let resource = restored.result.as_ref().unwrap().resource.as_ref().unwrap();
        assert_ne!(resource.resource_id, "resource-from-old-process");
        let registry = oxy_media::shared_resource_registry();
        assert!(registry.contains(&resource.resource_id));
        registry.release(&resource.resource_id);
        // A subsequent publication sweeps the released entry, as happens when
        // a virtual row leaves and other images enter the viewport.
        let original = &restored.result.as_ref().unwrap().path;
        let _other = registry
            .register_file(
                original,
                "image/jpeg",
                oxy_media::PixelDimensions {
                    width: 8,
                    height: 4,
                },
                oxy_media::ImageOrigin::PrimaryImage,
            )
            .unwrap();
        assert!(!registry.contains(&resource.resource_id));
        let replacement = queue
            .restore_cached_projection(restored.clone(), &source_revision)
            .unwrap();
        assert!(replacement.state_revision > restored.state_revision);
        assert_ne!(
            replacement.result.as_ref().unwrap().resource,
            restored.result.as_ref().unwrap().resource
        );
        // Replaying an older disk snapshot must preserve this newer descriptor.
        let replay = queue
            .restore_cached_projection(accepted, &source_revision)
            .unwrap();
        assert_eq!(replay.state_revision, replacement.state_revision);
        assert_eq!(
            replay.result.unwrap().resource,
            replacement.result.as_ref().unwrap().resource
        );
        // A descriptor can still be live when a later admission observes
        // a different source under the same path.
        std::fs::write(&source_revision.path, b"new source").unwrap();
        let changed = ProjectionSourceRevision::observe(
            &source_revision.path,
            directory.path(),
            AssetKind::Jpeg,
            RenderLevel::Thumbnail,
        )
        .unwrap();
        assert!(
            queue
                .restore_cached_projection(replacement, &changed)
                .is_err()
        );
    }

    #[test]
    fn projection_accepts_live_resource_but_rejects_missing_resource_and_path() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("original.jpg");
        std::fs::write(&path, b"registered resource").unwrap();
        let registry = oxy_media::shared_resource_registry();
        let handle = registry
            .register_file(
                &path,
                "image/jpeg",
                oxy_media::PixelDimensions {
                    width: 8,
                    height: 4,
                },
                oxy_media::ImageOrigin::PrimaryImage,
            )
            .unwrap();
        let mut result = PreviewResult {
            image_facts: None,
            geometry: None,
            path: directory.path().join("pending.jpg"),
            width: 8,
            height: 4,
            kind: oxy_media::types::PreviewKind::Original,
            render_level: RenderLevel::Thumbnail,
            resource: Some(oxy_media::types::MediaResourceDescriptor {
                resource_id: handle.descriptor.resource_id,
                url: handle.descriptor.url,
                media_type: "image/jpeg".into(),
            }),
            satisfaction: Some(oxy_media::types::MediaSatisfaction::Satisfied),
            persistence: Some(oxy_media::types::MediaPersistence::Pending),
            diagnostics: None,
        };
        assert!(preview_result_is_live(&result));
        registry.release(&result.resource.as_ref().unwrap().resource_id);
        result.resource.as_mut().unwrap().resource_id = "missing-resource".into();
        assert!(!preview_result_is_live(&result));
    }

    #[test]
    fn projection_source_revision_keeps_structured_identity_and_emits_an_opaque_token() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("source.hif");
        std::fs::write(&path, b"source revision").unwrap();
        let media_revision = oxy_media::SourceRevision::observe(&path).unwrap();
        let revision = ProjectionSourceRevision::observe(
            &path,
            std::path::Path::new("cache"),
            AssetKind::Heif,
            RenderLevel::Full,
        )
        .unwrap();
        let same_revision = ProjectionSourceRevision::observe(
            &path,
            std::path::Path::new("cache"),
            AssetKind::Heif,
            RenderLevel::Full,
        )
        .unwrap();
        let other_cache = ProjectionSourceRevision::observe(
            &path,
            std::path::Path::new("other-cache"),
            AssetKind::Heif,
            RenderLevel::Full,
        )
        .unwrap();
        let other_policy = ProjectionSourceRevision::observe(
            &path,
            std::path::Path::new("cache"),
            AssetKind::Heif,
            RenderLevel::Preview,
        )
        .unwrap();
        assert_eq!(revision.media_revision, media_revision);
        assert_eq!(revision.path, path);
        assert_eq!(revision.preview_dir, PathBuf::from("cache"));
        assert_eq!(revision.kind, AssetKind::Heif);
        assert_eq!(revision.level, RenderLevel::Full);
        assert_eq!(
            oxy_media::preview_policy_revision(revision.kind, revision.level),
            oxy_media::preview_policy_revision(AssetKind::Heif, RenderLevel::Full)
        );
        assert_eq!(revision, same_revision);
        assert_ne!(revision.token(), other_cache.token());
        assert_ne!(revision.token(), other_policy.token());
        assert!(revision.token().starts_with("projection-source-v1:"));
        assert!(!revision.token().contains("cache"));
    }
}
