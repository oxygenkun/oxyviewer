//! Copies verify the ordinary file stream. Keep additional data on the source
//! when the transfer cannot preserve and verify it.
use std::{io, path::Path};

pub(super) fn require_plain_data(path: &Path) -> io::Result<()> {
    if has_extra_data(path)? {
        return Err(io::Error::other(format!(
            "Cannot verify additional filesystem data on {}",
            path.display()
        )));
    }
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn has_extra_data(path: &Path) -> io::Result<bool> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt, ptr};
    let path = CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: A null list with size zero queries the byte count only. The
    // argument remains valid for the call and links are never followed.
    #[cfg(target_os = "linux")]
    let length = unsafe { libc::llistxattr(path.as_ptr(), ptr::null_mut(), 0) };
    #[cfg(target_os = "macos")]
    let length =
        unsafe { libc::listxattr(path.as_ptr(), ptr::null_mut(), 0, libc::XATTR_NOFOLLOW) };
    if length >= 0 {
        if length > 0 {
            return Ok(true);
        }
        #[cfg(target_os = "macos")]
        {
            // SAFETY: CHECK only inspects the source and accepts null destination/state.
            let result = unsafe {
                libc::copyfile(
                    path.as_ptr(),
                    ptr::null(),
                    ptr::null_mut(),
                    libc::COPYFILE_CHECK | libc::COPYFILE_ACL | libc::COPYFILE_NOFOLLOW_SRC,
                )
            };
            if result < 0 {
                return Err(io::Error::last_os_error());
            }
            return Ok(result != 0);
        }
        #[cfg(target_os = "linux")]
        return Ok(false);
    }
    let error = io::Error::last_os_error();
    if error.kind() == io::ErrorKind::Unsupported {
        Ok(false)
    } else {
        Err(error)
    }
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
