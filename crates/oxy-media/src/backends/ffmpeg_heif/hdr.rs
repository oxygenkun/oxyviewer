//! Qualified HEIF items and Canon tile sequences. Keep the source signal explicit across
//! the MOV demuxer, which may otherwise override the HEVC range or transfer.
use super::{COMMANDS, bmp_layout, media_command, native_error, run_to_file};
use crate::MediaError;
use image::{DynamicImage, RgbaImage};
use std::io::{Read, Seek, Write};

enum Signal {
    NikonHlg,
    CanonPq,
    #[cfg(test)]
    CanonPqSharedChroma,
    PanasonicHlg,
}

pub(crate) struct Frames {
    bmp: std::fs::File,
    width: u32,
    height: u32,
    stored: u32,
}

pub(crate) fn decode_nikon_hlg(
    bytes: &[u8],
    cancelled: &impl Fn() -> bool,
) -> Result<DynamicImage, MediaError> {
    decode(bytes, (1620, 1080), Signal::NikonHlg, 1, cancelled)
}

pub(crate) fn decode_canon_pq(
    bytes: &[u8],
    coded: (u32, u32),
    cancelled: &impl Fn() -> bool,
) -> Result<DynamicImage, MediaError> {
    decode(bytes, coded, Signal::CanonPq, 1, cancelled)
}

#[cfg(test)]
pub(crate) fn canon_shared_chroma_reference(
    bytes: &[u8],
    coded: (u32, u32),
) -> Result<DynamicImage, MediaError> {
    decode(bytes, coded, Signal::CanonPqSharedChroma, 1, &|| false)
}

pub(crate) fn canon_frames(
    path: &std::path::Path,
    coded: (u32, u32),
    count: usize,
    cancelled: &impl Fn() -> bool,
) -> Result<Frames, MediaError> {
    convert(path, coded, count, Signal::CanonPq, 1, cancelled)
}

pub(crate) fn hsp_frame(
    bytes: &[u8],
    display: (u32, u32),
    orientation: u8,
    cancelled: &impl Fn() -> bool,
) -> Result<Frames, MediaError> {
    single(bytes, display, Signal::PanasonicHlg, orientation, cancelled)
}

#[cfg(test)]
fn decode_hsp(
    bytes: &[u8],
    display: (u32, u32),
    orientation: u8,
    cancelled: &impl Fn() -> bool,
) -> Result<DynamicImage, MediaError> {
    decode(bytes, display, Signal::PanasonicHlg, orientation, cancelled)
}

fn decode(
    bytes: &[u8],
    (width, height): (u32, u32),
    signal: Signal,
    orientation: u8,
    cancelled: &impl Fn() -> bool,
) -> Result<DynamicImage, MediaError> {
    let mut frames = single(bytes, (width, height), signal, orientation, cancelled)?;
    Ok(DynamicImage::ImageRgba8(frames.read(cancelled)?))
}

fn single(
    bytes: &[u8],
    size: (u32, u32),
    signal: Signal,
    orientation: u8,
    cancelled: &impl Fn() -> bool,
) -> Result<Frames, MediaError> {
    if cancelled() {
        return Err(MediaError::Cancelled);
    }
    // The MOV demuxer seeks back to the item. Keep the temporary input
    // alive until the child has been reaped, including on cancellation.
    let mut input = tempfile::Builder::new().suffix(".heic").tempfile()?;
    input.write_all(bytes)?;
    convert(input.path(), size, 1, signal, orientation, cancelled)
}

