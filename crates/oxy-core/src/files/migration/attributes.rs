//! Copies verify the ordinary file stream. Keep additional data on the source
//! when the transfer cannot preserve and verify it.
use std::{io, path::Path};

fn unverifiable(path: &Path) -> io::Error {
    io::Error::other(format!(
        "Cannot verify additional filesystem data on {}",
        path.display()
    ))
}

#[cfg(not(target_os = "macos"))]
pub(super) fn check_data(path: &Path, _destination: Option<&Path>) -> io::Result<()> {
    if has_extra_data(path)? {
        return Err(unverifiable(path));
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn has_extra_data(path: &Path) -> io::Result<bool> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt, ptr};
    let path = CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: A null list with size zero queries only the byte count. The
    // argument remains valid for the call and links are never followed.
    let length = unsafe { libc::llistxattr(path.as_ptr(), ptr::null_mut(), 0) };
    if length >= 0 {
        return Ok(length > 0);
    }
    let error = io::Error::last_os_error();
    if error.kind() == io::ErrorKind::Unsupported {
        Ok(false)
    } else {
        Err(error)
    }
}

// macOS can supply its own provenance on new files. Never write or remove
// this attribute. A source carrying it can only be published if the OS has
// independently put the exact same bytes on the corresponding staged item.
#[cfg(target_os = "macos")]
fn provenance(path: &Path) -> io::Result<Option<Vec<u8>>> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt, ptr};
    const NAME: &str = "com.apple.provenance";
    let raw = CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: CHECK inspects only the source with a null destination and state.
    let acl = unsafe {
        libc::copyfile(
            raw.as_ptr(),
            ptr::null(),
            ptr::null_mut(),
            libc::COPYFILE_CHECK | libc::COPYFILE_ACL | libc::COPYFILE_NOFOLLOW_SRC,
        )
    };
    if acl < 0 {
        return Err(io::Error::last_os_error());
    }
    if acl != 0 {
        return Err(unverifiable(path));
    }
    let mut names = match xattr::list(path) {
        Ok(names) => names,
        Err(e) if e.kind() == io::ErrorKind::Unsupported => return Ok(None),
        Err(e) => return Err(e),
    };
    let Some(name) = names.next() else {
        return Ok(None);
    };
    if name != NAME || names.next().is_some() {
        return Err(unverifiable(path));
    }
    let value = xattr::get(path, NAME)?
        .filter(|v| !v.is_empty())
        .ok_or_else(|| unverifiable(path))?;
    Ok(Some(value))
}

#[cfg(target_os = "macos")]
pub(super) fn check_data(path: &Path, destination: Option<&Path>) -> io::Result<()> {
    let source = provenance(path)?;
    if let Some(target) = destination
        && !preserved(source.as_deref(), provenance(target)?.as_deref())
    {
        return Err(unverifiable(path));
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn preserved(source: Option<&[u8]>, destination: Option<&[u8]>) -> bool {
    source.is_none() || source == destination
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn provenance_may_be_added_by_the_os_but_must_not_change_or_disappear() {
    assert!(preserved(None, Some(b"os")));
    assert!(preserved(Some(b"os"), Some(b"os")));
    assert!(!preserved(Some(b"os"), None));
    assert!(!preserved(Some(b"os"), Some(b"other")));
}

#[cfg(unix)]
pub(super) fn preserve_permissions(
    _source: &Path,
    target: &Path,
    source: &std::fs::Metadata,
) -> io::Result<()> {
    use std::fs;
    use std::os::unix::fs::{MetadataExt, chown};
    let current = fs::symlink_metadata(target)?;
    if source.uid() != current.uid() || source.gid() != current.gid() {
        chown(target, Some(source.uid()), Some(source.gid()))?;
    }
    fs::set_permissions(target, source.permissions())
}

#[cfg(windows)]
mod windows_permissions;
#[cfg(windows)]
pub(super) use windows_permissions::{create_private_directory, preserve_permissions};

#[cfg(windows)]
fn has_extra_data(path: &Path) -> io::Result<bool> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        Win32::{
            Foundation::{ERROR_HANDLE_EOF, ERROR_INVALID_PARAMETER, HANDLE},
            Storage::FileSystem::{
                FindClose, FindFirstStreamW, FindNextStreamW, FindStreamInfoStandard,
                WIN32_FIND_STREAM_DATA,
            },
        },
        core::PCWSTR,
    };
    struct StreamSearch(HANDLE);
    impl Drop for StreamSearch {
        fn drop(&mut self) {
            // SAFETY: Only a successful stream search constructs this guard.
            let _ = unsafe { FindClose(self.0) };
        }
    }
    let path = path
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect::<Vec<_>>();
    let mut data = WIN32_FIND_STREAM_DATA::default();
    let output = std::ptr::from_mut(&mut data).cast();
    // SAFETY: The path is terminated and the output has the standard
    // stream-info layout for both find calls.
    let search = match unsafe {
        FindFirstStreamW(PCWSTR(path.as_ptr()), FindStreamInfoStandard, output, None)
    } {
        Ok(handle) => StreamSearch(handle),
        Err(error)
            if [
                ERROR_HANDLE_EOF.to_hresult(),
                ERROR_INVALID_PARAMETER.to_hresult(),
            ]
            .contains(&error.code()) =>
        {
            return Ok(false);
        }
        Err(error) => return Err(io::Error::other(error)),
    };
    let default_stream = b"::$DATA\0";
    if !default_stream
        .iter()
        .copied()
        .map(u16::from)
        .eq(data.cStreamName[..default_stream.len()].iter().copied())
    {
        return Ok(true);
    }
    // SAFETY: The guard keeps the stream search open and output points at the
    // same writable data structure.
    match unsafe { FindNextStreamW(search.0, output) } {
        Ok(()) => Ok(true),
        Err(error) if error.code() == ERROR_HANDLE_EOF.to_hresult() => Ok(false),
        Err(error) => Err(io::Error::other(error)),
    }
}
