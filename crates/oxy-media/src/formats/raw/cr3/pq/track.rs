//! A private MOV input for the bundled decoder. Signal one independent
//! HEVC frame per grid tile, all sharing the validated camera properties.
//! A single stream lets FFmpeg reuse the PQ conversion across the grid.
use super::Item;
use crate::{MediaError, formats::heif::single::atom};
use std::io::Write;

fn words(out: &mut Vec<u8>, values: &[u32]) {
    for value in values {
        out.extend(value.to_be_bytes());
    }
}

pub(super) fn write(
    output: &mut impl Write,
    item: &Item<'_>,
    tiles: &[&[u8]],
    cancelled: &impl Fn() -> bool,
) -> Result<(), MediaError> {
    // canon_pq::full bounds the entire sample to 64 MiB, the count to 64,
    // and each axis to 4096. One chunk keeps all offsets within 32 bits.
    let count = tiles.len() as u32;
    let size = tiles.iter().map(|tile| tile.len()).sum::<usize>();
    let mut header = Vec::new();
    atom(&mut header, b"ftyp", |out| {
        out.extend(b"isom\0\0\0\0isomiso2mp41");
    });
    header.extend((size as u32 + 8).to_be_bytes());
    header.extend(b"mdat");
    let offset = header.len() as u32;
    output.write_all(&header)?;
    for tile in tiles {
        if cancelled() {
            return Err(MediaError::Cancelled);
        }
        output.write_all(tile)?;
    }
    header.clear();
    atom(&mut header, b"moov", |out| {
        atom(out, b"trak", |out| {
            atom(out, b"mdia", |out| {
                // One tick per frame. The timestamps only preserve tile order.
                atom(out, b"mdhd", |out| words(out, &[0, 0, 0, 1, count, 0]));
                atom(out, b"hdlr", |out| {
                    words(out, &[0, 0]);
                    out.extend(b"vide");
                    out.extend([0; 13]);
                });
                atom(out, b"minf", |out| {
                    atom(out, b"stbl", |out| sample_table(out, item, tiles, offset));
                });
            });
        });
    });
    output.write_all(&header)?;
    Ok(())
}

fn sample_table(out: &mut Vec<u8>, item: &Item<'_>, tiles: &[&[u8]], offset: u32) {
    let count = tiles.len() as u32;
    atom(out, b"stsd", |out| {
        words(out, &[0, 1]);
        atom(out, b"hvc1", |out| {
            out.extend(1u64.to_be_bytes()); // local data reference
            out.extend([0; 16]);
            out.extend((item.coded.0 as u16).to_be_bytes());
            out.extend((item.coded.1 as u16).to_be_bytes());
            words(out, &[72 << 16, 72 << 16, 0]);
            out.extend(1u16.to_be_bytes()); // one frame per sample
            out.extend([0; 32]); // empty compressor name
            words(out, &[0x0018_ffff]);
            atom(out, b"hvcC", |out| out.extend(item.config));
            atom(out, b"colr", |out| out.extend(item.color));
        });
    });
    atom(out, b"stts", |out| words(out, &[0, 1, count, 1]));
    atom(out, b"stsc", |out| words(out, &[0, 1, 1, count, 1]));
    atom(out, b"stsz", |out| {
        words(out, &[0, 0, count]);
        for tile in tiles {
            out.extend((tile.len() as u32).to_be_bytes());
        }
    });
    atom(out, b"stco", |out| words(out, &[0, 1, offset]));
}