fn convert(
    path: &std::path::Path,
    (width, height): (u32, u32),
    count: usize,
    signal: Signal,
    orientation: u8,
    cancelled: &impl Fn() -> bool,
) -> Result<Frames, MediaError> {
    let (range, transfer, stored) = match signal {
        Signal::NikonHlg => ("full", 18, height),
        Signal::PanasonicHlg => ("limited", 18, height),
        // canon_pq::configuration verifies this exact SPS alignment. The R8
        // declares 1080 rows in CISZ but FFmpeg returns all 1088 coded rows.
        Signal::CanonPq => ("full", 16, height.next_multiple_of(16)),
        #[cfg(test)]
        Signal::CanonPqSharedChroma => ("full", 16, height.next_multiple_of(16)),
    };
    let turn = match orientation {
        1 => "",
        3 => ",hflip,vflip",
        6 => ",transpose=clock",
        8 => ",transpose=cclock",
        _ => return Err(MediaError::UnqualifiedFrameRepresentation),
    };
    let filter = format!(
        "scale=in_range={range}:in_color_matrix=bt2020nc:in_primaries=9:in_transfer={transfer}:\
         out_primaries=1:out_transfer=13:out_range=full:intent=perceptual,format=bgra{turn}"
    );
    // Isolate the table's error from swscale's horizontal chroma filter.
    // The native path uses the same Cb and Cr for each adjacent pair.
    #[cfg(test)]
    let filter = if matches!(signal, Signal::CanonPqSharedChroma) {
        format!("scale=flags=neighbor,format=yuv444p10le,{filter}")
    } else {
        filter
    };
    let (status, bmp, errors) = run_to_file(
        media_command(&COMMANDS.0)
            .args([
                "-v",
                "error",
                "-xerror",
                "-threads",
                "2",
                "-noautorotate",
                "-i",
            ])
            .arg(path)
            .args([
                "-map",
                "0:v:0",
                "-frames:v",
                &count.to_string(),
                "-vf",
                &filter,
                "-c:v",
                "bmp",
                "-f",
                "image2pipe",
                "pipe:1",
            ]),
        cancelled,
        || Ok(()),
    )?;
    if !status.success() {
        return Err(native_error(String::from_utf8_lossy(&errors)));
    }
    let stride = 54 + u64::from(width) * u64::from(stored) * 4;
    if bmp.metadata()?.len() != stride * count as u64 {
        return Err(native_error("unexpected HDR bitmap length"));
    }
    Ok(Frames {
        bmp,
        width,
        height,
        stored,
    })
}

impl Frames {
    fn header(&mut self, cancelled: &impl Fn() -> bool) -> Result<bool, MediaError> {
        if cancelled() {
            return Err(MediaError::Cancelled);
        }
        let mut header = [0; 54];
        self.bmp.read_exact(&mut header)?;
        let (offset, bottom_up) = bmp_layout(&header, self.width, self.stored)?;
        if offset != header.len() {
            return Err(native_error("unexpected HDR bitmap offset"));
        }
        Ok(bottom_up)
    }

    // Preserve the converter's BGRA byte order. The JPEG encoder requests
    // logical top-down bands, reversing row pointers for bottom-up bitmaps.
    pub(crate) fn encode_hsp(
        mut self,
        output: &mut dyn Write,
        cancelled: &impl Fn() -> bool,
        profile: &[u8],
    ) -> Result<(), MediaError> {
        if self.stored != self.height {
            return Err(native_error("unexpected HSP padding"));
        }
        let bottom_up = self.header(cancelled)?;
        let start = self.bmp.stream_position()?;
        let stride = u64::from(self.width) * 4;
        crate::backends::libjpeg::stitch::encode_bgra_bands(
            (self.width, self.height),
            &mut |y, band| {
                if bottom_up {
                    let end = start + u64::from(self.height - y) * stride;
                    self.bmp
                        .seek(std::io::SeekFrom::Start(end - band.len() as u64))?;
                }
                self.bmp.read_exact(band)?;
                Ok(bottom_up)
            },
            output,
            cancelled,
            profile,
        )
    }

    /// Copy only active pixels straight from a sequence into its RGB canvas.
    /// Consume all coded rows so the next call starts at the next header.
    pub(crate) fn read_into(
        &mut self,
        canvas: &mut image::RgbImage,
        (x, y): (u32, u32),
        cancelled: &impl Fn() -> bool,
    ) -> Result<(), MediaError> {
        if x >= canvas.width() || y >= canvas.height() {
            return Err(native_error("invalid grid origin"));
        }
        let bottom_up = self.header(cancelled)?;
        let width = self.width.min(canvas.width() - x) as usize;
        let height = self.height.min(canvas.height() - y);
        let stride = canvas.width() as usize * 3;
        let mut row = vec![0u8; self.width as usize * 4];
        for index in 0..self.stored {
            if cancelled() {
                return Err(MediaError::Cancelled);
            }
            self.bmp.read_exact(&mut row)?;
            let line = if bottom_up {
                self.stored - 1 - index
            } else {
                index
            };
            if line < height {
                let offset = (y + line) as usize * stride + x as usize * 3;
                let out = &mut canvas.as_mut()[offset..offset + 3 * width];
                for (dst, &[b, g, r, _]) in out
                    .as_chunks_mut::<3>()
                    .0
                    .iter_mut()
                    .zip(row.as_chunks::<4>().0)
                {
                    *dst = [r, g, b];
                }
            }
        }
        Ok(())
    }

