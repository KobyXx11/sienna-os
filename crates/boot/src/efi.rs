//! The firmware's start-up entries: small records that say what to start.

use crate::{u16_at, u32_at, u64_at};

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub active: bool,
    pub name: String,
    /// The partition's id and the file on it, for ordinary entries.
    pub part: Option<[u8; 16]>,
    pub file: String,
    /// What's passed to it, as text.
    pub options: String,
}

/// Which partition an entry points to.
pub struct Place {
    pub number: u32,
    /// In sectors.
    pub start: u64,
    pub len: u64,
    pub id: [u8; 16],
}

fn wide(s: &str) -> Vec<u8> {
    s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

/// Builds an entry that starts `file` and passes it `options`.
pub fn build(name: &str, p: &Place, file: &str, options: &str) -> Vec<u8> {
    // The disk partition, by its id.
    let mut path = vec![4, 1, 42, 0];
    path.extend(p.number.to_le_bytes());
    path.extend(p.start.to_le_bytes());
    path.extend(p.len.to_le_bytes());
    path.extend(p.id);
    path.extend([2, 2]);
    // The file on it.
    let f = wide(file);
    path.extend([4, 4]);
    path.extend((f.len() as u16 + 4).to_le_bytes());
    path.extend(f);
    path.extend([0x7f, 0xff, 4, 0]);
    let mut v = 1u32.to_le_bytes().to_vec();
    v.extend((path.len() as u16).to_le_bytes());
    v.extend(wide(name));
    v.extend(path);
    v.extend(options.encode_utf16().flat_map(u16::to_le_bytes));
    v
}

pub fn parse(b: &[u8]) -> Option<Entry> {
    if b.len() < 8 {
        return None;
    }
    let len = u16_at(b, 4) as usize;
    let mut at = 6;
    let mut name = vec![];
    loop {
        let c = u16_at(b.get(at..at + 2)?, 0);
        at += 2;
        if c == 0 {
            break;
        }
        name.push(c);
    }
    let mut p = b.get(at..at + len)?;
    let options = String::from_utf16_lossy(&b[at + len..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()).trim_end_matches('\0').to_string();
    let (mut part, mut file) = (None, String::new());
    while p.len() >= 4 {
        let n = u16_at(p, 2) as usize;
        if n < 4 || n > p.len() || p[0] == 0x7f {
            break;
        }
        match (p[0], p[1]) {
            (4, 1) if n >= 42 && p[41] == 2 => part = p[24..40].try_into().ok(),
            (4, 4) => file += &String::from_utf16_lossy(&p[4..n].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|c| *c != 0).collect::<Vec<_>>()),
            _ => {}
        }
        p = &p[n..];
    }
    Some(Entry { active: u32_at(b, 0) & 1 != 0, name: String::from_utf16_lossy(&name), part, file, options })
}

impl Entry {
    /// Sienna's own entry.
    pub fn is_sienna(&self) -> bool {
        self.name == crate::NAME && self.file.eq_ignore_ascii_case(crate::KERNEL)
    }
    /// Windows' own start-up entry.
    pub fn is_windows(&self) -> bool {
        self.file.to_ascii_lowercase().ends_with("\\microsoft\\boot\\bootmgfw.efi")
    }
}

/// Splits a list like BootOrder into entry numbers.
pub fn order(b: &[u8]) -> Vec<u16> {
    b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect()
}

/// The place an entry built by [`build`] points to, for checking it.
pub fn place(b: &[u8]) -> Option<Place> {
    let e = parse(b)?;
    let at = 6 + wide(&e.name).len();
    let p = b.get(at..at + 42)?;
    Some(Place { number: u32_at(p, 4), start: u64_at(p, 8), len: u64_at(p, 16), id: e.part? })
}
