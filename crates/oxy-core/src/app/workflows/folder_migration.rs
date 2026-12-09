//! Publish a verified copy and its path-keyed user facts in one SQLite commit.
use super::root_relocation::{apply_entries, queries::asset_paths};
use crate::{
    files::{repo as files, types::FolderMigrationStatus},
    library::{
        forget_root, repo as library,
        types::{RelocationEntry, RelocationMatch},
    },
    storage::{Connection, Store},
};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

pub(crate) fn preflight(
    connection: &Connection,
    source: &Path,
    destination: &Path,
) -> Result<Vec<PathBuf>, String> {
    let roots = library::list_roots(connection).map_err(message)?;
    let mut ancestors = Vec::new();
    for root in roots.iter().map(Path::new) {
        if root.starts_with(destination) {
            return Err("Destination overlaps a registered library folder".into());
        }
        if root != source && root.starts_with(source) {
            return Err("Source contains another registered library folder".into());
        }
        if source.starts_with(root) || destination.starts_with(root) {
            ancestors.push(root.to_owned());
        }
    }
    if !ancestors.iter().any(|root| source.starts_with(root)) {
        return Err("Source is no longer in a registered library folder".into());
    }
    if asset_paths(connection)
        .map_err(message)?
        .into_iter()
        .chain(crate::people::repo::relocation::folder_paths(connection).map_err(message)?)
        .any(|path| Path::new(&path).starts_with(destination))
    {
        return Err("Destination already has library records".into());
    }
    Ok(ancestors)
}

pub(crate) fn commit(
    store: &Store,
    id: i64,
    status: &FolderMigrationStatus,
    proofs: Vec<RelocationEntry>,
) -> Result<Vec<PathBuf>, String> {
    let mut connection = store.write();
    let transaction = connection.transaction().map_err(message)?;
    let source = &status.source;
    let destination = &status.destination;
    let mut reindex = preflight(&transaction, source, destination)?;
    let mut proofs: BTreeMap<_, _> = proofs
        .into_iter()
        .map(|entry| (entry.old_path.clone(), entry))
        .collect();
    // Include facts whose files had already gone missing. Existing manual
    // observations move with the folder and remain marked for review.
    let mut entries = Vec::new();
    for path in asset_paths(&transaction)
        .map_err(message)?
        .into_iter()
        .map(PathBuf::from)
    {
        if let Ok(relative) = path.strip_prefix(source) {
            let new_path = destination.join(relative);
            entries.push(proofs.remove(&path).unwrap_or(RelocationEntry {
                old_path: path,
                new_path,
                status: RelocationMatch::Missing,
                old_identity_revision: None,
                new_identity_revision: None,
            }));
        }
    }
    apply_entries(&transaction, source, destination, &entries).map_err(message)?;
    if reindex.iter().any(|root| root == source) {
        library::replace_root(
            &transaction,
            &source.to_string_lossy(),
            &destination.to_string_lossy(),
        )
        .map_err(message)?;
    } else {
        library::insert_root(&transaction, &destination.to_string_lossy()).map_err(message)?;
    }
    for root in &reindex {
        forget_root(&transaction, &root.to_string_lossy()).map_err(message)?;
    }
    reindex.retain(|root| root != source);
    reindex.push(destination.clone());
    files::save_migration(&transaction, id, status, true).map_err(message)?;
    transaction.commit().map_err(message)?;
    Ok(reindex)
}

fn message(error: impl std::fmt::Display) -> String {
    error.to_string()
}
