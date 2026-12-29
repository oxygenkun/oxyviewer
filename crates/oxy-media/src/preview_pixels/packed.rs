//! Lossless CPU storage for static native preview pixels in upload order.
use image::RgbaImage;

// Check admission at most one MiB of source pixels apart.
const PACK_PIXELS: usize = 256 * 1024;

pub struct PackedPreview {
    width: u32,
    height: u32,
    data: Data,
}

enum Data {
    Opaque(Vec<[u8; 3]>),
    Alpha(RgbaImage),
}

impl PackedPreview {
    /// Elide only an all-255 alpha channel. Preserve the three color channels
    /// verbatim, including color values behind transparent pixels.
    pub fn new(pixels: &RgbaImage) -> Self {
        Self::pack_if(pixels, |_| true).expect("unconditional preview packing")
    }

    /// Check the current cost of the entire result before each chunk.
    /// The first non-opaque chunk raises the cost from three to four bytes
    /// per pixel. A denied preview never exposes partially packed pixels.
    pub fn pack_if(pixels: &RgbaImage, mut admit: impl FnMut(usize) -> bool) -> Option<Self> {
        let (width, height) = pixels.dimensions();
        let source = pixels.as_raw().as_chunks::<4>().0;
        let bytes = source.len() * 3;
        if !admit(bytes) {
            return None;
        }
        let mut colors = Vec::with_capacity(source.len());
        for chunk in source.chunks(PACK_PIXELS) {
            if !colors.is_empty() && !admit(bytes) {
                return None;
            }
            // Equal-length slices let the compiler vectorize the three-byte
            // stores and alpha check together. Only touch the admitted chunk.
            let start = colors.len();
            colors.resize(start + chunk.len(), [0; 3]);
            let mut alpha = u8::MAX;
            for (pixel, &[b, g, r, a]) in colors[start..].iter_mut().zip(chunk) {
                *pixel = [b, g, r];
                alpha &= a;
            }
            if alpha != u8::MAX {
                drop(colors);
                return Some(Self {
                    width,
                    height,
                    data: Data::Alpha(copy_alpha(pixels, admit)?),
                });
            }
        }
        Some(Self {
            width,
            height,
            data: Data::Opaque(colors),
        })
    }

    pub fn storage_bytes(&self) -> usize {
        match &self.data {
            Data::Opaque(colors) => colors.capacity() * 3,
            Data::Alpha(pixels) => pixels.as_raw().capacity(),
        }
    }

    pub fn unpack(&self) -> RgbaImage {
        match &self.data {
            Data::Opaque(colors) => {
                let pixels: Vec<_> = colors.iter().map(|&[b, g, r]| [b, g, r, 255]).collect();
                RgbaImage::from_raw(self.width, self.height, pixels.into_flattened())
                    .expect("packed preview preserves the pixel count")
            }
            Data::Alpha(pixels) => pixels.clone(),
        }
    }
}

fn copy_alpha(pixels: &RgbaImage, mut admit: impl FnMut(usize) -> bool) -> Option<RgbaImage> {
    let raw = pixels.as_raw();
    if !admit(raw.len()) {
        return None;
    }
    let mut bytes = Vec::with_capacity(raw.len());
    for chunk in raw.chunks(PACK_PIXELS * 4) {
        if !bytes.is_empty() && !admit(raw.len()) {
            return None;
        }
        bytes.extend_from_slice(chunk);
    }
    let mut copy = RgbaImage::from_raw(pixels.width(), pixels.height(), bytes)?;
    copy.set_color_space(pixels.color_space()).ok()?;
    Some(copy)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn preview_packing_can_stop_after_one_chunk_or_during_the_alpha_copy() {
        // The first chunk ends mid-row, leaving a short final chunk.
        let mut image = RgbaImage::from_pixel(513, 513, Rgba([17, 61, 219, 255]));
        let packed_bytes = 513 * 513 * 3;
        let raw_bytes = 513 * 513 * 4;
        let try_pack = |image: &RgbaImage, limit| {
            let mut costs = Vec::new();
            let result = PackedPreview::pack_if(image, |cost| {
                costs.push(cost);
                costs.len() <= limit
            });
            (result, costs)
        };
        let (partial, costs) = try_pack(&image, 1);
        assert!(partial.is_none());
        assert_eq!(costs, [packed_bytes, packed_bytes]);
        assert_eq!(PackedPreview::new(&image).unpack(), image);

        // Stop packing RGB as soon as the first chunk proves we need alpha.
        image.get_pixel_mut(0, 0)[3] = 0;
        image.get_pixel_mut(512, 512)[3] = 127;
        image
            .set_color_space(image::metadata::Cicp::DISPLAY_P3)
            .unwrap();
        let (denied, costs) = try_pack(&image, 1);
        assert!(denied.is_none());
        assert_eq!(costs, [packed_bytes, raw_bytes]);
        let (partial, costs) = try_pack(&image, 2);
        assert!(partial.is_none());
        assert_eq!(costs, [packed_bytes, raw_bytes, raw_bytes]);
        let transparent = PackedPreview::new(&image);
        assert_eq!(transparent.storage_bytes(), raw_bytes);
        assert_eq!(transparent.unpack(), image);
    }

    #[test]
    fn odd_width_rows_and_non_opaque_pixels_round_trip_exactly() {
        let mut image = RgbaImage::from_fn(17, 3, |x, y| Rgba([x as u8, 240, y as u8, 255]));
        let opaque = PackedPreview::new(&image);
        assert_eq!(opaque.storage_bytes(), 17 * 3 * 3);
        assert_eq!(opaque.unpack(), image);
        for alpha in [254, 128, 0] {
            image.get_pixel_mut(16, 2)[3] = alpha;
            let transparent = PackedPreview::new(&image);
            assert_eq!(transparent.storage_bytes(), 17 * 3 * 4);
            assert_eq!(transparent.unpack(), image);
        }
    }
}
