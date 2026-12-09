//! Publish a verified copy and its path-keyed user facts in one SQLite commit.
use super::{
    person_tags::reconcile_asset_person_sources,
    root_relocation::{apply_entries, queries::asset_facts_in_folder},
};
use crate::{
    files::{repo as files, types::FolderMigrationStatus},
    library::{
        forget_root, repo as library,
        types::{RelocationEntry, RelocationMatch},
    },
    people::repo::relocation::folder_paths_in,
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
    if !asset_facts_in_folder(connection, destination)
        .map_err(message)?
        .is_empty()
        || !folder_paths_in(connection, destination)
            .map_err(message)?
            .is_empty()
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
    for path in asset_facts_in_folder(&transaction, source)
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
    apply_entries(
        &transaction,
        source,
        destination,
        &entries,
        folder_paths_in(&transaction, source).map_err(message)?,
    )
    .map_err(message)?;
    for item in &entries {
        reconcile_asset_person_sources(&transaction, &item.new_path.to_string_lossy())
            .map_err(message)?;
    }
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
        if root == source {
            forget_root(&transaction, &root.to_string_lossy()).map_err(message)?;
            continue;
        }
        for folder in [source, destination]
            .into_iter()
            .filter(|folder| folder.starts_with(root))
        {
            library::index::invalidate_subtree(&transaction, root, folder).map_err(message)?;
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::types::FolderMigrationPhase;

    #[test]
    fn folder_migration_rebinds_only_moved_facts_and_keeps_unrelated_index_rows() {
        let store = Store::in_memory().unwrap();
        let root = PathBuf::from("library");
        let source = root.join("shoot");
        let sibling = root.join("shoot-archive");
        let destination = PathBuf::from("local").join("shoot");
        let mut status = FolderMigrationStatus {
            id: String::new(),
            source: source.clone(),
            destination: destination.clone(),
            staging: None,
            recovery: None,
            phase: FolderMigrationPhase::SourceRetained,
            switched: false,
            copied_bytes: 0,
            total_bytes: 0,
            detail: None,
            can_restore_source: false,
        };
        let id = {
            let db = store.write();
            library::insert_root(&db, &root.to_string_lossy()).unwrap();
            let tag_id = crate::tags::repo::insert_tag(&db, None, "Keep", "keep", 0).unwrap();
            for (row_id, folder) in [(1, &source), (2, &sibling)] {
                let path = folder.join("photo.jpg");
                let text = path.to_string_lossy();
                crate::tags::repo::insert_source(&db, &text, tag_id, "manual", "").unwrap();
                crate::tags::repo::reconcile_effective(&db, &text, tag_id).unwrap();
                let values = rusqlite::params![
                    root.to_string_lossy(),
                    path.to_string_lossy(),
                    row_id,
                    folder.to_string_lossy()
                ];
                db.execute("INSERT INTO indexed_assets(root_path,path,id,parent_path,name,extension,kind,modified_at_ms,size_bytes,has_sidecar,scan_id)
                            VALUES (?1,?2,?3,?4,'photo.jpg','jpg','jpeg',0,1,0,1)", values).unwrap();
                db.execute("INSERT INTO indexed_asset_search_keys(root_path,path,search_rowid) VALUES (?1,?2,?3)", rusqlite::params![root.to_string_lossy(), path.to_string_lossy(), row_id]).unwrap();
                db.execute("INSERT INTO indexed_asset_search(root_path,path,rowid,directory,name) VALUES (?1,?2,?3,?4,'photo.jpg')", values).unwrap();
            }
            files::add_migration(&db, &mut status).unwrap()
        };
        status.switched = true;
        assert_eq!(
            commit(&store, id, &status, Vec::new()).unwrap(),
            [root, destination.clone()]
        );
        let expected = sibling.join("photo.jpg").to_string_lossy().into_owned();
        let db = store.read();
        for table in [
            "indexed_assets",
            "indexed_asset_search_keys",
            "indexed_asset_search",
        ] {
            let mut query = db.prepare(&format!("SELECT path FROM {table}")).unwrap();
            let paths = query
                .query_map([], |row| row.get::<_, String>("path"))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            assert_eq!(paths, [expected.as_str()]);
        }
        let mut tags = db
            .prepare("SELECT asset_path FROM asset_tags ORDER BY asset_path")
            .unwrap();
        let paths = tags
            .query_map([], |row| row.get::<_, String>("asset_path"))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            paths,
            [
                expected,
                destination.join("photo.jpg").to_string_lossy().into_owned()
            ]
        );
    }
}
