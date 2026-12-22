//! Each mpv core can open its own validated handle once. Concurrent posters
//! and playback cannot consume each other's streams.
use super::mpv::{Mpv, StreamInfo};
use std::{
    ffi::{CStr, c_char, c_void},
    fs::File,
    io,
    io::{Read, Seek, SeekFrom},
    ptr,
    sync::Mutex,
};

pub(super) type Source = Mutex<Option<File>>;
pub(super) const URL: &CStr = c"oxyclip://selected";

pub(super) fn register(mpv: &Mpv) -> io::Result<()> {
    // SAFETY: the source has a stable allocation owned by this core through
    // terminate_destroy. Only the callback can take the file, under the lock.
    let result = unsafe {
        (mpv.api.stream_cb_add_ro)(
            mpv.ctx.as_ptr(),
            c"oxyclip".as_ptr(),
            ptr::from_ref(&*mpv.source).cast_mut().cast(),
            open,
        )
    };
    if result < 0 {
        return Err(io::Error::other(format!(
            "Cannot register video input: {result}"
        )));
    }
    Ok(())
}

unsafe extern "C" fn open(data: *mut c_void, uri: *mut c_char, info: *mut StreamInfo) -> i32 {
    // SAFETY: libmpv supplies a NUL-terminated URI and a writable info slot.
    if unsafe { CStr::from_ptr(uri) } != URL {
        return -13;
    }
    // SAFETY: the registered pointer stays valid until the core stops.
    let source = unsafe { &*data.cast::<Source>() };
    let Some(file) = source.lock().ok().and_then(|mut source| source.take()) else {
        return -13;
    };
    let cookie = Box::into_raw(Box::new(file)).cast();
    // SAFETY: libmpv owns the cookie until exactly one close callback.
    unsafe {
        info.write(StreamInfo {
            cookie,
            read_fn: read,
            seek_fn: seek,
            size_fn: size,
            close_fn: close,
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
