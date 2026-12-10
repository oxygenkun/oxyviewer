//! Directory snapshot statements. Scan and invalidation policy stay with browse.
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

pub(crate) fn store_tag_compact_child(
    connection: &Connection,
    root: &Path,
    directory: &Path,
    child: Option<&Path>,
) -> rusqlite::Result<()> {
    let root = root.to_string_lossy();
    let directory = directory.to_string_lossy();
    if let Some(child) = child {
        connection.execute(
            "INSERT INTO tag_compact_directories(root_path,directory_path,child_path) VALUES (?1,?2,?3)
             ON CONFLICT(root_path,directory_path) DO UPDATE SET child_path=excluded.child_path",
            params![root, directory, child.to_string_lossy()],
        )?;
    } else {
        connection.execute(
            "DELETE FROM tag_compact_directories WHERE root_path=?1 AND directory_path=?2",
            params![root, directory],
        )?;
    }
    Ok(())
}

pub(crate) fn tag_compact_children(
    connection: &Connection,
) -> rusqlite::Result<HashMap<PathBuf, HashMap<PathBuf, PathBuf>>> {
    let mut statement = connection
        .prepare("SELECT root_path,directory_path,child_path FROM tag_compact_directories")?;
    let rows = statement.query_map([], |row| {
        Ok((
            PathBuf::from(row.get::<_, String>("root_path")?),
            PathBuf::from(row.get::<_, String>("directory_path")?),
            PathBuf::from(row.get::<_, String>("child_path")?),
        ))
    })?;
    let mut roots = HashMap::<PathBuf, HashMap<PathBuf, PathBuf>>::new();
    for row in rows {
        let (root, directory, child) = row?;
        if directory.starts_with(&root) && child.parent() == Some(&directory) {
            roots.entry(root).or_default().insert(directory, child);
        }
    }
    Ok(roots)
}

pub(crate) fn store_snapshot(
    connection: &Connection,
    root: &Path,
    directory: &Path,
    json: &str,
) -> Result<usize, rusqlite::Error> {
    connection.execute(
        "INSERT INTO directory_snapshots(root_path,directory_path,assets_json) VALUES (?1,?2,?3)
        ON CONFLICT(root_path,directory_path) DO UPDATE SET assets_json=excluded.assets_json",
        params![root.to_string_lossy(), directory.to_string_lossy(), json],
    )
}

pub(crate) fn load_snapshot(
    connection: &Connection,
    root: &Path,
    directory: &Path,
) -> Result<Option<String>, rusqlite::Error> {
    connection
        .query_row(
            "SELECT assets_json FROM directory_snapshots WHERE root_path=?1 AND directory_path=?2",
            params![root.to_string_lossy(), directory.to_string_lossy()],
            |row| row.get("assets_json"),
        )
        .optional()
}

pub(crate) fn has_snapshot(
    connection: &Connection,
    root: &Path,
    directory: &Path,
) -> Result<bool, rusqlite::Error> {
    connection.query_row("SELECT EXISTS(SELECT 1 FROM directory_snapshots WHERE root_path=?1 AND directory_path=?2 AND assets_json!='') AS present",
        params![root.to_string_lossy(), directory.to_string_lossy()], |row| row.get("present"))
}

pub(crate) fn forget_root(connection: &Connection, root: &Path) -> Result<(), rusqlite::Error> {
    connection.execute(
        "DELETE FROM directory_snapshots WHERE root_path=?1",
        [root.to_string_lossy()],
    )?;
    Ok(())
}

pub(crate) fn tombstones(
    connection: &Connection,
    root: &Path,
) -> Result<Vec<PathBuf>, rusqlite::Error> {
    connection
        .prepare(
            "SELECT directory_path FROM directory_snapshots WHERE root_path=?1 AND assets_json=''",
        )?
        .query_map([root.to_string_lossy()], |row| {
            row.get::<_, String>("directory_path").map(PathBuf::from)
        })?
        .collect()
}

pub(crate) fn paths(
    connection: &Connection,
) -> Result<HashSet<(PathBuf, PathBuf)>, rusqlite::Error> {
    connection
        .prepare("SELECT root_path,directory_path FROM directory_snapshots")?
        .query_map([], |row| {
            Ok((
                PathBuf::from(row.get::<_, String>("root_path")?),
                PathBuf::from(row.get::<_, String>("directory_path")?),
            ))
        })?
        .collect()
}

pub(crate) fn tag_revisions(connection: &Connection) -> rusqlite::Result<(u64, u64)> {
    connection.query_row(
        "SELECT revision, roots_revision FROM tag_browse_revision WHERE id=1",
        [],
        |row| Ok((row.get("revision")?, row.get("roots_revision")?)),
    )
}

/// Read only snapshot keys up front. The browse projection loads summary JSON
/// only for directories which have candidate tag assignments or observations.
pub(crate) fn snapshot_keys(
    connection: &Connection,
) -> rusqlite::Result<Vec<(PathBuf, PathBuf, bool)>> {
    connection.prepare("SELECT root_path,directory_path,assets_json='' AS invalidated FROM directory_snapshots")?
        .query_map([], |row| Ok((
            PathBuf::from(row.get::<_, String>("root_path")?),
            PathBuf::from(row.get::<_, String>("directory_path")?),
            row.get("invalidated")?,
        )))?
        .collect()
}

pub(crate) fn descendant_snapshot_paths(
    connection: &Connection,
    root: &Path,
    parent: &Path,
) -> rusqlite::Result<Vec<PathBuf>> {
    let (start, end) = crate::storage::descendant_path_bounds(parent);
    connection
        .prepare_cached(
            "SELECT directory_path FROM directory_snapshots
         WHERE root_path=?1 AND directory_path>=?2 AND directory_path<?3",
        )?
        .query_map(params![root.to_string_lossy(), start, end], |row| {
            row.get::<_, String>("directory_path").map(PathBuf::from)
        })?
        .collect()
}

pub(crate) fn copy_root_snapshots(
    connection: &Connection,
    source: &Path,
    destination: &Path,
) -> rusqlite::Result<usize> {
    let prefix = if source.starts_with(destination) {
        source
    } else {
        destination
    };
    let (start, end) = crate::storage::descendant_path_bounds(prefix);
    connection.execute(
        "INSERT OR IGNORE INTO directory_snapshots(root_path,directory_path,assets_json)
         SELECT ?2,directory_path,assets_json FROM directory_snapshots
         WHERE root_path=?1 AND (directory_path=?3 OR (directory_path>=?4 AND directory_path<?5))",
        params![
            source.to_string_lossy(),
            destination.to_string_lossy(),
            prefix.to_string_lossy(),
            start,
            end
        ],
    )
}

pub(crate) fn keep_fallback_snapshot(
    connection: &Connection,
    root: &Path,
    directory: &Path,
    json: &str,
) -> rusqlite::Result<()> {
    connection.execute(
        "INSERT OR IGNORE INTO directory_snapshots(root_path,directory_path,assets_json) VALUES (?1,?2,?3)",
        params![root.to_string_lossy(), directory.to_string_lossy(), json],
    )?;
    Ok(())
}
