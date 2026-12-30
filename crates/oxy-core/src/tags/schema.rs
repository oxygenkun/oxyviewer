//! Tables declared by the feature that owns their meaning.
crate::storage::table::tables! {
    user create custom_tags =
        "id INTEGER PRIMARY KEY AUTOINCREMENT,
        parent_id INTEGER REFERENCES custom_tags(id) ON DELETE CASCADE,
        name TEXT NOT NULL,
        name_key TEXT NOT NULL,
        sort_order INTEGER NOT NULL,
        created_at INTEGER NOT NULL DEFAULT (unixepoch()),
        updated_at INTEGER NOT NULL DEFAULT (unixepoch())";
    user create asset_tags =
        "asset_path TEXT NOT NULL,
        tag_id INTEGER NOT NULL REFERENCES custom_tags(id) ON DELETE CASCADE,
        assigned_at INTEGER NOT NULL DEFAULT (unixepoch()),
        PRIMARY KEY(asset_path, tag_id)";
    user create asset_tag_xmp_state =
        "asset_path TEXT PRIMARY KEY NOT NULL,
        subjects_json TEXT NOT NULL DEFAULT '[]',
        hierarchical_json TEXT NOT NULL DEFAULT '[]',
        synced_at INTEGER NOT NULL DEFAULT (unixepoch())";
    user create tag_xmp_sync_queue =
        "asset_path TEXT PRIMARY KEY NOT NULL,
        requested_at INTEGER NOT NULL DEFAULT (unixepoch()),
        attempt_count INTEGER NOT NULL DEFAULT 0,
        last_error TEXT";
    cache create tag_observations =
        "asset_path TEXT PRIMARY KEY NOT NULL,
         source_version TEXT,
         source_size INTEGER NOT NULL,
         source_modified INTEGER NOT NULL,
         keywords TEXT NOT NULL DEFAULT '[]',
         hierarchical TEXT NOT NULL DEFAULT '[]',
         sidecar_version TEXT";
    user create asset_tag_sources =
        "asset_path TEXT NOT NULL, tag_id INTEGER NOT NULL REFERENCES custom_tags(id) ON DELETE CASCADE,
         source_kind TEXT NOT NULL CHECK(source_kind IN ('manual','sidecar','person')),
         source_id TEXT NOT NULL DEFAULT '', PRIMARY KEY(asset_path,tag_id,source_kind,source_id)";
    marker create tag_vocabulary_revision =
        "id INTEGER PRIMARY KEY CHECK(id = 1), revision INTEGER NOT NULL";
}

pub(crate) fn initialize(connection: &rusqlite::Connection) -> Result<(), rusqlite::Error> {
    connection.execute_batch("CREATE UNIQUE INDEX IF NOT EXISTS custom_tags_sibling_name
        ON custom_tags(COALESCE(parent_id,0),name_key);
        CREATE INDEX IF NOT EXISTS custom_tags_parent ON custom_tags(parent_id,sort_order,name);
        CREATE INDEX IF NOT EXISTS tag_observations_nonempty ON tag_observations(asset_path)
          WHERE keywords != '[]' OR hierarchical != '[]';
        CREATE INDEX IF NOT EXISTS asset_tags_tag ON asset_tags(tag_id,asset_path);
        CREATE INDEX IF NOT EXISTS asset_tag_sources_tag ON asset_tag_sources(tag_id,source_kind,asset_path);
        INSERT OR IGNORE INTO tag_vocabulary_revision(id,revision) VALUES(1,0);")?;

    // list_tags reads only these two tables. Track all writers, including
    // cascades and other processes, in the transaction that changed the rows.
    for table in ["custom_tags", "asset_tags"] {
        for action in ["INSERT", "UPDATE", "DELETE"] {
            connection.execute_batch(&format!(
                "CREATE TRIGGER IF NOT EXISTS tag_vocabulary_{table}_{action}
                 AFTER {action} ON {table} BEGIN
                 UPDATE tag_vocabulary_revision SET revision=revision+1 WHERE id=1;
                 END;"
            ))?;
        }
    }
    Ok(())
}
