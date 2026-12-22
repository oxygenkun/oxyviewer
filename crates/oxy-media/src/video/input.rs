//! Each mpv core can open its own validated handle once. Concurrent posters
//! and playback cannot consume each other's streams.
use super::mpv::{Mpv, StreamInfo};
use std::{
    ffi::{CStr, c_char, c_void},
    fs::File,
    io,
    io::{Read, Seek, SeekFrom},
    ptr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

pub(super) type Source = Mutex<Option<Stream>>;

pub(super) struct Stream {
    pub file: File,
    pub size: u64,
    pub cancelled: Arc<AtomicBool>,
}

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
    let Some(stream) = source.lock().ok().and_then(|mut source| source.take()) else {
        return -13;
    };
    let cookie = Box::into_raw(Box::new(stream)).cast();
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
    // A blocking read owns its handle until it returns. A superseded clip
    // must not start another network read while mpv processes the stop.
    // SAFETY: the stream cookie is valid until close.
    let stream = unsafe { &*cookie.cast::<Stream>() };
    if stream.cancelled.load(Ordering::Acquire) {
        return -1;
    }
    let count = n.min(1024 * 1024) as usize;
    // SAFETY: the cookie is live through close. libmpv gives us n writable
    // bytes. Initialize them before exposing a Rust slice to Read.
    let bytes = unsafe {
        buf.write_bytes(0, count);
        std::slice::from_raw_parts_mut(buf.cast::<u8>(), count)
    };
    (&stream.file).read(bytes).map_or(-1, |read| read as i64)
}

unsafe extern "C" fn seek(cookie: *mut c_void, offset: i64) -> i64 {
    if offset < 0 {
        return -1;
    }
    // SAFETY: the stream cookie is valid until close.
    let stream = unsafe { &*cookie.cast::<Stream>() };
    if stream.cancelled.load(Ordering::Acquire) {
        return -1;
    }
    (&stream.file)
        .seek(SeekFrom::Start(offset as u64))
        .map_or(-1, |pos| pos as i64)
}

unsafe extern "C" fn size(cookie: *mut c_void) -> i64 {
    // SAFETY: the stream cookie is valid until close.
    // The size was obtained from this same validated file handle.
    unsafe { (*cookie.cast::<Stream>()).size as i64 }
}

unsafe extern "C" fn close(cookie: *mut c_void) {
    // SAFETY: the unique allocation from open is no longer used by libmpv.
    drop(unsafe { Box::from_raw(cookie.cast::<Stream>()) });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelled_stream_refuses_further_io() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("clip");
        std::fs::write(&path, b"frames").unwrap();
        let mut stream = Stream {
            file: File::open(path).unwrap(),
            size: 6,
            cancelled: Arc::new(AtomicBool::new(false)),
        };
        let cookie = ptr::from_mut(&mut stream).cast();
        let mut byte = 0;
        // SAFETY: the cookie and one-byte destination live for every callback.
        unsafe {
            assert_eq!(size(cookie), 6);
            assert_eq!(seek(cookie, 1), 1);
            assert_eq!(read(cookie, &mut byte, 1), 1);
            assert_eq!(byte as u8, b'r');
            stream.cancelled.store(true, Ordering::Release);
            assert_eq!(read(cookie, &mut byte, 1), -1);
            assert_eq!(seek(cookie, 0), -1);
        }
        assert_eq!(stream.file.stream_position().unwrap(), 2);
    }
}
