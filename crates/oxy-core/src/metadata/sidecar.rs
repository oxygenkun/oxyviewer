//! Serialize mutations of an adjacent XMP, including the read used to merge
//! managed keywords. A file lock on the XMP itself would follow the old inode
//! after atomic replacement, and there may be no XMP yet.
use super::{
    MetadataError, MetadataFacade, MetadataReader, NativeMetadataReader, apply_sidecar, patch_xml,
    serialize_xmp, stable_bytes_digest, types::MetadataPatch, validate_patch,
    write_sidecar_atomically,
};
use crate::files::sidecar_path;
use oxy_media::types::EditableMetadata;
use parking_lot::{Mutex, MutexGuard};
use std::{
    fs::{self, File, TryLockError},
    io::ErrorKind,
    path::{Path, PathBuf},
    time::Duration,
};

// Bound the number of lock files per profile. Collisions only serialize work.
const STRIPES: usize = 1024;
static LOCAL: [Mutex<()>; STRIPES] = [const { Mutex::new(()) }; STRIPES];
const RETRY: Duration = Duration::from_millis(10);

fn stripe(destination: &Path) -> std::io::Result<usize> {
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    // Canonicalize the parent only. The directory entry replaced by persist
    // has the same key before and after its first creation.
    let key = parent
        .canonicalize()?
        .join(destination.file_name().ok_or(ErrorKind::InvalidInput)?);
    #[cfg(any(windows, target_os = "macos"))]
    let key = PathBuf::from(key.to_string_lossy().to_lowercase());
    Ok(stable_bytes_digest(key.as_os_str().as_encoded_bytes()) as usize % STRIPES)
}

fn lock_profile(
    dir: &Path,
    index: usize,
    cancelled: &impl Fn() -> bool,
) -> Result<File, MetadataError> {
    fs::create_dir_all(dir)?;
    let file = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join(format!("{index}.lock")))?;
    while !cancelled() {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) => std::thread::sleep(RETRY),
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
    }
    Err(MetadataError::EditCancelled)
}

pub(crate) struct SidecarEdit<'a> {
    facade: &'a MetadataFacade,
    asset: &'a Path,
    destination: PathBuf,
    original: Option<Vec<u8>>,
    seed: Option<String>,
    _profile: Option<File>,
    _local: MutexGuard<'static, ()>,
}

impl MetadataFacade {
    pub(crate) fn edit_sidecar<'a>(
        &'a self,
        asset: &'a Path,
        cancelled: impl Fn() -> bool,
    ) -> Result<SidecarEdit<'a>, MetadataError> {
        if oxy_media::video::is_video_candidate(asset) {
            return Err(MetadataError::VideoReadOnly);
        }
        let destination = sidecar_path(asset);
        let index = stripe(&destination)?;
        let local = loop {
            if cancelled() {
                return Err(MetadataError::EditCancelled);
            }
            if let Some(lock) = LOCAL[index].try_lock_for(RETRY) {
                break lock;
            }
        };
        let profile = self
            .sidecar_locks
            .as_ref()
            .map(|dir| lock_profile(dir, index, &cancelled))
            .transpose()?;
        if cancelled() {
            return Err(MetadataError::EditCancelled);
        }
        let original = match fs::read(&destination) {
            Ok(xml) => Some(xml),
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        Ok(SidecarEdit {
            facade: self,
            asset,
            destination,
            original,
            seed: None,
            _profile: profile,
            _local: local,
        })
    }
}

impl SidecarEdit<'_> {
    fn original_xml(&self) -> Result<Option<&str>, MetadataError> {
        self.original
            .as_deref()
            .map(std::str::from_utf8)
            .transpose()
            .map_err(|error| std::io::Error::new(ErrorKind::InvalidData, error).into())
    }

    pub(crate) fn current(&mut self) -> Result<EditableMetadata, MetadataError> {
        let native = NativeMetadataReader
            .read(self.asset, None)
            .map_err(Into::into);
        Ok(match self.original_xml()? {
            Some(xml) => apply_sidecar(native, xml)?,
            None => {
                let document = native?;
                // Use the same embedded observation for merge and initial XMP.
                self.seed = Some(serialize_xmp(&document.editable));
                document
            }
        }
        .editable)
    }

    pub(crate) fn patch(&self, patch: &MetadataPatch) -> Result<PathBuf, MetadataError> {
        validate_patch(patch)?;
        let xml = self.original_xml()?.or(self.seed.as_deref()).map_or_else(
            || {
                let embedded = NativeMetadataReader
                    .read(self.asset, None)
                    .map_or_default(|document| document.editable);
                serialize_xmp(&embedded)
            },
            str::to_owned,
        );
        self.write(&patch_xml(xml, patch)?)
    }

    pub(super) fn write(&self, xml: &str) -> Result<PathBuf, MetadataError> {
        write_sidecar_atomically(&self.destination, xml, self.original.as_deref())?;
        self.facade.invalidate_summary_path(self.asset);
        Ok(self.destination.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metadata::provider::ProviderManager;

    #[test]
    fn external_changes_and_first_creation_are_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.jpg");
        let destination = sidecar_path(&path);
        let metadata = MetadataFacade::default();
        let edit = metadata.edit_sidecar(&path, || false).unwrap();
        fs::write(&destination, "old").unwrap();
        assert!(edit.write("ours").is_err());
        assert_eq!(fs::read_to_string(&destination).unwrap(), "old");
        drop(edit);

        let edit = metadata.edit_sidecar(&path, || false).unwrap();
        fs::write(&destination, "new").unwrap();
        assert!(matches!(
            edit.write("ours"),
            Err(MetadataError::SidecarChanged(_))
        ));
        assert_eq!(fs::read_to_string(&destination).unwrap(), "new");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn profile_lock_survives_xmp_replacement_and_wait_is_cancellable() {
        const CHILD: &str = "OXY_XMP_TEST_PROFILE";
        if let Some(root) = std::env::var_os(CHILD) {
            let root = PathBuf::from(root);
            let metadata = ProviderManager::load(root.join("profile")).facade();
            let attempts = std::cell::Cell::new(0);
            // A fresh process has an independent local mutex. Only the
            // profile lock can prevent it from acquiring the same XMP.
            let asset = root.join("a.arw");
            let result = metadata.edit_sidecar(&asset, || {
                attempts.set(attempts.get() + 1);
                attempts.get() > 3
            });
            assert!(matches!(result, Err(MetadataError::EditCancelled)));
            fs::write(root.join("cancelled"), []).unwrap();
            return;
        }

        let dir = tempfile::tempdir().unwrap();
        let metadata = ProviderManager::load(dir.path().join("profile")).facade();
        let path = dir.path().join("a.jpg");
        let destination = sidecar_path(&path);
        fs::write(&destination, "old").unwrap();
        let edit = metadata.edit_sidecar(&path, || false).unwrap();
        edit.write("replaced").unwrap();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "metadata::sidecar::tests::profile_lock_survives_xmp_replacement_and_wait_is_cancellable"])
            .env(CHILD, dir.path())
            .output()
            .unwrap();
        assert!(child.status.success(), "{child:?}");
        assert!(dir.path().join("cancelled").exists());
        drop(edit);
        assert!(metadata.edit_sidecar(&path, || false).is_ok());
    }
}
