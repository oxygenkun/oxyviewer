//! Lossless CPU storage for static native preview pixels in upload order.
use image::RgbaImage;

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
        let (width, height) = pixels.dimensions();
        let source = pixels.as_raw().as_chunks::<4>().0;
        let mut alpha = u8::MAX;
        let colors = source
            .iter()
            .map(|&[b, g, r, a]| {
                alpha &= a;
                [b, g, r]
            })
            .collect();
        let data = if alpha == u8::MAX {
            Data::Opaque(colors)
        } else {
            drop(colors);
            Data::Alpha(pixels.clone())
        };
        Self {
            width,
            height,
            data,
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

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
