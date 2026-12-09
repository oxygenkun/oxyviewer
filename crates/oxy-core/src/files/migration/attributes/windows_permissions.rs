use std::{fs, io, os::windows::ffi::OsStrExt, path::Path};
use windows::{
    Win32::{
        Foundation::{HLOCAL, LocalFree},
        Security::{
            Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
            },
            DACL_SECURITY_INFORMATION, GetFileSecurityW, OWNER_SECURITY_INFORMATION,
            PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES,
            SetFileSecurityW,
        },
        Storage::FileSystem::CreateDirectoryW,
    },
    core::{PCWSTR, w},
};

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

pub(in super::super) fn create_private_directory(path: &Path) -> io::Result<()> {
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: The SDDL is static. Windows returns a LocalAlloc descriptor.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            w!("D:P(A;OICI;FA;;;OW)(A;OICI;FA;;;SY)"),
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )
    }
    .map_err(io::Error::other)?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        ..Default::default()
    };
    let path = wide(path);
    // SAFETY: The path and descriptor remain live through CreateDirectoryW.
    let created = unsafe { CreateDirectoryW(PCWSTR(path.as_ptr()), Some(&attributes)) };
    // SAFETY: The descriptor was allocated by the conversion call above.
    let _ = unsafe { LocalFree(Some(HLOCAL(descriptor.0))) };
    created.map_err(io::Error::other)
}

pub(in super::super) fn preserve_permissions(
    source: &Path,
    target: &Path,
    metadata: &fs::Metadata,
) -> io::Result<()> {
    let source = wide(source);
    let target_wide = wide(target);
    let information = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
    let mut size = 0;
    // SAFETY: A null descriptor with size zero queries the buffer length.
    let _ = unsafe { GetFileSecurityW(PCWSTR(source.as_ptr()), information.0, None, 0, &mut size) };
    if size == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut buffer = vec![0usize; (size as usize).div_ceil(std::mem::size_of::<usize>())];
    let descriptor = PSECURITY_DESCRIPTOR(buffer.as_mut_ptr().cast());
    // SAFETY: The descriptor is backed by an aligned buffer large enough for the reported size.
    if !unsafe {
        GetFileSecurityW(
            PCWSTR(source.as_ptr()),
            information.0,
            Some(descriptor),
            size,
            &mut size,
        )
    }
    .as_bool()
    {
        return Err(io::Error::last_os_error());
    }
    fs::set_permissions(target, metadata.permissions())?;
    // SAFETY: GetFileSecurityW initialized the descriptor. Protect the copied DACL from
    // unrelated access rules inherited from the destination parent.
    if !unsafe {
        SetFileSecurityW(
            PCWSTR(target_wide.as_ptr()),
            information | PROTECTED_DACL_SECURITY_INFORMATION,
            descriptor,
        )
    }
    .as_bool()
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
