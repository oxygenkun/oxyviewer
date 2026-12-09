//! Person rows affected by a confirmed root recovery.
use crate::storage::{Connection, StoreError, descendant_path_bounds};
use rusqlite::params;
use std::path::Path;
pub(crate) fn forget_mismatched_features(
    connection: &Connection,
    path: &str,
    revision: &str,
) -> Result<(), StoreError> {
    connection.execute(
        "DELETE FROM person_features_cache WHERE asset_path=?1 AND source_revision<>?2",
        params![path, revision],
    )?;
    Ok(())
}
pub fn move_asset(
    connection: &Connection,
    source: &str,
    destination: &str,
) -> Result<(), StoreError> {
    connection.execute(
        "UPDATE person_manual_instances SET asset_path=?2 WHERE asset_path=?1",
        params![source, destination],
    )?;
    Ok(())
}

pub fn folder_paths(connection: &Connection) -> Result<Vec<String>, StoreError> {
    let mut statement = connection.prepare("SELECT folder_path AS path FROM person_manual_instances UNION SELECT folder_path AS path FROM person_analysis_heads")?;
    Ok(statement
        .query_map([], |row| row.get("path"))?
        .collect::<Result<_, _>>()?)
}

pub fn folder_paths_in(connection: &Connection, folder: &Path) -> Result<Vec<String>, StoreError> {
    let (lower, upper) = descendant_path_bounds(folder);
    let mut statement = connection.prepare(
        "SELECT folder_path AS path FROM person_manual_instances
         WHERE folder_path=?1 OR (folder_path >= ?2 AND folder_path < ?3)
         UNION SELECT folder_path FROM person_analysis_heads
         WHERE folder_path=?1 OR (folder_path >= ?2 AND folder_path < ?3)",
    )?;
    Ok(statement
        .query_map(params![folder.to_string_lossy(), lower, upper], |row| {
            row.get("path")
        })?
        .collect::<Result<_, _>>()?)
}

pub fn identity_revisions(connection: &Connection, path: &str) -> Result<Vec<String>, StoreError> {
    let mut statement = connection.prepare("SELECT source_identity_revision AS revision FROM person_manual_instances WHERE asset_path=?1 AND source_identity_revision IS NOT NULL UNION SELECT source_revision AS revision FROM person_features_cache WHERE asset_path=?1 UNION SELECT source_revision AS revision FROM person_instances_cache WHERE asset_path=?1")?;
    Ok(statement
        .query_map([path], |row| row.get("revision"))?
        .collect::<Result<_, _>>()?)
}

pub fn move_folder(
    connection: &Connection,
    source: &str,
    destination: &str,
) -> Result<(), StoreError> {
    connection.execute("UPDATE person_manual_instances SET folder_path=?2,revision=revision+1 WHERE folder_path=?1", params![source,destination])?;
    // Fence all old workers before they can publish to a relocated scope.
    connection.execute(
        "UPDATE person_analysis_heads SET generation=generation+1 WHERE folder_path=?1",
        [source],
    )?;
    connection.execute("UPDATE person_analysis_runs SET state='cancelled',updated_at=unixepoch() WHERE folder_path=?1 AND state IN ('queued','running')", [source])?;
    Ok(())
}

pub fn rebind_instances(
    connection: &Connection,
    path: &str,
    old_revision: Option<&str>,
    new_revision: Option<&str>,
    verified: bool,
) -> Result<(), StoreError> {
    connection.execute("UPDATE person_manual_instances SET needs_review=CASE WHEN ?4 AND source_identity_revision=?2 THEN needs_review ELSE 1 END, source_identity_revision=CASE WHEN ?4 AND source_identity_revision=?2 THEN ?3 ELSE source_identity_revision END,revision=revision+1 WHERE asset_path=?1", params![path,old_revision,new_revision,verified])?;
    Ok(())
}

pub fn rebind_features(
    connection: &Connection,
    source: &str,
    destination: &str,
    folder: &str,
    old_revision: &str,
    new_revision: &str,
) -> Result<usize, StoreError> {
    Ok(connection.execute("UPDATE person_features_cache SET asset_path=?2,folder_path=?3,source_revision=?5 WHERE asset_path=?1 AND source_revision=?4", params![source,destination,folder,old_revision,new_revision])?)
}

pub fn rebind_detections(
    connection: &Connection,
    source: &str,
    destination: &str,
    folder: &str,
    old_revision: &str,
    new_revision: &str,
) -> Result<(), StoreError> {
    connection.execute("UPDATE person_instances_cache SET asset_path=?2,folder_path=?3,source_revision=?5 WHERE asset_path=?1 AND source_revision=?4", params![source,destination,folder,old_revision,new_revision])?;
    Ok(())
}

pub fn rename_cached_features(
    connection: &Connection,
    source: &str,
    destination: &str,
) -> Result<(), StoreError> {
    connection.execute(
        "UPDATE person_features_cache SET asset_path=?2 WHERE asset_path=?1",
        params![source, destination],
    )?;
    Ok(())
}

pub fn forget_cached_features(connection: &Connection, asset_path: &str) -> Result<(), StoreError> {
    connection.execute(
        "DELETE FROM person_features_cache WHERE asset_path=?1",
        params![asset_path],
    )?;
    Ok(())
}

pub fn require_review_for_asset(
    connection: &Connection,
    asset_path: &str,
) -> Result<(), StoreError> {
    connection.execute(
        "UPDATE person_manual_instances SET needs_review=1 WHERE asset_path=?1",
        params![asset_path],
    )?;
    Ok(())
}
