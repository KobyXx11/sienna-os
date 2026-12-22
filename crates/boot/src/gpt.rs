//! Reads the list of partitions on a disk, checking it the way firmware does.

use crate::{crc32, u32_at, u64_at};

#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    /// Its line in the list, counted from 1. Windows keeps the list in the order
    /// things are on the disk, so this changes when a partition is added before
    /// it, and Windows itself may go on using the old number until it restarts.
    /// Only `id` and `start` say for sure which partition it is.
    pub number: u32,
    pub kind: [u8; 16],
    pub id: [u8; 16],
    /// In 512-byte sectors.
    pub start: u64,
    pub len: u64,
    pub name: String,
}

pub const EFI: [u8; 16] = [0x28, 0x73, 0x2a, 0xc1, 0x1f, 0xf8, 0xd2, 0x11, 0xba, 0x4b, 0x00, 0xa0, 0xc9, 0x3e, 0xc9, 0x3b];

/// An ordinary Windows partition for files.
pub const BASIC: [u8; 16] = [0xa2, 0xa0, 0xd0, 0xeb, 0xe5, 0xb9, 0x33, 0x44, 0x87, 0xc0, 0x68, 0xb6, 0xb7, 0x26, 0x99, 0xc7];

/// An id the way Windows and Linux write it. The first three groups are stored
/// back to front.
pub fn guid(b: &[u8; 16]) -> String {
    let h = |v: &[u8]| v.iter().map(|x| format!("{x:02x}")).collect::<String>();
    let r = |v: &[u8]| h(&v.iter().rev().copied().collect::<Vec<_>>());
    format!("{}-{}-{}-{}-{}", r(&b[..4]), r(&b[4..6]), r(&b[6..8]), h(&b[8..10]), h(&b[10..]))
}

/// A disk's list of partitions, and the sectors it may hand out.
#[derive(Debug, Clone, PartialEq)]
pub struct Table {
    pub parts: Vec<Part>,
    pub first: u64,
    pub last: u64,
}

impl Table {
    /// The biggest stretch no partition uses, in whole megabytes, as its start
    /// and length in sectors.
    pub fn gap(&self) -> Option<(u64, u64)> {
        const MB: u64 = 2048;
        let mut s: Vec<(u64, u64)> = self.parts.iter().map(|p| (p.start, p.start + p.len)).collect();
        s.sort();
        s.push((self.last + 1, self.last + 1));
        let (mut at, mut best) = (self.first, None::<(u64, u64)>);
        for (start, end) in s {
            let from = at.div_ceil(MB) * MB;
            let to = start / MB * MB;
            if to > from && best.is_none_or(|b| to - from > b.1) {
                best = Some((from, to - from));
            }
            at = at.max(end);
        }
        best
    }
}

/// `read(at, len)` reads bytes from the disk. `size` is the whole disk.
pub fn read(get: impl FnMut(u64, usize) -> std::io::Result<Vec<u8>>, size: u64) -> Result<Vec<Part>, String> {
    table(get, size).map(|t| t.parts)
}

pub fn table(mut read: impl FnMut(u64, usize) -> std::io::Result<Vec<u8>>, size: u64) -> Result<Table, String> {
    let head = read(512, 512).map_err(|e| format!("can't read the partition list: {e}"))?;
    if &head[..8] != b"EFI PART" {
        return Err("the disk has no modern partition list".into());
    }
    let n = u32_at(&head, 12) as usize;
    let mut h = head[..n.clamp(92, 512)].to_vec();
    h[16..20].fill(0);
    if crc32(&h) != u32_at(&head, 16) || u64_at(&head, 24) != 1 {
        return Err("the partition list is damaged".into());
    }
    let (at, count, each) = (u64_at(&head, 72), u32_at(&head, 80) as usize, u32_at(&head, 84) as usize);
    if count > 1024 || !(128..=512).contains(&each) || at >= size / 512 {
        return Err("the partition list has an unknown layout".into());
    }
    let list = read(at * 512, count * each).map_err(|e| format!("can't read the partition list: {e}"))?;
    if crc32(&list) != u32_at(&head, 88) {
        return Err("the partition list is damaged".into());
    }
    let mut v = vec![];
    for (i, e) in list.chunks_exact(each).enumerate() {
        if e[..16] == [0; 16] {
            continue;
        }
        let (start, end) = (u64_at(e, 32), u64_at(e, 40));
        if end < start || end >= size / 512 {
            return Err("a partition reaches past the end of the disk".into());
        }
        let name: Vec<u16> = e[56..128].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|c| *c != 0).collect();
        v.push(Part { number: i as u32 + 1, kind: e[..16].try_into().unwrap(), id: e[16..32].try_into().unwrap(), start, len: end - start + 1, name: String::from_utf16_lossy(&name) });
    }
    let mut s: Vec<_> = v.iter().map(|p| (p.start, p.len)).collect();
    s.sort();
    if s.windows(2).any(|w| w[0].0 + w[0].1 > w[1].0) {
        return Err("two partitions overlap".into());
    }
    let (first, last) = (u64_at(&head, 40), u64_at(&head, 48));
    if first < 34 || last >= size / 512 || first >= last || v.iter().any(|p| p.start < first || p.start + p.len - 1 > last) {
        return Err("the partition list doesn't fit the disk".into());
    }
    Ok(Table { parts: v, first, last })
}
