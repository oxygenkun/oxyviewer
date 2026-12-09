//! Read projection of paths known by several features.
use crate::storage::{Connection, StoreError, descendant_path_bounds};
use std::path::Path;
pub fn asset_paths(connection: &Connection) -> Result<Vec<String>, StoreError> {
    let mut statement = connection.prepare("SELECT asset_path AS path FROM asset_tags UNION SELECT asset_path AS path FROM asset_tag_sources UNION SELECT asset_path AS path FROM asset_tag_xmp_state UNION SELECT asset_path AS path FROM tag_xmp_sync_queue UNION SELECT asset_path AS path FROM person_manual_instances UNION SELECT path AS path FROM indexed_assets UNION SELECT asset_path AS path FROM person_features_cache UNION SELECT asset_path AS path FROM person_instances_cache")?;
    Ok(statement
        .query_map([], |row| row.get("path"))?
        .collect::<Result<_, _>>()?)
}

pub fn asset_facts_in_folder(
    connection: &Connection,
    folder: &Path,
) -> Result<Vec<String>, StoreError> {
    let (lower, upper) = descendant_path_bounds(folder);
    let mut statement = connection.prepare(
        "SELECT asset_path AS path FROM asset_tags WHERE asset_path=?3 OR (asset_path >= ?1 AND asset_path < ?2)
         UNION SELECT asset_path FROM asset_tag_sources WHERE asset_path=?3 OR (asset_path >= ?1 AND asset_path < ?2)
         UNION SELECT asset_path FROM asset_tag_xmp_state WHERE asset_path=?3 OR (asset_path >= ?1 AND asset_path < ?2)
         UNION SELECT asset_path FROM tag_xmp_sync_queue WHERE asset_path=?3 OR (asset_path >= ?1 AND asset_path < ?2)
         UNION SELECT asset_path FROM person_manual_instances WHERE asset_path=?3 OR (asset_path >= ?1 AND asset_path < ?2)
         UNION SELECT asset_path FROM person_features_cache WHERE asset_path=?3 OR (asset_path >= ?1 AND asset_path < ?2)
         UNION SELECT asset_path FROM person_instances_cache WHERE asset_path=?3 OR (asset_path >= ?1 AND asset_path < ?2)",
    )?;
    Ok(statement
        .query_map(
            rusqlite::params![lower, upper, folder.to_string_lossy()],
            |row| row.get("path"),
        )?
        .collect::<Result<_, _>>()?)
}
