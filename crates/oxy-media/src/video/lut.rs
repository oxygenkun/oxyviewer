//! A .cube is numerical input, never a shader or an mpv option string.
use super::{mpv, render::param};
use std::{
    ffi::c_void,
    io, ptr,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

pub const MAX_CUBE_BYTES: usize = 32 * 1024 * 1024;

pub struct Cube3d {
    edge: i32,
    min: [f32; 3],
    inv_range: [f32; 3],
    rgba: Vec<[f32; 4]>,
}

impl std::fmt::Debug for Cube3d {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cube3d")
            .field("edge", &self.edge)
            .finish_non_exhaustive()
    }
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Invalid 3D .cube")
}

fn triple(line: &str) -> io::Result<[f32; 3]> {
    let mut fields = line.split_ascii_whitespace();
    let mut values = [0.; 3];
    for v in &mut values {
        *v = fields
            .next()
            .and_then(|s| s.parse::<f32>().ok())
            .filter(|n| n.abs() <= 65504.)
            .ok_or_else(invalid)?;
    }
    if fields.next().is_some() {
        return Err(invalid());
    }
    Ok(values)
}

impl Cube3d {
    pub fn parse(bytes: &[u8]) -> io::Result<Self> {
        if bytes.len() > MAX_CUBE_BYTES {
            return Err(invalid());
        }
        let text = std::str::from_utf8(bytes)
            .map_err(|_| invalid())?
            .trim_start_matches('\u{feff}');
        let (mut edge, mut min, mut max, mut title) = (0usize, None, None, false);
        let mut rgba = Vec::new();
        for (i, raw) in text.lines().enumerate() {
            let line = raw.split('#').next().unwrap_or_default().trim();
            if line.is_empty() {
                continue;
            }
            let (key, value) = line.split_once(char::is_whitespace).ok_or_else(invalid)?;
            let bad = || {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("Invalid 3D .cube (line {})", i + 1),
                )
            };
            match key {
                "TITLE" if !title && rgba.is_empty() => title = true,
                "DOMAIN_MIN" if min.is_none() && rgba.is_empty() => {
                    min = Some(triple(value).map_err(|_| bad())?);
                }
                "DOMAIN_MAX" if max.is_none() && rgba.is_empty() => {
                    max = Some(triple(value).map_err(|_| bad())?);
                }
                "LUT_3D_SIZE" if edge == 0 => {
                    edge = value
                        .trim()
                        .parse()
                        .ok()
                        .filter(|n| (2..=65).contains(n))
                        .ok_or_else(bad)?;
                    rgba.reserve_exact(edge.pow(3));
                }
                _ if rgba.len() < edge.pow(3) => {
                    let [r, g, b] = triple(line).map_err(|_| bad())?;
                    rgba.push([r, g, b, 1.]);
                }
                _ => return Err(bad()),
            }
        }
        let min = min.unwrap_or([0.; 3]);
        let max = max.unwrap_or([1.; 3]);
        let inv_range = std::array::from_fn(|i| 1. / (max[i] - min[i]));
        if edge == 0
            || rgba.len() != edge.pow(3)
            || inv_range.iter().any(|v| !v.is_finite() || *v <= 0.)
        {
            return Err(invalid());
        }
        Ok(Self {
            edge: edge as i32,
            min,
            inv_range,
            rgba,
        })
    }
}

// Matches the private mpv-lut.patch render parameter. The upload is synchronous.
#[repr(C)]
struct NativeCube {
    edge: i32,
    min: [f32; 3],
    inv_range: [f32; 3],
    rgba: *const [f32; 4],
}

#[derive(Debug)]
pub struct LutRequest {
    pub revision: u64,
    pub latest: Arc<AtomicU64>,
    pub cube: Option<Arc<Cube3d>>,
}
impl LutRequest {
    fn current(&self) -> bool {
        self.latest.load(Ordering::Acquire) == self.revision
    }
}

fn upload(api: &mpv::Api, ctx: *mut c_void, cube: Option<&Cube3d>) -> bool {
    let mut native = cube.map(|c| NativeCube {
        edge: c.edge,
        min: c.min,
        inv_range: c.inv_range,
        rgba: c.rgba.as_ptr(),
    });
    let data = native
        .as_mut()
        .map_or(ptr::null_mut(), |v| ptr::from_mut(v).cast());
    // SAFETY: called on the owning render thread with a live context,
    // and exactly edge^3 initialized RGBA float samples or a null reset.
    unsafe { (api.render_context_set_parameter)(ctx, param(0x4f585901, data)) >= 0 }
}

#[derive(Default)]
pub(super) struct Binding {
    active: Option<Arc<Cube3d>>,
    candidate: Option<LutRequest>,
    revision: u64,
    failed: bool,
}
impl Binding {
    pub fn prepare(&mut self, api: &mpv::Api, ctx: *mut c_void, request: Option<LutRequest>) {
        let Some(request) = request.filter(LutRequest::current) else {
            return;
        };
        if upload(api, ctx, request.cube.as_deref()) {
            self.candidate = Some(request);
        } else {
            self.revision = request.revision;
            self.failed = true;
        }
    }
    // Called before swap/Present or publishing the leased IOSurface. Reject a
    // superseded candidate even if its upload overlapped the next selection.
    pub fn accept(&mut self, api: &mpv::Api, ctx: *mut c_void, status: &mut super::Status) -> bool {
        if let Some(request) = self.candidate.take() {
            self.revision = request.revision;
            // SAFETY: read the last frame's shader status on its render thread.
            let broken = unsafe {
                (api.render_context_set_parameter)(ctx, param(0x4f585902, ptr::null_mut())) < 0
            };
            if broken || !request.current() {
                self.failed = true;
                if !upload(api, ctx, self.active.as_deref()) {
                    upload(api, ctx, None);
                    self.active = None;
                }
                return false;
            }
            self.active = request.cube;
            self.failed = false;
        }
        status.lut_revision = self.revision;
        status.lut_failed = self.failed;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cube_is_red_fastest_and_domain_is_per_channel() {
        let data = "\u{feff}# Comment\r\nTITLE \"Any\"\nLUT_3D_SIZE 2\nDOMAIN_MIN -1 0 0\nDOMAIN_MAX 1 1 4\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1 # end";
        let cube = Cube3d::parse(data.as_bytes()).unwrap();
        assert_eq!(cube.inv_range, [0.5, 1., 0.25]);
        assert_eq!(cube.rgba[1], [1., 0., 0., 1.]);
        for bad in [
            "NaN 0 0",
            "inf 1 1",
            "0 1",
            "0 1 1 1",
            "LUT_1D_SIZE 2",
            "DOMAIN_MAX 1 1 1",
            "",
            "LUT_3D_SIZE 2",
        ] {
            assert!(Cube3d::parse(data.replace("1 1 1 # end", bad).as_bytes()).is_err());
        }
        for bad in [
            data.replace("SIZE 2", "SIZE 66"),
            data.replace("MAX 1", "MAX -1"),
            format!("{data}\n0 1 2"),
        ] {
            assert!(Cube3d::parse(bad.as_bytes()).is_err());
        }
    }
}
