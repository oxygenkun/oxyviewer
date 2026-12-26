//! Windows playback owns a D3D11 device on the render thread. GPUI and
//! WebView2 retain their own graphics state. A topmost DirectComposition
//! visual places our swap chain over the host without an input window.
use super::{Window, embedded::Placement, mpv, render::param};
use std::{
    ffi::c_void,
    ptr, thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{HMODULE, HWND, RECT},
        Graphics::{
            Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP},
            Direct3D11::*,
            DirectComposition::*,
            Dxgi::{Common::*, *},
        },
    },
    core::Interface,
};

pub struct Gpu {
    window: Window,
    previous: Option<Placement>,
    cutout: Vec<RECT>,
    target: IDCompositionTarget,
    visual: IDCompositionVisual,
    compositor: IDCompositionDevice,
    swap: IDXGISwapChain1,
    context: ID3D11DeviceContext1,
    device: ID3D11Device,
}

fn create_device() -> windows::core::Result<(ID3D11Device, ID3D11DeviceContext1)> {
    let mut device = None;
    let mut context = None;
    for driver in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
        // SAFETY: both output slots are valid. Allow D3D11VA on mpv's
        // decoder thread, so never request a single-threaded device.
        let result = unsafe {
            D3D11CreateDevice(
                None,
                driver,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        };
        if result.is_ok() || driver == D3D_DRIVER_TYPE_WARP {
            result?;
            break;
        }
    }
    Ok((device.unwrap(), context.unwrap().cast()?))
}

impl Gpu {
    pub fn new(window: Window) -> Result<Self, String> {
        Self::create(window).map_err(|e| format!("Cannot initialize D3D11 video: {e}"))
    }

    fn create(window: Window) -> windows::core::Result<Self> {
        let (device, context) = create_device()?;
        let dxgi: IDXGIDevice = device.cast()?;
        // SAFETY: all interfaces belong to this device. The UI supplies an
        // existing host HWND. DComp releases the binding when the host dies.
        unsafe {
            let factory: IDXGIFactory2 = dxgi.GetAdapter()?.GetParent()?;
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: 1,
                Height: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT | DXGI_USAGE_SHADER_INPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                ..Default::default()
            };
            let swap = factory.CreateSwapChainForComposition(&device, &desc, None)?;
            let compositor: IDCompositionDevice = DCompositionCreateDevice(&dxgi)?;
            let visual = compositor.CreateVisual()?;
            visual.SetContent(&swap)?;
            let hwnd = HWND(window.hwnd() as _);
            // A preceding clip can still be tearing down its topmost target.
            // GPUI uses the separate, lower target on the same host.
            let start = Instant::now();
            let target = loop {
                match compositor.CreateTargetForHwnd(hwnd, true) {
                    Ok(target) => break target,
                    Err(error) if start.elapsed() >= Duration::from_millis(350) => {
                        return Err(error);
                    }
                    Err(_) => thread::sleep(Duration::from_millis(10)),
                }
            };
            Ok(Self {
                window,
                previous: None,
                cutout: Vec::new(),
                target,
                visual,
                compositor,
                swap,
                context,
                device,
            })
        }
    }

    pub fn device(&self) -> *mut c_void {
        self.device.as_raw()
    }

    pub fn resized(&mut self) -> Result<bool, String> {
        self.layout()
            .map_err(|e| format!("D3D11 video layout failed: {e}"))
    }

    fn layout(&mut self) -> windows::core::Result<bool> {
        let current = self.window.placement();
        if current == self.previous {
            return Ok(false);
        }
        let previous = self.previous;
        self.previous = current;
        let Some(placement) = current else {
            return Ok(false);
        };
        let [x, y, w, h] = placement.bounds();
        // SAFETY: before each resize all back-buffer references from the
        // preceding draw have been released. No UI thread uses this context.
        unsafe {
            if w == 0 || h == 0 {
                self.target.SetRoot(None)?;
                self.compositor.Commit()?;
                return Ok(false);
            }
            if previous.is_none_or(|p| p.bounds()[2..] != [w, h]) {
                self.context.ClearState();
                self.swap.ResizeBuffers(
                    0,
                    w as u32,
                    h as u32,
                    DXGI_FORMAT_UNKNOWN,
                    DXGI_SWAP_CHAIN_FLAG(0),
                )?;
            }
            self.cutout = placement.cutout();
            self.visual.SetOffsetX2(x as f32)?;
            self.visual.SetOffsetY2(y as f32)?;
            self.target.SetRoot(&self.visual)?;
        }
        Ok(true)
    }

    pub fn render(
        &mut self,
        api: &mpv::Api,
        ctx: *mut c_void,
        accept: impl FnOnce() -> bool,
    ) -> Result<bool, String> {
        // SAFETY: use buffer zero on the very device supplied at context
        // creation. mpv_d3d11_fbo contains one borrowed ID3D11Texture2D*.
        // All commands and Present are ordered on the same immediate context.
        unsafe {
            let texture: ID3D11Texture2D = self.swap.GetBuffer(0).map_err(|e| e.to_string())?;
            let mut tex = texture.as_raw();
            let mut params = [
                param(22, ptr::from_mut(&mut tex).cast()),
                param(0, ptr::null_mut()),
            ];
            let code = (api.render_context_render)(ctx, params.as_mut_ptr());
            if code < 0 {
                return Err(format!("D3D11 video render failed: {code}"));
            }
            if !accept() {
                return Ok(false);
            }
            if !self.cutout.is_empty() {
                let mut view = None;
                self.device
                    .CreateRenderTargetView(&texture, None, Some(&mut view))
                    .map_err(|e| e.to_string())?;
                self.context
                    .ClearView(&view.unwrap(), &[0.; 4], Some(&self.cutout));
            }
            #[cfg(test)]
            if let Some(cut) = self.cutout.first() {
                self.probe(&texture, cut).map_err(|e| e.to_string())?;
            }
            self.swap
                .Present(1, DXGI_PRESENT(0))
                .ok()
                .map_err(|e| e.to_string())?;
            self.compositor.Commit().map_err(|e| e.to_string())?;
        }
        Ok(true)
    }

    // Test-only readback after mpv drawing and toolbar masking, before Present.
    #[cfg(test)]
    fn probe(&self, texture: &ID3D11Texture2D, cut: &RECT) -> windows::core::Result<()> {
        // SAFETY: the staging texture matches the source's BGRA dimensions.
        // Both sample positions lie inside the mapped resource. No references
        // escape Map/Unmap or cross into the UI thread.
        unsafe {
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            texture.GetDesc(&mut desc);
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = 0;
            desc.MiscFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            let mut staging = None;
            self.device
                .CreateTexture2D(&desc, None, Some(&mut staging))?;
            let staging = staging.unwrap();
            self.context.CopyResource(&staging, texture);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            let pixel = |x: u32, y: u32, channel: usize| {
                let offset =
                    (y.min(desc.Height - 1) * map.RowPitch + 4 * x.min(desc.Width - 1)) as usize;
                *map.pData.cast::<u8>().add(offset + channel)
            };
            let center = pixel(desc.Width / 2, desc.Height / 2, 0);
            let alpha = pixel(((cut.left + cut.right) / 2) as u32, cut.top as u32, 3);
            self.context.Unmap(&staging, 0);
            self.window.record_pixels(center, alpha);
        }
        Ok(())
    }
}

impl Drop for Gpu {
    fn drop(&mut self) {
        // SAFETY: the renderer freed its mpv context before dropping the GPU.
        unsafe {
            let _ = self.target.SetRoot(None);
            let _ = self.compositor.Commit();
        }
    }
}
