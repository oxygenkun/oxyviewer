//! Recovery statements; workflow owns transactions and recovery policy.
use super::types::FolderMigrationStatus;
use crate::storage::{Connection, StoreError};
use std::path::PathBuf;

pub(crate) struct RecoveryRow {
    pub id: i64,
    pub operation: String,
    pub phase: String,
    pub proofs: Option<String>,
    pub detail: Option<String>,
}

pub(crate) fn prepare(connection: &Connection, operation: &str) -> Result<i64, StoreError> {
    connection.execute(
        "INSERT INTO file_operation_recovery(operation_json,phase) VALUES(?1,'prepared')",
        [operation],
    )?;
    Ok(connection.last_insert_rowid())
}

pub(crate) fn applied(connection: &Connection, id: i64, proofs: &str) -> Result<(), StoreError> {
    connection.execute(
        "UPDATE file_operation_recovery SET phase='filesApplied',proofs_json=?2 WHERE id=?1",
        rusqlite::params![id, proofs],
    )?;
    Ok(())
}

pub(crate) fn failure(connection: &Connection, id: i64, detail: &str) -> Result<(), StoreError> {
    connection.execute(
        "UPDATE file_operation_recovery SET detail=?2 WHERE id=?1",
        rusqlite::params![id, detail],
    )?;
    Ok(())
}

pub(crate) fn complete(connection: &Connection, id: i64) -> Result<(), StoreError> {
    connection.execute("DELETE FROM file_operation_recovery WHERE id=?1", [id])?;
    Ok(())
}

pub(crate) fn pending(connection: &Connection) -> Result<Vec<RecoveryRow>, StoreError> {
    let mut statement = connection.prepare("SELECT id,operation_json,phase,proofs_json,detail FROM file_operation_recovery ORDER BY id")?;
    Ok(statement
        .query_map([], |row| {
            Ok(RecoveryRow {
                id: row.get("id")?,
                operation: row.get("operation_json")?,
                phase: row.get("phase")?,
                proofs: row.get("proofs_json")?,
                detail: row.get("detail")?,
            })
        })?
        .collect::<Result<_, _>>()?)
}

pub(crate) fn add_migration(
    connection: &Connection,
    status: &mut FolderMigrationStatus,
) -> Result<i64, StoreError> {
    connection.execute(
        "INSERT INTO folder_migrations(state_json,active) VALUES(?1,1)",
        [serde_json::to_string(status)?],
    )?;
    let id = connection.last_insert_rowid();
    status.id = id.to_string();
    save_migration(connection, id, status, true)?;
    Ok(id)
}

pub(crate) fn save_migration(
    connection: &Connection,
    id: i64,
    status: &FolderMigrationStatus,
    active: bool,
) -> Result<(), StoreError> {
    connection.execute(
        "UPDATE folder_migrations SET state_json=?2,active=?3,switched=?4
             WHERE id=?1 AND (switched=0 OR ?4=1)",
        rusqlite::params![id, serde_json::to_string(status)?, active, status.switched],
    )?;
    Ok(())
}

pub(crate) fn save_migration_proofs(
    connection: &Connection,
    id: i64,
    proofs: &str,
) -> Result<(), StoreError> {
    connection.execute(
        "UPDATE folder_migrations SET proofs_json=?2 WHERE id=?1",
        rusqlite::params![id, proofs],
    )?;
    Ok(())
}

pub(crate) fn migrations(
    connection: &Connection,
) -> Result<Vec<(i64, FolderMigrationStatus, bool)>, StoreError> {
    let mut statement = connection
        .prepare("SELECT id,state_json,active FROM folder_migrations ORDER BY id DESC")?;
    let rows = statement.query_map([], |row| {
        Ok((
            row.get("id")?,
            row.get::<_, String>("state_json")?,
            row.get("active")?,
        ))
    })?;
    rows.map(|row| {
        let (id, state, active) = row?;
        Ok((id, serde_json::from_str(&state)?, active))
    })
    .collect()
}

pub(crate) fn migration(
    connection: &Connection,
    id: i64,
) -> Result<(FolderMigrationStatus, Option<String>), StoreError> {
    let (state, proof): (String, Option<String>) = connection.query_row(
        "SELECT state_json,proofs_json FROM folder_migrations WHERE id=?1",
        [id],
        |row| Ok((row.get("state_json")?, row.get("proofs_json")?)),
    )?;
    Ok((serde_json::from_str(&state)?, proof))
}

/// Path-only writes cannot distinguish a queued request from a new object
/// placed at a retired path. Never redirect such requests by path alone.
pub(crate) fn retired_migration_path(
    connection: &Connection,
    paths: &[PathBuf],
) -> Result<bool, StoreError> {
    let mut statement = connection
        .prepare("SELECT state_json FROM folder_migrations WHERE switched=1 ORDER BY id DESC")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let record: FolderMigrationStatus =
            serde_json::from_str(&row.get::<_, String>("state_json")?)?;
        if paths.iter().any(|path| path.starts_with(&record.source)) {
            return Ok(true);
        }
    }
    Ok(false)
}
