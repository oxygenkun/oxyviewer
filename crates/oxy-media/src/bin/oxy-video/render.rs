//! libmpv2 7 exposes OpenGL only. Keep software render parameters and
//! callbacks here, bound to one thread and a borrowed live Mpv.
use image::{ImageBuffer, Rgba, imageops};
use libmpv2::Mpv;
use libmpv2_sys as sys;
use oxy_media::video::Layout;
use std::{ffi::c_void, marker::PhantomData, ptr, sync::mpsc::SyncSender};

type Param = sys::mpv_render_param;

pub(super) fn param(type_: sys::mpv_render_param_type, data: *mut c_void) -> Param {
    Param { type_, data }
}

unsafe extern "C" fn wake(data: *mut c_void) {
    // SAFETY: registered with the boxed sender below until context destruction.
    let _ = unsafe { &*data.cast::<SyncSender<()>>() }.try_send(());
}

pub struct Renderer<'a> {
    pub ctx: *mut sys::mpv_render_context,
    #[cfg(target_os = "macos")]
    pub gpu: Option<super::gpu::Gpu>,
    scratch: Vec<u8>,
    _wake: Box<SyncSender<()>>,
    _player: PhantomData<&'a Mpv>,
}

impl<'a> Renderer<'a> {
    pub fn new(player: &'a Mpv, signal: SyncSender<()>) -> Result<Self, String> {
        let mut ctx = ptr::null_mut();
        let mut params = [
            param(
                sys::mpv_render_param_type_MPV_RENDER_PARAM_API_TYPE,
                c"sw".as_ptr().cast_mut().cast(),
            ),
            param(0, ptr::null_mut()),
        ];
        #[cfg(target_os = "macos")]
        let gpu = super::gpu::Gpu::new()?;
        #[cfg(target_os = "macos")]
        let mut init = sys::mpv_opengl_init_params {
            get_proc_address: Some(super::gpu::oxy_video_proc),
            get_proc_address_ctx: ptr::null_mut(),
        };
        #[cfg(target_os = "macos")]
        let mut gl_params = [
            param(
                sys::mpv_render_param_type_MPV_RENDER_PARAM_API_TYPE,
                c"opengl".as_ptr().cast_mut().cast(),
            ),
            param(
                sys::mpv_render_param_type_MPV_RENDER_PARAM_OPENGL_INIT_PARAMS,
                ptr::from_mut(&mut init).cast(),
            ),
            param(0, ptr::null_mut()),
        ];
        let args = params.as_mut_ptr();
        #[cfg(target_os = "macos")]
        let args = if gpu.is_some() {
            gl_params.as_mut_ptr()
        } else {
            args
        };
        // SAFETY: player lives through Drop, the terminated array is read during the call.
        let result = unsafe { sys::mpv_render_context_create(&mut ctx, player.ctx.as_ptr(), args) };
        if result < 0 {
            return Err(format!("mpv render context: {result}"));
        }
        let signal = Box::new(signal);
        // SAFETY: stable boxed address, shared only as &SyncSender by the callback.
        unsafe {
            sys::mpv_render_context_set_update_callback(
                ctx,
                Some(wake),
                ptr::from_ref(&*signal).cast_mut().cast(),
            );
        }
        Ok(Self {
            ctx,
            #[cfg(target_os = "macos")]
            gpu,
            scratch: Vec::new(),
            _wake: signal,
            _player: PhantomData,
        })
    }

    pub fn changed(&mut self) -> bool {
        // SAFETY: all render API calls are serialized on this thread.
        unsafe { sys::mpv_render_context_update(self.ctx) & 1 != 0 }
    }

    pub fn skip(&mut self) {
        let mut skip = 1_i32;
        let mut params = [
            param(
                sys::mpv_render_param_type_MPV_RENDER_PARAM_SKIP_RENDERING,
                ptr::from_mut(&mut skip).cast(),
            ),
            param(0, ptr::null_mut()),
        ];
        // SAFETY: synchronous update without an output surface during seek.
        unsafe {
            sys::mpv_render_context_render(self.ctx, params.as_mut_ptr());
        }
    }

    /// Return the start offset of the aligned pixels in the output buffer.
    pub fn frame(
        &mut self,
        layout: Layout,
        rotation: i64,
        output: &mut Vec<u8>,
    ) -> Result<usize, String> {
        let bytes = layout.byte_len().map_err(|e| e.to_string())?;
        let (w, h) = if matches!(rotation, 90 | 270) {
            (layout.height, layout.width)
        } else {
            (layout.width, layout.height)
        };
        let mut size = [w as i32, h as i32];
        let mut stride = w as usize * 4;
        // SW needs pixel alignment and prefers a 64-byte aligned pointer.
        let storage = if rotation == 0 {
            &mut *output
        } else {
            &mut self.scratch
        };
        storage.resize(bytes + 63, 0);
        let start = storage.as_ptr().align_offset(64);
        let pixels = &mut storage[start..start + bytes];
        let mut params = [
            param(
                sys::mpv_render_param_type_MPV_RENDER_PARAM_SW_SIZE,
                size.as_mut_ptr().cast(),
            ),
            param(
                sys::mpv_render_param_type_MPV_RENDER_PARAM_SW_STRIDE,
                ptr::from_mut(&mut stride).cast(),
            ),
            param(
                sys::mpv_render_param_type_MPV_RENDER_PARAM_SW_FORMAT,
                c"bgr0".as_ptr().cast_mut().cast(),
            ),
            param(
                sys::mpv_render_param_type_MPV_RENDER_PARAM_SW_POINTER,
                pixels.as_mut_ptr().cast(),
            ),
            param(0, ptr::null_mut()),
        ];
        // SAFETY: stride * height bytes are writable for this synchronous render.
        let code = unsafe { sys::mpv_render_context_render(self.ctx, params.as_mut_ptr()) };
        if code < 0 {
            return Err(format!("mpv render: {code}"));
        }
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }
        // Orientation is applied once after the native render.
        if rotation == 0 {
            output.truncate(start + bytes);
            return Ok(start);
        }
        let src = ImageBuffer::<Rgba<u8>, _>::from_raw(w, h, &self.scratch[start..start + bytes])
            .ok_or("bad raster")?;
        output.resize(bytes, 0);
        let mut dst = ImageBuffer::from_raw(layout.width, layout.height, output.as_mut_slice())
            .ok_or("bad output raster")?;
        match rotation {
            90 => imageops::rotate90_in(&src, &mut dst),
            180 => imageops::rotate180_in(&src, &mut dst),
            270 => imageops::rotate270_in(&src, &mut dst),
            _ => return Err("unsupported rotation".into()),
        }
        .map_err(|e| e.to_string())?;
        Ok(0)
    }
}

impl Drop for Renderer<'_> {
    fn drop(&mut self) {
        // SAFETY: last use of the unique context, callback data is still live.
        unsafe {
            sys::mpv_render_context_set_update_callback(self.ctx, None, ptr::null_mut());
            sys::mpv_render_context_free(self.ctx);
        }
    }
}
