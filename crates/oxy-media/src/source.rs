use sha2::{Digest, Sha256};
use std::{fs, io, path::Path, path::PathBuf};

/// A point-in-time observation of one filesystem object.
///
/// The identity and metadata come from the same filesystem observation. The
/// identity is platform-specific and opaque to callers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileObservation {
    pub canonical_path: PathBuf,
    pub file_identity: String,
    pub size_bytes: u64,
    pub modified_at_ms: u64,
    pub modified: String,
}

impl FileObservation {
    /// Matches the media cache's versioned source key for this observation.
    pub fn revision_id(&self) -> String {
        let mut hasher = Sha256::new();
        hasher.update(b"oxy-media-source-revision-v2\0");
        update_path(&mut hasher, &self.canonical_path);
        hasher.update(self.file_identity.as_bytes());
        hasher.update([0]);
        hasher.update(self.size_bytes.to_le_bytes());
        hasher.update(self.modified.as_bytes());
        hex::encode(hasher.finalize())
    }
}

#[cfg(unix)]
fn update_path(hasher: &mut Sha256, path: &Path) {
    use std::os::unix::ffi::OsStrExt;
    hasher.update(path.as_os_str().as_bytes());
    hasher.update([0]);
}

#[cfg(windows)]
fn update_path(hasher: &mut Sha256, path: &Path) {
    use std::os::windows::ffi::OsStrExt;
    for code_unit in path.as_os_str().encode_wide() {
        hasher.update(code_unit.to_le_bytes());
    }
    hasher.update([0, 0]);
}

pub fn observe_file(path: &Path) -> io::Result<FileObservation> {
    open_observed(path).map(|(_, observation)| observation)
}

/// Read-only media validation. A single Unix stat supplies the same device,
/// inode, size and nanosecond mtime as fstat without opening the source again.
/// Mutation and recovery callers continue using observe_file.
pub fn observe_media_file(path: &Path) -> io::Result<FileObservation> {
    #[cfg(unix)]
    if crate::types::AssetKind::from_path(path).is_some()
        || path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("xmp"))
    {
        let canonical_path = path.canonicalize()?;
        let metadata = fs::metadata(&canonical_path)?;
        return Ok(observation(
            canonical_path,
            &metadata,
            platform_file_identity(&metadata),
        ));
    }
    observe_file(path)
}

/// Bind a single content read to the identity of the opened handle.
pub fn open_observed(path: &Path) -> io::Result<(fs::File, FileObservation)> {
    let canonical_path = path.canonicalize()?;
    let file = fs::File::open(&canonical_path)?;
    let metadata = file.metadata()?;
    #[cfg(unix)]
    let file_identity = platform_file_identity(&metadata);
    #[cfg(windows)]
    let file_identity = platform_file_identity(&file, &metadata)?;
    Ok((file, observation(canonical_path, &metadata, file_identity)))
}

// Both platform_file_identity implementations below emit two decimal
// fields. Only the device or volume serial belongs in a read grouping.
pub(crate) fn diagnostic_volume(identity: &str) -> Option<u64> {
    use std::{
        hash::{BuildHasher, RandomState},
        sync::OnceLock,
    };
    static KEY: OnceLock<RandomState> = OnceLock::new();

    let (volume, index) = identity.split_once(':')?;
    if !volume
        .bytes()
        .chain(index.bytes())
        .all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let volume = volume.parse::<u64>().ok()?;
    #[cfg(windows)]
    u32::try_from(volume).ok()?;
    index.parse::<u64>().ok()?;
    Some(KEY.get_or_init(RandomState::new).hash_one(volume))
}

fn observation(
    canonical_path: PathBuf,
    metadata: &fs::Metadata,
    file_identity: String,
) -> FileObservation {
    let modified = platform_modified(metadata);
    let modified_at_ms = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |duration| duration.as_millis() as u64);

    FileObservation {
        canonical_path,
        file_identity,
        size_bytes: metadata.len(),
        modified_at_ms,
        modified,
    }
}

#[cfg(unix)]
fn platform_file_identity(metadata: &fs::Metadata) -> String {
    use std::os::unix::fs::MetadataExt;
    format!("{}:{}", metadata.dev(), metadata.ino())
}

#[cfg(windows)]
fn platform_file_identity(file: &fs::File, _metadata: &fs::Metadata) -> io::Result<String> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle},
    };

    let mut information = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: `file` owns a valid handle for the duration of this call, and
    // `information` points to writable storage of the required type.
    unsafe {
        GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut information)
            .map_err(io::Error::other)?;
    }
    let file_index =
        (u64::from(information.nFileIndexHigh) << 32) | u64::from(information.nFileIndexLow);
    Ok(format!(
        "{}:{}",
        information.dwVolumeSerialNumber, file_index
    ))
}

#[cfg(unix)]
fn platform_modified(metadata: &fs::Metadata) -> String {
    use std::os::unix::fs::MetadataExt;
    format!("{}:{}", metadata.mtime(), metadata.mtime_nsec())
}

#[cfg(windows)]
fn platform_modified(metadata: &fs::Metadata) -> String {
    use std::os::windows::fs::MetadataExt;
    metadata.last_write_time().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostic_volume_groups_numeric_file_identities_by_device_only() {
        let volume = diagnostic_volume("12:34").unwrap();
        assert_eq!(diagnostic_volume("12:987"), Some(volume));
        assert_ne!(diagnostic_volume("13:34").unwrap(), volume);
        for invalid in [
            "",
            "missing",
            ":123",
            "12:",
            "+12:34",
            "12:-34",
            "12:34:56",
            "18446744073709551616:34",
            "12:18446744073709551616",
        ] {
            assert_eq!(diagnostic_volume(invalid), None);
        }
        #[cfg(windows)]
        assert_eq!(diagnostic_volume("4294967296:34"), None);
    }

    #[test]
    fn revision_id_preserves_v2_cache_keys() {
        let observation = FileObservation {
            canonical_path: PathBuf::from("photo.hif"),
            file_identity: "file-123".into(),
            size_bytes: 1024,
            modified_at_ms: 123456,
            modified: "123.456".into(),
        };
        // Windows hashes UTF-16LE path units, Unix hashes raw path bytes.
        let expected = if cfg!(windows) {
            "512c4db86d5c7e7d21705e674de75bfb4c67edd6d5a6eb395f00582ce9f71c52"
        } else {
            "dfed6fcaebfeea9619ab119e78dccbf5203917cb08ed10000e998a73821a717c"
        };
        assert_eq!(observation.revision_id(), expected);
    }

    #[test]
    fn hard_links_share_file_identity() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("source.jpg");
        let link = directory.path().join("linked.jpg");
        fs::write(&path, b"source").unwrap();
        fs::hard_link(&path, &link).unwrap();

        let source = observe_file(&path).unwrap();
        let linked = observe_file(&link).unwrap();

        assert_ne!(source.canonical_path, linked.canonical_path);
        assert_eq!(source.file_identity, linked.file_identity);
        assert_eq!(source.size_bytes, 6);
        assert_eq!(source.modified, linked.modified);
    }
}