    pub(crate) fn read(&mut self, cancelled: &impl Fn() -> bool) -> Result<RgbaImage, MediaError> {
        let bottom_up = self.header(cancelled)?;
        let (width, height, stored) = (self.width, self.height, self.stored);
        let bmp = &mut self.bmp;
        // Skip the validated bottom padding before reading a bottom-up BMP.
        let padding = i64::from(stored - height) * i64::from(width) * 4;
        if bottom_up && padding != 0 {
            bmp.seek_relative(padding)?;
        }
        let mut pixels = RgbaImage::new(width, height);
        let mut rows = pixels.as_mut().chunks_exact_mut(width as usize * 4);
        while let Some(row) = if bottom_up {
            rows.next_back()
        } else {
            rows.next()
        } {
            if cancelled() {
                return Err(MediaError::Cancelled);
            }
            bmp.read_exact(row)?;
            for pixel in row.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
            }
        }
        if !bottom_up && padding != 0 {
            bmp.seek_relative(padding)?;
        }
        Ok(pixels)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::{heif::single::Item, hsp};
    use std::path::Path;

    #[test]
    fn bitmap_rows_discard_padding_without_consuming_the_next_frame() {
        let mut bmp = tempfile::tempfile().unwrap();
        let mut header = [0; 54];
        header[..2].copy_from_slice(b"BM");
        header[10] = 54;
        header[18] = 1;
        header[28] = 32;
        for height in [16i32, -16] {
            header[22..26].copy_from_slice(&height.to_le_bytes());
            bmp.write_all(&header).unwrap();
            for row in 0..16 {
                let y = if height > 0 { 15 - row } else { row };
                bmp.write_all(&[1, 2, y, 255]).unwrap();
            }
        }
        bmp.rewind().unwrap();
        let mut frames = Frames {
            bmp,
            width: 1,
            height: 2,
            stored: 16,
        };
        assert!(matches!(frames.read(&|| true), Err(MediaError::Cancelled)));
        for _ in 0..2 {
            let image = frames.read(&|| false).unwrap();
            assert_eq!(image.as_raw(), &[0, 2, 1, 255, 1, 2, 1, 255]);
        }
        assert!(frames.read(&|| false).is_err());
        frames.bmp.rewind().unwrap();
        for _ in 0..2 {
            let mut canvas = image::RgbImage::new(2, 3);
            frames.read_into(&mut canvas, (1, 1), &|| false).unwrap();
            assert_eq!(canvas.get_pixel(1, 1).0, [0, 2, 1]);
            assert_eq!(canvas.get_pixel(1, 2).0, [1, 2, 1]);
            assert_eq!(canvas.get_pixel(0, 2).0, [0; 3]);
        }
    }

    #[test]
    fn hsp_bands_match_whole_frame_and_propagate_failure() {
        let (width, height) = (73u32, 67u32);
        let make = |bottom_up: bool| {
            let mut bmp = tempfile::tempfile().unwrap();
            let mut header = [0; 54];
            header[..2].copy_from_slice(b"BM");
            header[10] = 54;
            header[18..22].copy_from_slice(&width.to_le_bytes());
            let signed = if bottom_up {
                height as i32
            } else {
                -(height as i32)
            };
            header[22..26].copy_from_slice(&signed.to_le_bytes());
            header[28] = 32;
            bmp.write_all(&header).unwrap();
            for index in 0..height {
                let y = if bottom_up { height - 1 - index } else { index };
                for x in 0..width {
                    bmp.write_all(&[x as u8, y as u8, 200, 255]).unwrap();
                }
            }
            bmp.rewind().unwrap();
            Frames {
                bmp,
                width,
                height,
                stored: height,
            }
        };
        let profile = lcms2::Profile::new_srgb().icc().unwrap();
        let rgb = make(false).read(&|| false).unwrap();
        let mut expected = Vec::new();
        crate::backends::libjpeg::stitch::encode_cache_rgba_with_profile(
            &rgb,
            &mut expected,
            &|| false,
            &profile,
        )
        .unwrap();
        for reverse in [false, true] {
            let mut actual = Vec::new();
            make(reverse)
                .encode_hsp(&mut actual, &|| false, &profile)
                .unwrap();
            assert_eq!(actual, expected);
        }
        let truncated = make(false);
        truncated.bmp.set_len(55).unwrap();
        assert!(matches!(
            truncated.encode_hsp(&mut Vec::new(), &|| false, &profile),
            Err(MediaError::Io(_))
        ));
        let polls = std::cell::Cell::new(0);
        let stop = || {
            polls.set(polls.get() + 1);
            polls.get() > 5
        };
        assert!(matches!(
            make(true).encode_hsp(&mut Vec::new(), &stop, &profile),
            Err(MediaError::Cancelled)
        ));
    }

