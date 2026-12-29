//! Client API 2.6 subset from the pinned mpv client.h, render{,_gl}.h and
//! stream_cb.h. Resolve the whole table once, only on a video worker. No
//! link-time dependency or ambient libmpv search for photo-only installs.
use libloading::Library;
use std::{
    ffi::{CStr, CString, c_char, c_ulong, c_void},
    io,
    path::{Path, PathBuf},
    ptr::{self, NonNull},
    sync::OnceLock,
};

type Handle = *mut c_void;
type Open = unsafe extern "C" fn(Handle, *mut c_char, *mut StreamInfo) -> i32;
type Wake = unsafe extern "C" fn(Handle);

#[repr(C)]
pub(super) struct StreamInfo {
    pub cookie: Handle,
    pub read_fn: unsafe extern "C" fn(Handle, *mut c_char, u64) -> i64,
    pub seek_fn: unsafe extern "C" fn(Handle, i64) -> i64,
    pub size_fn: unsafe extern "C" fn(Handle) -> i64,
    pub close_fn: unsafe extern "C" fn(Handle),
    pub cancel_fn: Option<Wake>,
}

#[repr(C)]
pub(super) struct Param {
    pub kind: i32,
    pub data: Handle,
}

#[cfg(not(windows))]
#[repr(C)]
pub(super) struct GlInit {
    pub get_proc_address: unsafe extern "C" fn(Handle, *const c_char) -> Handle,
    pub get_proc_address_ctx: Handle,
}

#[cfg(not(windows))]
#[repr(C)]
pub(super) struct Fbo {
    pub fbo: i32,
    pub w: i32,
    pub h: i32,
    pub internal_format: i32,
}

pub(super) const API_TYPE: i32 = 1;
#[cfg(not(windows))]
pub(super) const OPENGL_INIT_PARAMS: i32 = 2;
#[cfg(not(windows))]
pub(super) const OPENGL_FBO: i32 = 3;
#[cfg(target_os = "linux")]
pub(super) const FLIP_Y: i32 = 4;
pub(super) const BLOCK_FOR_TARGET_TIME: i32 = 12;
pub(super) const SKIP_RENDERING: i32 = 13;
pub(super) const SW_SIZE: i32 = 17;
pub(super) const SW_FORMAT: i32 = 18;
pub(super) const SW_STRIDE: i32 = 19;
pub(super) const SW_POINTER: i32 = 20;

macro_rules! client_api {
    ($($name:ident($($arg:ty),*) $(-> $ret:ty)?;)+) => {
        pub(super) struct Api {
            $(pub $name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)+
            _library: Library,
        }
        impl Api {
            fn resolve(lib: Library) -> Result<Self,libloading::Error> {
                Ok(Self {
                    // SAFETY: each declaration matches the named mpv 2.x C
                    // export. The table owns its library for the process lifetime.
                    $($name: unsafe { *lib.get(concat!("mpv_",stringify!($name),"\0").as_bytes())? },)+
                    _library: lib,
                })
            }
        }
    }
}

client_api! {
    client_api_version() -> c_ulong;
    create() -> Handle;
    initialize(Handle) -> i32;
    terminate_destroy(Handle);
    set_option_string(Handle,*const c_char,*const c_char) -> i32;
    set_property(Handle,*const c_char,i32,Handle) -> i32;
    get_property(Handle,*const c_char,i32,Handle) -> i32;
    get_property_string(Handle,*const c_char) -> *mut c_char;
    free(Handle);
    command(Handle,*const *const c_char) -> i32;
    wait_event(Handle,f64) -> *const i32;
    stream_cb_add_ro(Handle,*const c_char,Handle,Open) -> i32;
    render_context_create(*mut Handle,Handle,*mut Param) -> i32;
    render_context_update(Handle) -> u64;
    render_context_set_update_callback(Handle,Option<Wake>,Handle);
    render_context_set_parameter(Handle,Param) -> i32;
    render_context_render(Handle,*mut Param) -> i32;
    render_context_free(Handle);
}

