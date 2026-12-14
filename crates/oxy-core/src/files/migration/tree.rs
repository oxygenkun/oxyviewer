use super::super::{FileObservation, observe_file};
use crate::library::types::{RelocationEntry, RelocationMatch};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, FileTimes},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

const BUFFER_SIZE: usize = 256 * 1024;

#[derive(Default)]
pub(super) struct Tree {
    directories: BTreeSet<PathBuf>,
    files: BTreeMap<PathBuf, Entry>,
}

struct Entry {
    source: FileObservation,
    verified: Option<VerifiedCopy>,
}

struct VerifiedCopy {
    digest: [u8; 32],
    destination: FileObservation,
    content_checked: bool,
}

impl Tree {
    pub(super) fn scan(
        root: &Path,
        mut checkpoint: impl FnMut() -> io::Result<()>,
    ) -> io::Result<Self> {
        let root_metadata = plain_metadata(root)?;
        if !root_metadata.is_dir() || root.canonicalize()? != root {
            return Err(changed(root));
        }
        let mut tree = Self::default();
        let mut pending = vec![PathBuf::new()];
        while let Some(directory) = pending.pop() {
            checkpoint()?;
            let path = root.join(&directory);
            if !directory.as_os_str().is_empty() && path.canonicalize()? != path {
                return Err(changed(&path));
            }
            for item in fs::read_dir(path)? {
                checkpoint()?;
                let item = item?;
                let path = item.path();
                if super::is_workspace_entry(&item.file_name()) {
                    return Err(io::Error::other(format!(
                        "Inspect the previous migration files before migrating this folder: {}",
                        path.display()
                    )));
                }
                let metadata = plain_metadata(&path)?;
                if item.file_name().to_str().is_none() || !same_volume(&root_metadata, &metadata) {
                    return Err(io::Error::other(format!(
                        "Cannot migrate a non-Unicode name or a mounted filesystem: {}",
                        path.display()
                    )));
                }
                let relative = directory.join(item.file_name());
                if metadata.is_dir() {
                    pending.push(relative);
                } else if metadata.is_file() {
                    tree.files.insert(
                        relative,
                        Entry {
                            source: observe_plain(&path)?,
                            verified: None,
                        },
                    );
                } else {
                    return Err(io::Error::other(format!(
                        "Unsupported file type: {}",
                        path.display()
                    )));
                }
            }
            tree.directories.insert(directory);
        }
        Ok(tree)
    }

    pub(super) fn bytes(&self) -> u64 {
        self.files.values().fold(0, |total, entry| {
            total.saturating_add(entry.source.size_bytes)
        })
    }

