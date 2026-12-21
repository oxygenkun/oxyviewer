//! The entire helper owns exactly one verified file. No filesystem path or
//! user-provided URL reaches loadfile. Registration can outlive the Mpv handle,
//! so the callbacks use process-lifetime storage and never borrow the caller.
use libmpv2::Mpv;
use libmpv2_sys as sys;
use std::{
    ffi::{CStr, c_char, c_void},
    fs::File,
    io::{Read, Seek, SeekFrom},
    ptr,
    sync::Mutex,
};

static SOURCE: Mutex<Option<File>> = Mutex::new(None);
pub const URL: &str = "oxyclip://selected";

pub fn register(mpv: &Mpv, file: File) -> libmpv2::Result<()> {
    *SOURCE.lock().unwrap() = Some(file);
    // SAFETY: the protocol name and callbacks are static. No borrowed state.
    let result = unsafe {
        sys::mpv_stream_cb_add_ro(
            mpv.ctx.as_ptr(),
            c"oxyclip".as_ptr(),
            ptr::null_mut(),
            Some(open),
        )
    };
    if result < 0 {
        return Err(libmpv2::Error::Raw(result));
    }
    Ok(())
}

unsafe extern "C" fn open(
    _: *mut c_void,
    uri: *mut c_char,
    info: *mut sys::mpv_stream_cb_info,
) -> i32 {
    // SAFETY: libmpv supplies a NUL-terminated URI and a writable info slot.
    if unsafe { CStr::from_ptr(uri) }.to_bytes() != URL.as_bytes() {
        return libmpv2::mpv_error::LoadingFailed;
    }
    let Some(file) = SOURCE.lock().ok().and_then(|mut source| source.take()) else {
        return libmpv2::mpv_error::LoadingFailed;
    };
    let cookie = Box::into_raw(Box::new(file)).cast();
    // SAFETY: libmpv owns the cookie until exactly one close callback.
    unsafe {
        info.write(sys::mpv_stream_cb_info {
            cookie,
            read_fn: Some(read),
            seek_fn: Some(seek),
            size_fn: Some(size),
            close_fn: Some(close),
            cancel_fn: None,
        });
    }
    0
}

unsafe extern "C" fn read(cookie: *mut c_void, buf: *mut c_char, n: u64) -> i64 {
    if n == 0 {
        return 0;
    }
    let count = n.min(1024 * 1024) as usize;
    // SAFETY: the cookie is live through close. libmpv gives us n writable
    // bytes. Initialize them before exposing a Rust slice to Read.
    let (mut file, bytes) = unsafe {
        buf.write_bytes(0, count);
        (
            &*cookie.cast::<File>(),
            std::slice::from_raw_parts_mut(buf.cast::<u8>(), count),
        )
    };
    file.read(bytes).map_or(-1, |read| read as i64)
}

unsafe extern "C" fn seek(cookie: *mut c_void, offset: i64) -> i64 {
    if offset < 0 {
        return -1;
    }
    // SAFETY: the stream cookie is valid until close.
    let mut file = unsafe { &*cookie.cast::<File>() };
    file.seek(SeekFrom::Start(offset as u64))
        .map_or(-1, |pos| pos as i64)
}

unsafe extern "C" fn size(cookie: *mut c_void) -> i64 {
    // SAFETY: the stream cookie is valid until close.
    unsafe { &*cookie.cast::<File>() }
        .metadata()
        .map_or(-1, |meta| meta.len() as i64)
}

unsafe extern "C" fn close(cookie: *mut c_void) {
    // SAFETY: the unique allocation from open is no longer used by libmpv.
    drop(unsafe { Box::from_raw(cookie.cast::<File>()) });
}