#[cfg(windows)]
const NAME: &str = "libmpv-2.dll";
#[cfg(target_os = "linux")]
const NAME: &str = "libmpv.so.2";
#[cfg(target_os = "macos")]
const NAME: &str = "libmpv.2.dylib";

fn runtime_path(exe: &Path) -> io::Result<PathBuf> {
    let dir = exe
        .parent()
        .ok_or_else(|| io::Error::other("Missing application directory"))?;
    #[cfg(target_os = "macos")]
    if dir.ends_with("Contents/MacOS") {
        return Ok(dir.with_file_name("Frameworks").join(NAME));
    }
    #[cfg(target_os = "linux")]
    if dir.ends_with("usr/bin") {
        return Ok(dir.with_file_name("lib").join("oxyviewer/video").join(NAME));
    }
    Ok(dir.join("video").join(NAME))
}

fn load() -> io::Result<Api> {
    let mut path = runtime_path(&std::env::current_exe()?)?;
    // Cargo runs probes from nested target directories. Packaged applications
    // never consult the environment or a parent directory for a runtime.
    if (cfg!(test) || cfg!(feature = "video-probes"))
        && let Some(root) = std::env::var_os("OXY_VIDEO_RUNTIME")
    {
        path = PathBuf::from(root).join(NAME);
    }
    if !path.is_absolute() || !path.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "Missing libmpv runtime",
        ));
    }
    // SAFETY: absolute application-owned path. On Windows resolve the private
    // DLL closure only alongside this DLL and in System32.
    #[cfg(windows)]
    let library = unsafe {
        libloading::os::windows::Library::load_with_flags(
            &path,
            libloading::os::windows::LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR
                | libloading::os::windows::LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
        .map(Library::from)
    };
    #[cfg(not(windows))]
    let library = unsafe { Library::new(&path) };
    let api = Api::resolve(library.map_err(io::Error::other)?).map_err(io::Error::other)?;
    // SAFETY: pure version query with no client state.
    let version = unsafe { (api.client_api_version)() };
    if version >> 16 != 2 || version & 0xffff < 6 {
        return Err(io::Error::other("Unsupported libmpv client API"));
    }
    Ok(api)
}

pub(super) fn api() -> io::Result<&'static Api> {
    static API: OnceLock<io::Result<Api>> = OnceLock::new();
    API.get_or_init(load)
        .as_ref()
        .map_err(|e| io::Error::new(e.kind(), e.to_string()))
}

pub(super) enum Event {
    Shutdown,
    EndFile,
    VideoReconfig,
    Seek,
    PlaybackRestart,
    Other,
}

pub(super) struct Mpv {
    pub ctx: NonNull<c_void>,
    events: std::sync::Mutex<()>,
    pub api: &'static Api,
    // The registered callback context outlives terminate_destroy.
    pub source: Box<super::input::Source>,
}
// SAFETY: the sole event consumer owns the client. A scoped second thread
// borrows it exclusively for the thread-safe libmpv render API.
unsafe impl Sync for Mpv {}

fn checked(code: i32, name: &CStr) -> io::Result<()> {
    if code < 0 {
        return Err(io::Error::other(format!("libmpv {name:?}: {code}")));
    }
    Ok(())
}

impl Mpv {
    pub fn new(file: Option<super::input::Stream>) -> io::Result<Self> {
        let api = api()?;
        // SAFETY: obtain a fresh, exclusively owned core for this file.
        let ctx = NonNull::new(unsafe { (api.create)() })
            .ok_or_else(|| io::Error::other("Cannot create libmpv client"))?;
        Ok(Self {
            ctx,
            api,
            events: std::sync::Mutex::new(()),
            source: Box::new(super::input::Source::new(file)),
        })
    }

