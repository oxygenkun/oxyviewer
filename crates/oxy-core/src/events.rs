//! Typed application events. The desktop adapter owns serialization and delivery.
use crate::browse::types::{DirectoryBrowseProgress, DirectoryTreeSnapshot};
use crate::library::types::LibraryIndexUpdate;
use crate::metadata::EditRefresh;
use crate::resources::types::{HeifStatusEvent, ImageProjection, MetadataProjection};
use crate::tags::types::TagSyncStatus;
use std::path::PathBuf;
use std::sync::Arc;

/// Local flow control only. Desktop adapters forward the payload, never the receipt.
pub type EditReceipt = Option<Arc<EditRefresh>>;

#[derive(Debug, Clone)]
pub enum CoreEvent {
    InputConfigChanged,
    ImageProjectionUpdated(Box<ImageProjection>),
    MetadataProjectionUpdated(MetadataProjection, EditReceipt),
    EmbeddedSyncProgress(crate::metadata::types::EmbeddedSyncProgress),
    AssetTagsUpdated(PathBuf, EditReceipt),
    /// One non-recursive directory finished a tag observation pass with changes.
    TagAssignmentsScanned(PathBuf),
    TagScanProgress(crate::tags::types::TagScanStatus),
    /// The mirror queue moved; the desktop shell needs no polling to know.
    TagSyncStatusChanged(TagSyncStatus),
    HeifTilePublished(Box<oxy_media::HeifTilePublication>),
    HeifStatusUpdated(HeifStatusEvent),
    DirectoryTreeUpdated(DirectoryTreeSnapshot),
    DirectoryTreeLoadFailed {
        session_id: String,
        directory: PathBuf,
    },
    DirectoryBrowseProgress(DirectoryBrowseProgress),
    LibraryDirectoriesIndexed(LibraryIndexUpdate),
    LibraryDirectoryIndexFailed(LibraryIndexUpdate),
    LibraryIndexed(LibraryIndexUpdate),
    Shutdown,
}