    pub(super) fn copy(
        &mut self,
        source: &Path,
        staging: &Path,
        mut progress: impl FnMut(u64) -> io::Result<()>,
    ) -> io::Result<()> {
        self.create_directories(staging)?;
        let mut copied = 0u64;
        for (relative, entry) in &mut self.files {
            let mut checkpoint = || progress(copied);
            let from = source.join(relative);
            match copy_file(&from, &staging.join(relative), &mut checkpoint) {
                Ok((observed, verified)) => {
                    entry.source = observed;
                    entry.verified = Some(verified);
                    copied = copied.saturating_add(entry.source.size_bytes);
                    progress(copied)?;
                }
                // A file can be renamed or removed by the user during copy.
                // The final scan decides whether it still belongs in the tree.
                Err(error) if error.kind() == io::ErrorKind::NotFound && !from.exists() => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    pub(super) fn reconcile(
        self,
        source: &Path,
        staging: &Path,
        mut checkpoint: impl FnMut() -> io::Result<()>,
    ) -> io::Result<Self> {
        let mut current = Self::scan(source, &mut checkpoint)?;
        for (relative, old) in self.files {
            let Some(verified) = old.verified else {
                continue;
            };
            let path = staging.join(&relative);
            let destination = observe_plain(&path)?;
            if destination != verified.destination {
                return Err(changed(&path));
            }
            match current.files.get_mut(&relative) {
                Some(now) if now.source == old.source => now.verified = Some(verified),
                _ => fs::remove_file(path)?,
            }
        }
        for relative in self
            .directories
            .iter()
            .rev()
            .filter(|path| !current.directories.contains(*path))
        {
            fs::remove_dir(staging.join(relative))?;
        }
        current.create_directories(staging)?;
        for (relative, entry) in &mut current.files {
            if entry.verified.is_none() {
                let (observed, verified) = copy_file(
                    &source.join(relative),
                    &staging.join(relative),
                    &mut checkpoint,
                )?;
                entry.source = observed;
                entry.verified = Some(verified);
            }
        }
        Ok(current)
    }

    fn create_directories(&self, staging: &Path) -> io::Result<()> {
        for relative in &self.directories {
            let path = staging.join(relative);
            match fs::create_dir(&path) {
                Ok(()) => {}
                Err(error)
                    if error.kind() == io::ErrorKind::AlreadyExists
                        && plain_metadata(&path)?.is_dir() => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    pub(super) fn sync_directories(&self, staging: &Path) -> io::Result<()> {
        for relative in self.directories.iter().rev() {
            sync_directory(&staging.join(relative))?;
        }
        Ok(())
    }

    pub(super) fn preserve_directory_permissions(
        &self,
        source: &Path,
        staging: &Path,
    ) -> io::Result<()> {
        for relative in self.directories.iter().rev() {
            let (from, to) = if relative.as_os_str().is_empty() {
                (source.to_owned(), staging.to_owned())
            } else {
                (source.join(relative), staging.join(relative))
            };
            super::attributes::check_data(&from, Some(&to))?;
            super::attributes::preserve_permissions(&from, &to, &plain_metadata(&from)?)?;
        }
        Ok(())
    }

    pub(super) fn validate_source_attributes(
        &self,
        source: &Path,
        staging: Option<&Path>,
        mut checkpoint: impl FnMut() -> io::Result<()>,
    ) -> io::Result<()> {
        for relative in self.directories.iter().chain(self.files.keys()) {
            checkpoint()?;
            let path = if relative.as_os_str().is_empty() {
                source.to_owned()
            } else {
                source.join(relative)
            };
            let target = staging.map(|root| {
                if relative.as_os_str().is_empty() {
                    root.to_owned()
                } else {
                    root.join(relative)
                }
            });
            super::attributes::check_data(&path, target.as_deref())?;
        }
        Ok(())
    }

    pub(super) fn verify_moved_source(&self, recovery: &Path, staging: &Path) -> io::Result<()> {
        let observed = Self::scan(recovery, || Ok(()))?;
        if observed.directories != self.directories || observed.files.len() != self.files.len() {
            return Err(changed(recovery));
        }
        for ((relative, original), (current_path, now)) in self.files.iter().zip(&observed.files) {
            if relative != current_path || !same_object(&now.source, &original.source) {
                return Err(changed(&now.source.canonical_path));
            }
        }
        observed.validate_source_attributes(recovery, Some(staging), || Ok(()))
    }

    pub(super) fn verify_staged_contents(
        &mut self,
        staging: &Path,
        mut checkpoint: impl FnMut() -> io::Result<()>,
    ) -> io::Result<()> {
        for (relative, entry) in &mut self.files {
            checkpoint()?;
            let path = staging.join(relative);
            let copy = entry.verified.as_mut().ok_or_else(|| changed(&path))?;
            if !copy.content_checked {
                if hash_file(&path, &mut checkpoint)? != copy.digest
                    || observe_plain(&path)? != copy.destination
                {
                    return Err(changed(&path));
                }
                copy.content_checked = true;
            }
        }
        Ok(())
    }

    pub(super) fn source_matches(
        &self,
        source: &Path,
        checkpoint: impl FnMut() -> io::Result<()>,
    ) -> io::Result<bool> {
        let observed = Self::scan(source, checkpoint)?;
        Ok(observed.directories == self.directories
            && observed.files.len() == self.files.len()
            && self
                .files
                .iter()
                .zip(&observed.files)
                .all(|((path, old), (new_path, entry))| {
                    path == new_path && old.source == entry.source
                }))
    }

    pub(super) fn verify_staged_tree(
        &self,
        staging: &Path,
        mut checkpoint: impl FnMut() -> io::Result<()>,
    ) -> io::Result<()> {
        let observed = Self::scan(staging, &mut checkpoint)?;
        if observed.directories != self.directories || observed.files.len() != self.files.len() {
            return Err(changed(staging));
        }
        for ((relative, original), (current_path, now)) in self.files.iter().zip(&observed.files) {
            let copy = verified(original)?;
            if relative != current_path || !copy.content_checked || now.source != copy.destination {
                return Err(changed(&now.source.canonical_path));
            }
        }
        Ok(())
    }

    pub(super) fn relocations(
        &self,
        source: &Path,
        destination: &Path,
    ) -> io::Result<Vec<RelocationEntry>> {
        self.files
            .iter()
            .map(|(relative, entry)| {
                let new_path = destination.join(relative);
                let observed = observe_plain(&new_path)?;
                if !same_object(&observed, &verified(entry)?.destination) {
                    return Err(changed(&new_path));
                }
                Ok(RelocationEntry {
                    old_path: source.join(relative),
                    new_path,
                    status: RelocationMatch::Verified,
                    old_identity_revision: Some(entry.source.revision_id()),
                    new_identity_revision: Some(observed.revision_id()),
                })
            })
            .collect()
    }
}

fn verified(entry: &Entry) -> io::Result<&VerifiedCopy> {
    entry
        .verified
        .as_ref()
        .ok_or_else(|| changed(&entry.source.canonical_path))
}

fn copy_file(
    source: &Path,
    destination: &Path,
    mut checkpoint: impl FnMut() -> io::Result<()>,
) -> io::Result<(FileObservation, VerifiedCopy)> {
    let parent = destination.parent().ok_or_else(|| changed(destination))?;
    if parent.canonicalize()? != parent {
        return Err(changed(parent));
    }
    for _ in 0..3 {
        checkpoint()?;
        let before = observe_plain(source)?;
        let mut input = File::open(source)?;
        let metadata = input.metadata()?;
        let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
        let mut buffer = vec![0; BUFFER_SIZE];
        let mut hasher = Sha256::new();
        loop {
            checkpoint()?;
            let length = input.read(&mut buffer)?;
            if length == 0 {
                break;
            }
            hasher.update(&buffer[..length]);
            temporary.write_all(&buffer[..length])?;
        }
        if observe_plain(source)? != before
            || temporary.as_file().metadata()?.len() != before.size_bytes
        {
            continue;
        }
        let digest = hasher.finalize().into();
        let mut times = FileTimes::new().set_modified(metadata.modified()?);
        if let Ok(accessed) = metadata.accessed() {
            times = times.set_accessed(accessed);
        }
        temporary.as_file().set_times(times)?;
        temporary.as_file().sync_all()?;
        temporary
            .persist_noclobber(destination)
            .map_err(|error| error.error)?;
        #[cfg(target_os = "macos")]
        super::attributes::check_data(source, Some(destination))?;
        super::attributes::preserve_permissions(source, destination, &metadata)?;
        let destination = observe_plain(destination)?;
        return Ok((
            before,
            VerifiedCopy {
                digest,
                destination,
                content_checked: false,
            },
        ));
    }
    Err(changed(source))
}

fn hash_file(path: &Path, checkpoint: impl FnMut() -> io::Result<()>) -> io::Result<[u8; 32]> {
    hash_reader(&mut File::open(path)?, checkpoint)
}

fn hash_reader(
    input: &mut File,
    mut checkpoint: impl FnMut() -> io::Result<()>,
) -> io::Result<[u8; 32]> {
    let mut buffer = vec![0; BUFFER_SIZE];
    let mut hasher = Sha256::new();
    loop {
        checkpoint()?;
        let length = input.read(&mut buffer)?;
        if length == 0 {
            return Ok(hasher.finalize().into());
        }
        hasher.update(&buffer[..length]);
    }
}

pub(super) fn plain_metadata(path: &Path) -> io::Result<fs::Metadata> {
    let metadata = fs::symlink_metadata(path)?;
    #[cfg(windows)]
    let redirected = {
        use std::os::windows::fs::MetadataExt;
        use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
    };
    #[cfg(not(windows))]
    let redirected = metadata.file_type().is_symlink();
    if redirected {
        return Err(io::Error::other(format!(
            "Cannot migrate a symbolic link or junction: {}",
            path.display()
        )));
    }
    Ok(metadata)
}

pub(super) fn require_directory_identity(path: &Path, expected: &str) -> io::Result<()> {
    if directory_identity(path)? != expected {
        return Err(changed(path));
    }
    Ok(())
}

pub(super) fn directory_identity(path: &Path) -> io::Result<String> {
    let metadata = plain_metadata(path)?;
    if !metadata.is_dir() || path.canonicalize()? != path {
        return Err(changed(path));
    }
    platform_directory_identity(path, &metadata)
}

#[cfg(unix)]
fn platform_directory_identity(_path: &Path, metadata: &fs::Metadata) -> io::Result<String> {
    use std::os::unix::fs::MetadataExt;
    Ok(format!("{}:{}", metadata.dev(), metadata.ino()))
}

#[cfg(windows)]
fn platform_directory_identity(path: &Path, _metadata: &fs::Metadata) -> io::Result<String> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_FLAG_OPEN_REPARSE_POINT, GetFileInformationByHandle,
        },
    };
    let dir = fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?;
    let mut information = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: The open directory handle and information buffer live through the call.
    unsafe { GetFileInformationByHandle(HANDLE(dir.as_raw_handle()), &mut information) }
        .map_err(io::Error::other)?;
    if information.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(changed(path));
    }
    Ok(format!(
        "{}:{}:{}",
        information.dwVolumeSerialNumber, information.nFileIndexHigh, information.nFileIndexLow
    ))
}

fn observe_plain(path: &Path) -> io::Result<FileObservation> {
    if !plain_metadata(path)?.is_file() {
        return Err(changed(path));
    }
    let observation = observe_file(path)?;
    if observation.canonical_path != path {
        return Err(changed(path));
    }
    Ok(observation)
}

fn same_object(left: &FileObservation, right: &FileObservation) -> bool {
    left.file_identity == right.file_identity
        && left.size_bytes == right.size_bytes
        && left.modified == right.modified
}

fn changed(path: &Path) -> io::Error {
    io::Error::other(format!(
        "File or folder changed during migration: {}",
        path.display()
    ))
}

#[cfg(unix)]
fn same_volume(left: &fs::Metadata, right: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    left.dev() == right.dev()
}

#[cfg(not(unix))]
fn same_volume(_left: &fs::Metadata, _right: &fs::Metadata) -> bool {
    true
}

pub(super) fn require_absent(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("Already exists: {}", path.display()),
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(unix)]
pub(super) fn create_private_directory(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(0o700).create(path)
}

#[cfg(windows)]
pub(super) fn create_private_directory(path: &Path) -> io::Result<()> {
    super::attributes::create_private_directory(path)
}

#[cfg(unix)]
pub(super) fn sync_directory(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

#[cfg(windows)]
pub(super) fn sync_directory(_path: &Path) -> io::Result<()> {
    // Directory renames use MOVEFILE_WRITE_THROUGH. Files are flushed before
    // their directory is published.
    Ok(())
}

#[cfg(windows)]
pub(super) fn rename_exclusive(source: &Path, target: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW},
        core::PCWSTR,
    };
    let wide = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>()
    };
    let source = wide(source);
    let target = wide(target);
    // SAFETY: Both inputs are nul-terminated owned UTF-16 buffers. The call
    // neither retains them nor permits replacement of an existing destination.
    unsafe {
        MoveFileExW(
            PCWSTR(source.as_ptr()),
            PCWSTR(target.as_ptr()),
            MOVEFILE_WRITE_THROUGH,
        )
    }
    .map_err(io::Error::other)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn rename_exclusive(source: &Path, target: &Path) -> io::Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let source = CString::new(source.as_os_str().as_bytes())?;
    let target = CString::new(target.as_os_str().as_bytes())?;
    // SAFETY: Both inputs are nul-terminated owned native strings and stay
    // alive throughout the call. The exclusive flag forbids replacement.
    #[cfg(target_os = "linux")]
    let result = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            source.as_ptr(),
            libc::AT_FDCWD,
            target.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    #[cfg(target_os = "macos")]
    let result = unsafe { libc::renamex_np(source.as_ptr(), target.as_ptr(), libc::RENAME_EXCL) };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}
