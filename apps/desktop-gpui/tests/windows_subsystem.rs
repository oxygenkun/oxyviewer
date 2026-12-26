#![cfg(windows)]

use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
};

#[test]
fn only_development_and_quality_builds_request_a_console() -> io::Result<()> {
    let mut exe = File::open(env!("CARGO_BIN_EXE_oxyviewer-gpui"))?;
    let mut offset = [0; 4];
    exe.seek(SeekFrom::Start(0x3c))?;
    exe.read_exact(&mut offset)?;
    // The PE signature and COFF header precede the optional header. Both
    // PE32 and PE32+ store Subsystem at byte 68 of that header.
    let pe = u64::from(u32::from_le_bytes(offset));
    exe.seek(SeekFrom::Start(pe + 4 + 20 + 68))?;
    let mut subsystem = [0; 2];
    exe.read_exact(&mut subsystem)?;
    let console = cfg!(any(debug_assertions, feature = "quality-check"));
    assert_eq!(u16::from_le_bytes(subsystem), if console { 3 } else { 2 });
    Ok(())
}
