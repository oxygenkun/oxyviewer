//! Confirmed file actions awaiting application-state reconciliation.
crate::storage::table::tables! {
    user create file_operation_recovery =
        "id INTEGER PRIMARY KEY AUTOINCREMENT, operation_json TEXT NOT NULL,
         phase TEXT NOT NULL CHECK(phase IN ('prepared','filesApplied')),
         proofs_json TEXT, detail TEXT";
    user create folder_migrations =
        "id INTEGER PRIMARY KEY AUTOINCREMENT, state_json TEXT NOT NULL,
         active INTEGER NOT NULL, switched INTEGER NOT NULL DEFAULT 0, proofs_json TEXT";
}
