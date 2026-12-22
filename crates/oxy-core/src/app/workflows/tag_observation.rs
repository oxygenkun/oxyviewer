//! Atomically publish source observations and their authorized sidecar reconciliation.
use crate::{
    browse::{repo, types::AssetSummary},
    resources::embedded_metadata::{self, EmbeddedMetadata},
    storage::{Connection, StoreError},
    tags::{
        TagError,
        observations::{self, ObservationOutcome, SidecarInput, Source},
    },
};
use std::path::Path;

#[expect(
    clippy::too_many_arguments,
    reason = "the commit receives independent source, XMP and lifetime checks"
)]
pub(crate) fn commit(
    connection: &mut Connection,
    asset: &AssetSummary,
    source: &Source,
    roots_revision: u64,
    embedded: Option<&EmbeddedMetadata>,
    xmp: Option<SidecarInput<'_>>,
    mut outcome: ObservationOutcome,
    cancelled: impl Fn() -> bool,
) -> Result<ObservationOutcome, TagError> {
    let transaction = connection.transaction().map_err(StoreError::from)?;
    let roots = crate::library::repo::list_roots(&transaction)?;
    let (before, current_roots) = repo::tag_revisions(&transaction).map_err(StoreError::from)?;
    if cancelled()
        || current_roots != roots_revision
        || !roots.iter().any(|root| {
            asset.path.starts_with(Path::new(root))
                && source.canonical_path.starts_with(Path::new(root))
        })
        || crate::files::repo::retired_migration_path(
            &transaction,
            std::slice::from_ref(&asset.path),
        )?
    {
        return Ok(ObservationOutcome::default());
    }
    if let Some(embedded) = embedded {
        observations::store_embedded(&transaction, asset, source, &embedded.editable)?;
        // The browse trigger ignores repeated reads and empty keyword sets.
        outcome.assignments_changed = repo::tag_revisions(&transaction)
            .map_err(StoreError::from)?
            .0
            != before;
        embedded_metadata::store(&transaction, &asset.path, source.revision(), embedded)?;
    }
    if let Some(xmp) = xmp
        && crate::tags::repo::xmp_state(&transaction, &asset.path.to_string_lossy())?
            == xmp.previous
        && let Some(result) = crate::tags::reconcile_sidecar(
            &transaction,
            &asset.path,
            &xmp.values.keywords,
            &xmp.values.hierarchical_keywords,
            xmp.present,
        )?
    {
        observations::store_sidecar(&transaction, asset, xmp.version).map_err(StoreError::from)?;
        outcome.assignments_changed |= result.changed;
        outcome.mirror_pending = result.mirror_pending;
    }
    if cancelled() {
        return Ok(ObservationOutcome::default());
    }
    transaction.commit().map_err(StoreError::from)?;
    Ok(outcome)
}
