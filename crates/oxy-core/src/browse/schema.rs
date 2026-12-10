//! Tables declared by the feature that owns their meaning.
crate::storage::table::tables! {
    cache create directory_snapshots =
        "root_path TEXT NOT NULL,
        directory_path TEXT NOT NULL,
        assets_json TEXT NOT NULL,
        PRIMARY KEY(root_path, directory_path)";
    cache create tag_compact_directories =
        "root_path TEXT NOT NULL,
        directory_path TEXT NOT NULL,
        child_path TEXT NOT NULL,
        PRIMARY KEY(root_path, directory_path)";
    marker create tag_browse_revision =
        "id INTEGER PRIMARY KEY CHECK(id = 1), revision INTEGER NOT NULL, roots_revision INTEGER NOT NULL";
}

/// The materialized read view only changes when one of its inputs changes.
pub(crate) fn initialize(connection: &rusqlite::Connection) -> Result<(), rusqlite::Error> {
    connection.execute(
        "INSERT OR IGNORE INTO tag_browse_revision VALUES (1, 0, 0)",
        [],
    )?;
    for (table, condition) in [
        ("library_roots", "OLD.path IS NOT NEW.path"),
        (
            "tag_compact_directories",
            "OLD.child_path IS NOT NEW.child_path",
        ),
        (
            "directory_snapshots",
            "OLD.assets_json IS NOT NEW.assets_json",
        ),
        ("indexed_roots", ""),
        (
            "indexed_assets",
            "OLD.path IS NOT NEW.path OR OLD.parent_path IS NOT NEW.parent_path OR OLD.name IS NOT NEW.name OR OLD.kind IS NOT NEW.kind OR OLD.modified_at_ms IS NOT NEW.modified_at_ms OR OLD.size_bytes IS NOT NEW.size_bytes OR OLD.has_sidecar IS NOT NEW.has_sidecar",
        ),
        (
            "asset_tags",
            "OLD.tag_id IS NOT NEW.tag_id OR OLD.asset_path IS NOT NEW.asset_path",
        ),
        (
            "custom_tags",
            "OLD.name IS NOT NEW.name OR OLD.parent_id IS NOT NEW.parent_id",
        ),
        (
            "tag_observations",
            "OLD.source_size IS NOT NEW.source_size OR OLD.source_modified IS NOT NEW.source_modified OR OLD.keywords IS NOT NEW.keywords OR OLD.hierarchical IS NOT NEW.hierarchical",
        ),
    ] {
        for action in ["INSERT", "UPDATE", "DELETE"] {
            let filter = match (table, action) {
                ("tag_observations", "INSERT") => {
                    " WHEN NEW.keywords != '[]' OR NEW.hierarchical != '[]'".to_owned()
                }
                ("tag_observations", "DELETE") => {
                    " WHEN OLD.keywords != '[]' OR OLD.hierarchical != '[]'".to_owned()
                }
                ("tag_observations", "UPDATE") => format!(
                    " WHEN ({condition}) AND (NEW.keywords != '[]' OR NEW.hierarchical != '[]' OR OLD.keywords != '[]' OR OLD.hierarchical != '[]')"
                ),
                (_, "UPDATE") if !condition.is_empty() => format!(" WHEN {condition}"),
                _ => String::new(),
            };
            let root_revision = if table == "library_roots" {
                ", roots_revision = roots_revision + 1"
            } else {
                ""
            };
            connection.execute_batch(&format!(
                "CREATE TRIGGER IF NOT EXISTS tag_browse_{table}_{action}
                 AFTER {action} ON {table}{filter} BEGIN
                 UPDATE tag_browse_revision SET revision = revision + 1{root_revision} WHERE id = 1;
                 END;"
            ))?;
        }
    }
    connection.execute_batch(
        "CREATE TRIGGER IF NOT EXISTS tag_browse_root_order
         AFTER UPDATE OF sort_order ON library_roots WHEN OLD.sort_order IS NOT NEW.sort_order
         BEGIN UPDATE tag_browse_revision SET revision=revision+1 WHERE id=1; END;
         CREATE TRIGGER IF NOT EXISTS tag_compaction_snapshot_invalidated
         AFTER UPDATE OF assets_json ON directory_snapshots WHEN OLD.assets_json IS NOT NEW.assets_json
         BEGIN DELETE FROM tag_compact_directories
         WHERE root_path=OLD.root_path AND directory_path=OLD.directory_path; END;
         CREATE TRIGGER IF NOT EXISTS tag_compaction_snapshot_removed
         AFTER DELETE ON directory_snapshots
         BEGIN DELETE FROM tag_compact_directories
         WHERE root_path=OLD.root_path AND directory_path=OLD.directory_path; END;",
    )?;
    Ok(())
}
