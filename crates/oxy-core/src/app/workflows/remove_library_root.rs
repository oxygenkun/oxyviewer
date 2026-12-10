use crate::{
    browse::{
        repo,
        snapshots::{BrowseError, BrowseSnapshots},
    },
    library::{self, repo::index},
    storage::{Connection, StoreError},
};
use std::path::{Path, PathBuf};

pub(crate) fn commit(snapshots: &BrowseSnapshots, root: &Path) -> Result<(), BrowseError> {
    snapshots.with_invalidated_root(root, |connection| {
        let tx = connection.transaction()?;
        let path = root.to_string_lossy();
        library::repo::delete_root(&tx, &path)?;
        for remaining in library::repo::list_roots(&tx)?
            .into_iter()
            .map(PathBuf::from)
        {
            if root.starts_with(&remaining) || remaining.starts_with(root) {
                repo::copy_root_snapshots(&tx, root, &remaining)?;
                retain_completed_members(&tx, root, &remaining)?;
            }
        }
        repo::forget_root(&tx, root)?;
        library::repo::index::forget_root(&tx, &path)?;
        tx.commit()?;
        Ok(())
    })
}

/// The surviving root can have cached photos even without a completed index
/// of its own. Preserve committed membership before dropping the older index.
fn retain_completed_members(
    connection: &Connection,
    root: &Path,
    remaining: &Path,
) -> Result<(), BrowseError> {
    if !index::has_completed_index(connection, &root.to_string_lossy())?
        || index::has_completed_index(connection, &remaining.to_string_lossy())?
    {
        return Ok(());
    }
    let shared = if root.starts_with(remaining) {
        root
    } else {
        remaining
    };
    let tombstones = repo::tombstones(connection, root)?
        .into_iter()
        .chain(repo::tombstones(connection, remaining)?)
        .collect::<Vec<_>>();
    let assets = index::root_overlap_assets(connection, root, shared)?;
    for batch in assets.chunk_by(|a, b| a.0 == b.0) {
        let directory = &batch[0].0;
        if tombstones
            .iter()
            .any(|invalid| directory.starts_with(invalid))
        {
            continue;
        }
        let summaries = batch.iter().map(|(_, asset)| asset).collect::<Vec<_>>();
        let json = serde_json::to_string(&summaries).map_err(StoreError::from)?;
        repo::keep_fallback_snapshot(connection, remaining, directory, &json)?;
    }
    Ok(())
}
