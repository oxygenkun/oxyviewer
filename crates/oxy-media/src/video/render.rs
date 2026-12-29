//! The update callback only signals the owning render thread.
use super::{
    Layout, OutputTarget,
    mpv::{self as sys, Mpv},
};
use image::{ImageBuffer, Rgba, imageops};
use std::{ffi::c_void, marker::PhantomData, ptr, sync::mpsc::SyncSender};

type Param = sys::Param;

pub(super) fn param(kind: i32, data: *mut c_void) -> Param {
    Param { kind, data }
}

unsafe extern "C" fn wake(data: *mut c_void) {
    // SAFETY: registered with the boxed sender below until context destruction.
    let _ = unsafe { &*data.cast::<SyncSender<()>>() }.try_send(());
}

pub struct Renderer<'a> {
    pub ctx: *mut c_void,
    api: &'static sys::Api,
    pub gpu: Option<super::gpu::Gpu>,
    scratch: Vec<u8>,
    _wake: Box<SyncSender<()>>,
    _player: PhantomData<&'a Mpv>,
}

impl<'a> Renderer<'a> {
    pub fn new(
        player: &'a Mpv,
        signal: SyncSender<()>,
        target: &OutputTarget,
    ) -> Result<Self, String> {
        let mut ctx = ptr::null_mut();
        let mut params = [
            param(sys::API_TYPE, c"sw".as_ptr().cast_mut().cast()),
            param(0, ptr::null_mut()),
        ];
        #[cfg(target_os = "macos")]
        let gpu = matches!(target, OutputTarget::Surface)
            .then(super::gpu::Gpu::new)
            .transpose()?;
        #[cfg(target_os = "linux")]
        let mut gpu = match target {
            OutputTarget::Window(id) => Some(super::gpu::Gpu::new(id.id())?),
            _ => None,
        };
        #[cfg(windows)]
        let gpu = match target {
            OutputTarget::Window(stage) => Some(super::gpu::Gpu::new(stage.clone())?),
            _ => None,
        };
        #[cfg(not(windows))]
        let mut init = sys::GlInit {
            get_proc_address: super::gpu::oxy_video_proc,
            get_proc_address_ctx: ptr::null_mut(),
        };
        #[cfg(not(windows))]
        let mut native_params = [
            param(sys::API_TYPE, c"opengl".as_ptr().cast_mut().cast()),
            param(sys::OPENGL_INIT_PARAMS, ptr::from_mut(&mut init).cast()),
            #[cfg(target_os = "linux")]
            gpu.as_mut()
                .map_or_else(|| param(0, ptr::null_mut()), super::gpu::Gpu::drm_param),
            param(0, ptr::null_mut()),
        ];
        #[cfg(windows)]
        let mut init = gpu
            .as_ref()
            .map_or(ptr::null_mut(), super::gpu::Gpu::device);
        #[cfg(windows)]
        let mut native_params = [
            param(sys::API_TYPE, c"d3d11".as_ptr().cast_mut().cast()),
            // mpv_d3d11_init_params is a single ID3D11Device pointer.
            param(21, ptr::from_mut(&mut init).cast()),
            param(0, ptr::null_mut()),
        ];
        let args = params.as_mut_ptr();
        let args = if gpu.is_some() {
            native_params.as_mut_ptr()
        } else {
            args
        };
        // SAFETY: player lives through Drop, the terminated array is read during the call.
        let result =
            unsafe { (player.api.render_context_create)(&mut ctx, player.ctx.as_ptr(), args) };
        if result < 0 {
            return Err(format!("mpv render context: {result}"));
        }
        let signal = Box::new(signal);
        // SAFETY: stable boxed address, shared only as &SyncSender by the callback.
        unsafe {
            (player.api.render_context_set_update_callback)(
                ctx,
                Some(wake),
                ptr::from_ref(&*signal).cast_mut().cast(),
            );
        }
        Ok(Self {
            ctx,
            api: player.api,
            gpu,
            scratch: Vec::new(),
            _wake: signal,
            _player: PhantomData,
        })
    }

    pub fn changed(&mut self) -> bool {
        // SAFETY: all render API calls are serialized on this thread.
        unsafe { (self.api.render_context_update)(self.ctx) & 1 != 0 }
    }

    pub fn skip(&mut self) {
        // libmpv also waits for presentation on skipped updates by default.
        // No frame is published here. Keep the render thread available for
        // the first accepted frame after a seek, which still uses mpv timing.
        let mut skip = 1_i32;
        let mut block = 0_i32;
        let mut params = [
            param(sys::SKIP_RENDERING, ptr::from_mut(&mut skip).cast()),
            param(sys::BLOCK_FOR_TARGET_TIME, ptr::from_mut(&mut block).cast()),
            param(0, ptr::null_mut()),
        ];
        // SAFETY: synchronous update without an output surface during seek.
        unsafe {
            (self.api.render_context_render)(self.ctx, params.as_mut_ptr());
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
            param(sys::SW_SIZE, size.as_mut_ptr().cast()),
            param(sys::SW_STRIDE, ptr::from_mut(&mut stride).cast()),
            param(sys::SW_FORMAT, c"bgr0".as_ptr().cast_mut().cast()),
            param(sys::SW_POINTER, pixels.as_mut_ptr().cast()),
            param(0, ptr::null_mut()),
        ];
        // SAFETY: stride * height bytes are writable for this synchronous render.
        let code = unsafe { (self.api.render_context_render)(self.ctx, params.as_mut_ptr()) };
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
            (self.api.render_context_set_update_callback)(self.ctx, None, ptr::null_mut());
            (self.api.render_context_free)(self.ctx);
        }
    }
}
