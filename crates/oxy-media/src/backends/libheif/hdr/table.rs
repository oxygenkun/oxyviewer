//! Sample the packaged converter at build time. There are no camera bytes
//! in this input, only a regular 10-bit full-range BT.2020 lattice.
use std::{fs, io, path::Path, process::Command};

pub fn generate(program: &Path, directory: &Path, transfer: u8) -> io::Result<Vec<u8>> {
    const N: usize = 65;
    let mut samples = Vec::with_capacity(6 * N.pow(3));
    // Planar Y, Cb, Cr, with Y varying fastest within the lookup table.
    for stride in [1, N, N * N] {
        for i in 0..N.pow(3) {
            let value = ((i / stride % N) * 16).min(1023) as u16;
            samples.extend(value.to_le_bytes());
        }
    }
    let input = directory.join("hdr-preview-lattice.yuv");
    fs::write(&input, samples)?;
    let result = Command::new(program)
        .args(["-v", "error", "-xerror", "-nostdin", "-f", "rawvideo", "-pixel_format", "yuv444p10le",
               "-video_size", &format!("{}x{N}", N*N), "-colorspace", "bt2020nc", "-color_range", "pc", "-i"])
        .arg(&input)
        .args(["-frames:v", "1", "-vf",
            &format!("scale=in_range=full:in_color_matrix=bt2020nc:in_primaries=9:in_transfer={transfer}:out_primaries=1:out_transfer=13:out_range=full:intent=perceptual,format=bgra"),
            "-c:v", "bmp", "-f", "image2pipe", "pipe:1"])
        .output();
    fs::remove_file(input)?;
    let result = result?;
    if !result.status.success() {
        return Err(io::Error::other(
            String::from_utf8_lossy(&result.stderr).into_owned(),
        ));
    }
    let bmp = result.stdout;
    if bmp.len() != 54 + 4 * N.pow(3)
        || &bmp[..2] != b"BM"
        || bmp[10..14] != 54u32.to_le_bytes()
        || bmp[18..22] != ((N * N) as u32).to_le_bytes()
        || bmp[22..26] != (N as u32).to_le_bytes()
        || bmp[28..34] != [32, 0, 0, 0, 0, 0]
    {
        return Err(io::Error::other("unexpected HDR lattice bitmap"));
    }
    let mut rgb = Vec::with_capacity(3 * N.pow(3));
    for row in bmp[54..].rchunks_exact(4 * N * N) {
        for &[b, g, r, _] in row.as_chunks::<4>().0 {
            rgb.extend([r, g, b]);
        }
    }
    Ok(rgb)
}