    pub fn set_option(&self, name: &str, value: &str) -> io::Result<()> {
        let (key, value) = (CString::new(name)?, CString::new(value)?);
        // SAFETY: the option API copies both C strings during the call.
        checked(
            unsafe {
                (self.api.set_option_string)(self.ctx.as_ptr(), key.as_ptr(), value.as_ptr())
            },
            &key,
        )
    }

    pub fn initialize(&self) -> io::Result<()> {
        // SAFETY: called once after options, before any client operations.
        checked(
            unsafe { (self.api.initialize)(self.ctx.as_ptr()) },
            c"initialize",
        )
    }

    pub fn command(&self, args: &[&CStr]) -> io::Result<()> {
        let mut argv = args.iter().map(|s| s.as_ptr()).collect::<Vec<_>>();
        argv.push(ptr::null());
        // SAFETY: pointers and the null-terminated argument array remain live.
        checked(
            unsafe { (self.api.command)(self.ctx.as_ptr(), argv.as_ptr()) },
            args[0],
        )
    }

    pub fn wait_event(&self) -> Event {
        let _guard = self.events.lock().unwrap();
        // SAFETY: only this thread waits. Copy the first member (mpv_event_id)
        // immediately, before the next wait invalidates the event.
        match unsafe { *(self.api.wait_event)(self.ctx.as_ptr(), 0.01) } {
            1 => Event::Shutdown,
            7 => Event::EndFile,
            17 => Event::VideoReconfig,
            20 => Event::Seek,
            21 => Event::PlaybackRestart,
            _ => Event::Other,
        }
    }

    pub fn string(&self, key: &CStr) -> Option<String> {
        // SAFETY: successful calls allocate a NUL-terminated string for the caller.
        unsafe {
            let p = (self.api.get_property_string)(self.ctx.as_ptr(), key.as_ptr());
            if p.is_null() {
                return None;
            }
            let value = CStr::from_ptr(p).to_string_lossy().into_owned();
            (self.api.free)(p.cast());
            Some(value)
        }
    }
}

macro_rules! property {
    ($read:ident, $write:ident, $ty:ty, $format:expr) => {
        impl Mpv {
            pub fn $read(&self, key: &CStr) -> io::Result<$ty> {
                let mut value = <$ty>::default();
                // SAFETY: the C format is paired with its exact Rust scalar type.
                checked(
                    unsafe {
                        (self.api.get_property)(
                            self.ctx.as_ptr(),
                            key.as_ptr(),
                            $format,
                            ptr::from_mut(&mut value).cast(),
                        )
                    },
                    key,
                )?;
                Ok(value)
            }
            pub fn $write(&self, key: &CStr, mut value: $ty) -> io::Result<()> {
                // SAFETY: the scalar is borrowed only during this synchronous call.
                checked(
                    unsafe {
                        (self.api.set_property)(
                            self.ctx.as_ptr(),
                            key.as_ptr(),
                            $format,
                            ptr::from_mut(&mut value).cast(),
                        )
                    },
                    key,
                )
            }
        }
    };
}
property!(flag, set_flag, i32, 3);
property!(integer, set_integer, i64, 4);
property!(number, set_number, f64, 5);

impl Drop for Mpv {
    fn drop(&mut self) {
        // SAFETY: renderer has already joined. Wait for callbacks to quiesce
        // before Rust releases the registered stream's boxed source.
        unsafe { (self.api.terminate_destroy)(self.ctx.as_ptr()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_is_relative_to_host_or_bundle() {
        let path = |exe| runtime_path(Path::new(exe)).unwrap();
        assert_eq!(
            path("release/oxyviewer"),
            Path::new("release/video").join(NAME)
        );
        #[cfg(target_os = "linux")]
        assert_eq!(
            path("/app/usr/bin/oxyviewer"),
            Path::new("/app/usr/lib/oxyviewer/video").join(NAME)
        );
        #[cfg(target_os = "macos")]
        assert_eq!(
            path("/App/Contents/MacOS/oxyviewer"),
            Path::new("/App/Contents/Frameworks").join(NAME)
        );
    }
}
