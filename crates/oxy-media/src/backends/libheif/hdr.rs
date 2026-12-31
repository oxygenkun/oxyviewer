//! Windows HDR previews. Decode native 4:2:2 or 4:2:0 planes without an implicit
//! SDR conversion. Only the verified active area is converted to RGB.
use super::{ColorSpace, HeifContext, LibHeif, decoding_options};
use crate::MediaError::{self, UnqualifiedFrameRepresentation as Invalid};
use image::RgbImage;
use libheif_rs::{Chroma, ColorPrimaries, MatrixCoefficients, Plane, TransferCharacteristics};

const SIDE: usize = 65;

#[cfg(windows)]
pub(crate) const CANON_PQ: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/canon-pq.rgb"));

#[cfg(windows)]
pub(crate) const NIKON_HLG: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/nikon-hlg.rgb"));

pub(crate) enum PreviewTable<'a> {
    CanonPq(&'a [u8]),
    NikonHlg(&'a [u8]),
}

#[cfg(all(test, target_os = "macos"))]
pub(crate) mod table;

fn rows(
    plane: Option<Plane<&[u8]>>,
    width: u32,
    height: u32,
) -> Result<impl Iterator<Item = &[u8]>, MediaError> {
    let p = plane.ok_or(Invalid)?;
    let len = width as usize * 2;
    if p.bits_per_pixel != 10
        || p.storage_bits_per_pixel != 16
        || p.width != width
        || p.height != height
        || p.stride < len
        || p.data.len() / p.stride != height as usize
    {
        return Err(Invalid);
    }
    Ok(p.data.chunks_exact(p.stride).map(move |row| &row[..len]))
}

// Tetrahedral interpolation between the four vertices of the containing
// simplex. Each axis uses the high six bits as its cell and four as weights.
fn srgb(table: &[[u8; 3]], y: u16, cb: u16, cr: u16) -> Result<[u8; 3], MediaError> {
    if y | cb | cr > 1023 {
        return Err(Invalid);
    }
    let [y, cb, cr] = [y, cb, cr].map(usize::from);
    let base = (y >> 4) + SIDE * ((cb >> 4) + SIDE * (cr >> 4));
    let mut axes = [(y & 15, 1), (cb & 15, SIDE), (cr & 15, SIDE * SIDE)];
    axes.sort_unstable_by_key(|a| std::cmp::Reverse(a.0));
    let [(a, first), (b, _), (c, last)] = axes;
    let end = base + 1 + SIDE + SIDE * SIDE;
    let [p, q, r, s] = [base, base + first, end - last, end].map(|i| table[i]);
    Ok(std::array::from_fn(|i| {
        (((16 - a) * usize::from(p[i])
            + (a - b) * usize::from(q[i])
            + (b - c) * usize::from(r[i])
            + c * usize::from(s[i])
            + 8)
            >> 4) as u8
    }))
}

pub(crate) fn decode(
    bytes: &[u8],
    coded: (u32, u32),
    active: (u32, u32),
    profile: PreviewTable<'_>,
    cancelled: &impl Fn() -> bool,
) -> Result<RgbImage, MediaError> {
    if cancelled() {
        return Err(MediaError::Cancelled);
    }
    let (table, transfer, chroma, lines) = match profile {
        PreviewTable::CanonPq(table) => (
            table,
            TransferCharacteristics::ITU_R_BT_2100_0_PQ,
            Chroma::C422,
            1,
        ),
        PreviewTable::NikonHlg(table) => (
            table,
            TransferCharacteristics::ITU_R_BT_2100_0_HLG,
            Chroma::C420,
            2,
        ),
    };
    if table.len() != 3 * SIDE.pow(3)
        || active.0.min(active.1) == 0
        || active.0 > coded.0
        || active.1 > coded.1
        || coded.0 > 4096
        || coded.1 > 4096
        || !coded.0.is_multiple_of(2)
        || !coded.1.is_multiple_of(lines)
    {
        return Err(Invalid);
    }
    let table = table.as_chunks::<3>().0;
    let context = HeifContext::read_from_bytes(bytes).map_err(|_| Invalid)?;
    let handle = context.primary_image_handle().map_err(|_| Invalid)?;
    if (handle.width(), handle.height()) != coded || handle.luma_bits_per_pixel() != 10 {
        return Err(Invalid);
    }
    // By default libheif can convert the signal to sRGB even when asked
    // for planar YCbCr. Require the camera profile on the returned surface.
    let mut options = decoding_options(Some(2)).ok_or(Invalid)?;
    options.set_output_image_nclx_profile(Some(handle.color_profile_nclx().ok_or(Invalid)?));
    let image = LibHeif::new()
        .decode(&handle, ColorSpace::Undefined, Some(options))
        .map_err(|_| Invalid)?;
    let profile = image.color_profile_nclx().ok_or(Invalid)?;
    if profile.color_primaries() != ColorPrimaries::ITU_R_BT_2020_2_and_2100_0
        || profile.transfer_characteristics() != transfer
        || profile.matrix_coefficients() != MatrixCoefficients::ITU_R_BT_2020_2_NonConstantLuminance
        || profile.full_range_flag() == 0
    {
        return Err(Invalid);
    }
    let (w, h) = (image.width(), image.height());
    if image.color_space() != Some(ColorSpace::YCbCr(chroma)) || (w, h) != coded {
        return Err(Invalid);
    }
    let planes = image.planes();
    let y = rows(planes.y, w, h)?;
    // 4:2:0 shares chroma across two luma rows. Repeat borrowed row slices,
    // keeping the source stride and avoiding an upsampled intermediate.
    let cb = rows(planes.cb, w / 2, h / lines)?;
    let cr = rows(planes.cr, w / 2, h / lines)?;
    let chroma = cb
        .zip(cr)
        .flat_map(|pair| std::iter::repeat_n(pair, lines as usize));
    let mut rgb = RgbImage::new(active.0, active.1);
    for (dst, (y, (cb, cr))) in rgb.rows_mut().zip(y.zip(chroma)) {
        if cancelled() {
            return Err(MediaError::Cancelled);
        }
        let sample = |row: &[u8], x: usize| u16::from_ne_bytes([row[2 * x], row[2 * x + 1]]);
        for (x, pixel) in dst.enumerate() {
            pixel.0 = srgb(table, sample(y, x), sample(cb, x / 2), sample(cr, x / 2))?;
        }
    }
    Ok(rgb)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lattice_interpolation_preserves_axis_order_and_bounds() {
        let mut table = vec![[0; 3]; SIDE.pow(3)];
        for (i, node) in table.iter_mut().enumerate() {
            *node = [
                (i % SIDE) as u8,
                (i / SIDE % SIDE) as u8,
                (i / SIDE / SIDE) as u8,
            ];
        }
        for [y, cb, cr] in [
            [0, 0, 0],
            [1023, 1023, 1023],
            [135, 511, 752],
            [257, 39, 8],
            [47, 22, 187],
        ] {
            assert_eq!(
                srgb(&table, y, cb, cr).unwrap(),
                [y, cb, cr].map(|v| ((v + 8) / 16) as u8)
            );
        }
        assert!(srgb(&table, 0, 1024, 0).is_err());
        assert!(matches!(
            decode(&[], (0, 0), (0, 0), PreviewTable::CanonPq(&[]), &|| true),
            Err(MediaError::Cancelled)
        ));
        assert!(
            decode(
                &[],
                (1632, 1088),
                (1620, 1080),
                PreviewTable::CanonPq(&[]),
                &|| false
            )
            .is_err()
        );
    }
}