    #[test]
    #[ignore = "requires R8 and R5 Mark II CR3 fixtures and bundled FFmpeg"]
    fn canon_pq_discards_only_the_verified_sps_padding() {
        for name in ["6585.CR3", "7881.CR3"] {
            let path = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/cameras")
                .join(name);
            let data = std::fs::read(path).unwrap();
            let preview = oxy_metadata_parser::canon_pq::preview(&data).unwrap();
            assert_eq!(preview.coded, (1664, 1080));
            let item = Item {
                coded: preview.coded,
                rotation: 0,
                config: preview.config,
                color: preview.color,
                pixels: preview.pixels,
            };
            let bytes = item.wrap(preview.payload).unwrap();
            let image = decode_canon_pq(&bytes, item.coded, &|| false)
                .unwrap()
                .into_rgba8();
            let padded = decode(&bytes, (1664, 1088), Signal::CanonPq, 1, &|| false)
                .unwrap()
                .into_rgba8();
            assert_eq!(image.dimensions(), item.coded);
            assert!(image.as_raw() == &padded.as_raw()[..1664 * 1080 * 4]);
        }
    }

    #[test]
    #[ignore = "requires the AJKL0637 CR3/HIF pair and bundled FFmpeg"]
    fn canon_pq_matches_the_independent_hif_preview() {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cameras/AJKL0637.CR3");
        let data = std::fs::read(&path).unwrap();
        let preview = oxy_metadata_parser::canon_pq::preview(&data).unwrap();
        let item = Item {
            coded: preview.coded,
            rotation: 0,
            config: preview.config,
            color: preview.color,
            pixels: preview.pixels,
        };
        let bytes = item.wrap(preview.payload).unwrap();
        let image = decode_canon_pq(&bytes, item.coded, &|| false)
            .unwrap()
            .into_rgb8();
        let reference =
            super::super::paired_preview(&path.with_extension("HIF"), "0:5", item.coded);
        assert!(image == reference, "CR3 and paired HIF previews differ");
    }

    #[test]
    #[ignore = "requires the S5 HSP and bundled FFmpeg"]
    fn hsp_ffmpeg_rotates_the_primary_exactly_once() {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cameras/_PAN0301.HSP");
        let data = std::fs::read(path).unwrap();
        let mut frame = hsp::probe(&data).unwrap();
        let bytes = hsp::heif::wrap(&frame).unwrap();
        let original = decode_hsp(&bytes, (5984, 4000), 1, &|| false)
            .unwrap()
            .into_rgba8();
        let profile = lcms2::Profile::new_srgb().icc().unwrap();
        let mut expected = Vec::new();
        crate::backends::libjpeg::stitch::encode_cache_rgba_with_profile(
            &original,
            &mut expected,
            &|| false,
            &profile,
        )
        .unwrap();
        let mut actual = Vec::new();
        hsp_frame(&bytes, (5984, 4000), 1, &|| false)
            .unwrap()
            .encode_hsp(&mut actual, &|| false, &profile)
            .unwrap();
        assert!(
            actual == expected,
            "S5 banded JPEG differs from RGBA encoding"
        );
        frame.orientation = 6;
        let bytes = hsp::heif::wrap(&frame).unwrap();
        let rotated = decode_hsp(&bytes, (4000, 5984), 6, &|| false)
            .unwrap()
            .into_rgba8();
        for (x, y, sample) in original.enumerate_pixels().step_by(997) {
            assert_eq!(sample, rotated.get_pixel(3999 - y, x));
        }
    }
}
