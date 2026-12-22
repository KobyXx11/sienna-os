//! Reads just enough of a PC's disk to find Sienna safely.
//!
//! On a real PC, Sienna lives in one big file on its own Windows partition.
//! The file is a "fixed" virtual disk: plain disk contents followed by a
//! 512-byte footer. Everything in this crate only ever reads.

pub mod efi;
pub mod fat;
pub mod gpt;
pub mod ntfs;
pub mod pieces;
pub mod stream;
pub mod vhd;

use std::io::{self, Read, Seek, SeekFrom};

/// The file's name at the top of Sienna's partition.
pub const FILE: &str = "sienna.vhd";

/// The file with extra space, which can be on a drive of its own. Sienna also
/// starts without it.
pub const MORE: &str = "sienna-more.vhd";

/// What Sienna's start-up entry is called, and its two files on the PC's
/// start-up partition: the Linux kernel, and the small system that finds
/// Sienna's disk. The firmware starts the kernel directly. The usual Linux
/// start-up helper would do it with one file, but that one also writes to the
/// start-up partition and to the firmware every time.
pub const NAME: &str = "Sienna";
pub const KERNEL: &str = r"\EFI\Sienna\linux.efi";
pub const START: &str = r"\EFI\Sienna\start.img";

/// Reads exactly `len` bytes from a place on a disk. Windows only allows whole
/// sectors on raw disks, so this always asks for whole 4 KB blocks.
pub fn read_at<R: Read + Seek>(r: &mut R, at: u64, len: usize) -> io::Result<Vec<u8>> {
    const B: u64 = 4096;
    if at > 1 << 60 || len > 1 << 30 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let start = at / B * B;
    let end = (at + len as u64).div_ceil(B) * B;
    let mut v = vec![0; (end - start) as usize];
    r.seek(SeekFrom::Start(start))?;
    let mut got = 0;
    while got < v.len() {
        match r.read(&mut v[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            // The very end of a disk may not fill a block.
            Err(_) if got > 0 => break,
            Err(e) => return Err(e),
        }
    }
    let skip = (at - start) as usize;
    if got < skip + len {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    v.truncate(skip + len);
    v.drain(..skip);
    Ok(v)
}

pub(crate) fn u16_at(b: &[u8], at: usize) -> u16 {
    b.get(at..at + 2).map_or(0, |s| u16::from_le_bytes([s[0], s[1]]))
}
pub(crate) fn u32_at(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4).map_or(0, |s| u32::from_le_bytes(s.try_into().unwrap()))
}
pub(crate) fn u64_at(b: &[u8], at: usize) -> u64 {
    b.get(at..at + 8).map_or(0, |s| u64::from_le_bytes(s.try_into().unwrap()))
}

/// The checksum used by partition tables.
pub fn crc32(b: &[u8]) -> u32 {
    let mut c = !0u32;
    for x in b {
        c ^= *x as u32;
        for _ in 0..8 {
            c = (c >> 1) ^ (0xedb8_8320 & (c & 1).wrapping_neg());
        }
    }
    !c
}

/// A reader over a file's pieces on a disk, in order.
pub struct Pieces<'a, R> {
    pub disk: &'a mut R,
    /// Where each piece starts on the disk, and how long it is, in bytes.
    pub list: &'a [(u64, u64)],
}
impl<R: Read + Seek> Pieces<'_, R> {
    pub fn read_at(&mut self, mut at: u64, len: usize) -> io::Result<Vec<u8>> {
        if len > 1 << 30 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut out = Vec::with_capacity(len);
        for (start, size) in self.list {
            if at >= *size {
                at -= size;
                continue;
            }
            let n = (size - at).min((len - out.len()) as u64);
            let from = start.checked_add(at).ok_or(io::ErrorKind::InvalidInput)?;
            out.extend(read_at(self.disk, from, n as usize)?);
            at = 0;
            if out.len() == len {
                return Ok(out);
            }
        }
        Err(io::ErrorKind::UnexpectedEof.into())
    }
}
