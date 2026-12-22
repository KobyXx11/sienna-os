//! Finds a file at the top of a Windows (NTFS) partition and tells where its
//! pieces are. Never writes. Anything unusual is an error, not a guess.

use crate::{read_at, u16_at, u32_at, u64_at, Pieces};
use std::io::{Read, Seek};

type Res<T> = Result<T, String>;

pub struct Volume<R> {
    disk: R,
    /// Where the partition starts, in bytes.
    base: u64,
    /// How big Windows says the partition is, in bytes.
    pub size: u64,
    pub cluster: u64,
    record: usize,
    mft: Vec<(u64, u64)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct File {
    pub size: u64,
    /// How much of it has really been written. Beyond this Windows shows
    /// zeros, whatever is on the disk.
    pub written: u64,
    /// Start (in bytes from the start of the partition) and length of each piece.
    pub pieces: Vec<(u64, u64)>,
}

/// One part of a file's record.
struct Attr<'a> {
    kind: u32,
    named: bool,
    flags: u16,
    raw: &'a [u8],
}
impl<'a> Attr<'a> {
    /// How much room it has, how long it is, and how much of that was written.
    /// Only for the first stretch of something `runs` accepts.
    fn sizes(&self) -> [u64; 3] {
        [0x28, 0x30, 0x38].map(|at| u64_at(self.raw, at))
    }
    fn is(&self, kind: u32, name: &str) -> bool {
        let (n, at) = (self.raw[9] as usize, u16_at(self.raw, 10) as usize);
        self.kind == kind && self.raw.get(at..at + n * 2).is_some_and(|b| same(b, name))
    }
    fn resident(&self) -> Option<&'a [u8]> {
        if self.raw[8] != 0 {
            return None;
        }
        let (n, at) = (u32_at(self.raw, 0x10) as usize, u16_at(self.raw, 0x14) as usize);
        self.raw.get(at..at + n)
    }
}

fn same(b: &[u8], name: &str) -> bool {
    b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).eq(name.encode_utf16())
}

/// Files in very many pieces need more than one record. Their first one then
/// has a list saying which stretch is described in which record.
struct Entry {
    /// The stretch starts at this cluster of the file.
    first: u64,
    record: u64,
    seq: u16,
}

fn entries(list: &[u8], kind: u32, name: &str) -> Res<Vec<Entry>> {
    let (mut at, mut v) = (0, vec![]);
    while at + 0x1a <= list.len() {
        let len = u16_at(list, at + 4) as usize;
        if len < 0x1a || at + len > list.len() {
            return Err("a file's list of records is damaged".into());
        }
        let e = &list[at..at + len];
        let (n, o) = (e[6] as usize, e[7] as usize);
        if u32_at(e, 0) == kind && e.get(o..o + n * 2).is_some_and(|b| same(b, name)) {
            let r = u64_at(e, 16);
            v.push(Entry { first: u64_at(e, 8), record: r & 0xffff_ffff_ffff, seq: (r >> 48) as u16 });
        }
        at += len;
    }
    v.sort_by_key(|e| e.first);
    Ok(v)
}

/// Windows swaps the last two bytes of every sector for a check mark, to
/// notice half-finished writes. This puts the real bytes back.
fn unfix(b: &mut [u8], magic: &[u8; 4]) -> Res<()> {
    if b.get(..4) != Some(magic) {
        return Err(format!("expected {}", String::from_utf8_lossy(magic)));
    }
    let (at, n) = (u16_at(b, 4) as usize, u16_at(b, 6) as usize);
    if n == 0 || (n - 1) * 512 != b.len() || at + n * 2 > 512 {
        return Err("a record has an odd layout".into());
    }
    let mark = u16_at(b, at);
    for i in 1..n {
        let end = i * 512 - 2;
        if u16_at(b, end) != mark {
            return Err("a record was only half written".into());
        }
        let real = [b[at + i * 2], b[at + i * 2 + 1]];
        b[end..end + 2].copy_from_slice(&real);
    }
    Ok(())
}

fn attrs(rec: &[u8]) -> Res<Vec<Attr<'_>>> {
    let mut at = u16_at(rec, 0x14) as usize;
    let used = (u32_at(rec, 0x18) as usize).min(rec.len());
    let mut v = vec![];
    while at + 8 <= used {
        let kind = u32_at(rec, at);
        if kind == 0xffff_ffff {
            return Ok(v);
        }
        let len = u32_at(rec, at + 4) as usize;
        if len < 0x18 || len % 8 != 0 || at + len > used {
            return Err("a record is damaged".into());
        }
        let raw = &rec[at..at + len];
        v.push(Attr { kind, named: raw[9] != 0, flags: u16_at(raw, 12), raw });
        at += len;
    }
    Err("a record has no end".into())
}

impl<R: Read + Seek> Volume<R> {
    pub fn open(mut disk: R, base: u64) -> Res<Self> {
        let b = read_at(&mut disk, base, 512).map_err(|e| format!("can't read the partition: {e}"))?;
        if &b[3..11] != b"NTFS    " || b[510..512] != [0x55, 0xaa] {
            return Err("not a Windows partition".into());
        }
        let sector = u16_at(&b, 11) as u64;
        let per = b[13];
        // Big clusters are stored as a negative power of two.
        let per = if per > 0x80 { 1u64 << (256 - per as u32).min(20) } else { per as u64 };
        let cluster = sector * per;
        if !matches!(sector, 512 | 1024 | 2048 | 4096) || !cluster.is_power_of_two() || !(512..=2 << 20).contains(&cluster) {
            return Err("the partition has an unknown layout".into());
        }
        let size_of = |v: i8| if v < 0 { 1u64 << (-(v as i32)).min(30) } else { v as u64 * cluster };
        let record = size_of(b[0x40] as i8) as usize;
        if !matches!(record, 1024 | 2048 | 4096) {
            return Err("the partition has an unknown layout".into());
        }
        // No disk is anywhere near this big, and smaller numbers can't overflow.
        const HUGE: u64 = 1 << 56;
        let size = u64_at(&b, 0x28).checked_mul(sector).filter(|s| *s < HUGE).ok_or("the partition has an impossible size")?;
        let start = u64_at(&b, 0x30).checked_mul(cluster).filter(|s| *s < size).ok_or("the partition's file list is out of place")?;
        let mut v = Self { disk, base, size, cluster, record, mft: vec![(start, record as u64)] };
        // The list of all files describes itself in its first record.
        let me = v.record_at(0, None)?;
        v.mft = v.spread(0, &me, 0x80, "")?.ok_or("the partition has no file list")?.pieces;
        if v.mft.first().map(|p| p.0) != Some(start) {
            return Err("the partition's file list is damaged".into());
        }
        Ok(v)
    }

    /// How many pieces the list of all files is in.
    pub fn list_pieces(&self) -> usize {
        self.mft.len()
    }

    /// A file's own record.
    fn record_at(&mut self, n: u64, seq: Option<u16>) -> Res<Vec<u8>> {
        self.record_of(n, seq, 0)
    }

    /// A record, checked to be in use and to belong to `owner` (0 for a file's
    /// own record).
    fn record_of(&mut self, n: u64, seq: Option<u16>, owner: u64) -> Res<Vec<u8>> {
        let list: Vec<(u64, u64)> = self.mft.iter().map(|p| (p.0 + self.base, p.1)).collect();
        let at = n.checked_mul(self.record as u64).ok_or("a file record is out of place")?;
        let mut b = Pieces { disk: &mut self.disk, list: &list }.read_at(at, self.record).map_err(|e| format!("can't read a file record: {e}"))?;
        unfix(&mut b, b"FILE")?;
        if u16_at(&b, 0x16) & 1 == 0 || u64_at(&b, 0x20) != owner || seq.is_some_and(|s| s != u16_at(&b, 0x10)) {
            return Err("a file record isn't the one expected".into());
        }
        Ok(b)
    }

    /// Where a stretch of a file is, from Windows' packed list. It has to start
    /// at cluster `first` of the file.
    fn runs(&self, a: &Attr, first: u64) -> Res<Vec<(u64, u64)>> {
        let raw = a.raw;
        if raw[8] == 0 || raw.len() < 0x40 || u64_at(raw, 0x10) != first {
            return Err("a file is stored in an unusual way".into());
        }
        let (mut at, mut lcn, mut v) = (u16_at(raw, 0x20) as usize, 0i64, Vec::<(u64, u64)>::new());
        loop {
            let h = *raw.get(at).ok_or("a file's list of pieces is damaged")?;
            if h == 0 {
                break;
            }
            let (nl, no) = ((h & 15) as usize, (h >> 4) as usize);
            if nl == 0 || nl > 8 || no > 8 || at + 1 + nl + no > raw.len() {
                return Err("a file's list of pieces is damaged".into());
            }
            if no == 0 {
                return Err("a file has holes in it".into());
            }
            let num = |b: &[u8], signed: bool| -> i64 {
                let mut x = [if signed && b[b.len() - 1] & 0x80 != 0 { 0xff } else { 0 }; 8];
                x[..b.len()].copy_from_slice(b);
                i64::from_le_bytes(x)
            };
            let len = num(&raw[at + 1..at + 1 + nl], false);
            let outside = "a file's list of pieces points outside the partition";
            lcn = lcn.checked_add(num(&raw[at + 1 + nl..at + 1 + nl + no], true)).ok_or(outside)?;
            if len <= 0 || lcn <= 0 {
                return Err(outside.into());
            }
            let end = lcn.checked_add(len).and_then(|e| (e as u64).checked_mul(self.cluster)).ok_or(outside)?;
            if end > self.size + self.cluster {
                return Err(outside.into());
            }
            let (s, l) = (lcn as u64 * self.cluster, len as u64 * self.cluster);
            match v.last_mut() {
                Some(p) if p.0 + p.1 == s => p.1 += l,
                _ => v.push((s, l)),
            }
            at += 1 + nl + no;
        }
        Ok(v)
    }

    /// A file's list of its other records, if it has any.
    fn others(&mut self, rec: &[u8]) -> Res<Option<Vec<u8>>> {
        let all = attrs(rec)?;
        let Some(list) = all.iter().find(|a| a.kind == 0x20) else { return Ok(None) };
        if list.raw[8] == 0 {
            return Ok(Some(list.resident().ok_or("a record is damaged")?.to_vec()));
        }
        let at: Vec<_> = self.runs(list, 0)?.into_iter().map(|p| (p.0 + self.base, p.1)).collect();
        let len = u64_at(list.raw, 0x30);
        if len > 1 << 20 {
            return Err("a file's list of records is too long".into());
        }
        Pieces { disk: &mut self.disk, list: &at }.read_at(0, len as usize).map(Some).map_err(|e| format!("can't read a list of records: {e}"))
    }

    /// Something small that's kept inside one of a file's records.
    fn inside(&mut self, n: u64, rec: &[u8], kind: u32, name: &str) -> Res<Option<Vec<u8>>> {
        if let Some(a) = attrs(rec)?.iter().find(|a| a.is(kind, name)) {
            return Ok(a.resident().map(|b| b.to_vec()));
        }
        let Some(list) = self.others(rec)? else { return Ok(None) };
        let owner = n | (u16_at(rec, 0x10) as u64) << 48;
        for e in entries(&list, kind, name)?.into_iter().filter(|e| e.record != n) {
            let r = self.record_of(e.record, Some(e.seq), owner)?;
            if let Some(a) = attrs(&r)?.iter().find(|a| a.is(kind, name)) {
                return Ok(a.resident().map(|b| b.to_vec()));
            }
        }
        Ok(None)
    }

    /// Where all of a file (or folder) is, also when it takes several records to
    /// say so. `n` is the number of its own record, `rec`. None if it's stored
    /// in the record itself or isn't there.
    fn spread(&mut self, n: u64, rec: &[u8], kind: u32, name: &str) -> Res<Option<File>> {
        let Some(bytes) = self.others(rec)? else {
            let all = attrs(rec)?;
            let Some(a) = all.iter().find(|a| a.is(kind, name) && a.raw[8] != 0) else { return Ok(None) };
            let pieces = self.runs(a, 0)?;
            return self.whole(a.sizes(), pieces).map(Some);
        };
        let owner = n | (u16_at(rec, 0x10) as u64) << 48;
        let (mut pieces, mut next, mut sizes) = (Vec::<(u64, u64)>::new(), 0, None);
        for e in entries(&bytes, kind, name)? {
            let r = if e.record == n { rec.to_vec() } else { self.record_of(e.record, Some(e.seq), owner)? };
            let parts = attrs(&r)?;
            let Some(a) = parts.iter().find(|a| a.is(kind, name) && (a.raw[8] == 0 || a.raw.len() >= 0x40 && u64_at(a.raw, 0x10) == e.first)) else {
                return Err("part of a file is missing".into());
            };
            if a.raw[8] == 0 {
                return Ok(None);
            }
            if pieces.len() > 100_000 || e.first != next {
                return Err("part of a file is missing".into());
            }
            for (s, l) in self.runs(a, e.first)? {
                next += l / self.cluster;
                match pieces.last_mut() {
                    Some(p) if p.0 + p.1 == s => p.1 += l,
                    _ => pieces.push((s, l)),
                }
            }
            if n == 0 {
                // The rest of the file list is described in records that are
                // in the stretch known so far.
                self.mft = pieces.clone();
            }
            if e.first == 0 {
                sizes = Some(a.sizes());
            }
        }
        let Some(sizes) = sizes else { return Ok(None) };
        self.whole(sizes, pieces).map(Some)
    }

    /// Checks that a file's pieces and its sizes agree.
    fn whole(&self, [alloc, size, written]: [u64; 3], pieces: Vec<(u64, u64)>) -> Res<File> {
        // Every piece is inside the partition, so this sum can't overflow either.
        if pieces.len() > 100_000 || pieces.iter().map(|p| p.1 as u128).sum::<u128>() != alloc as u128 || size > alloc || written > size {
            return Err("the file's size doesn't add up".into());
        }
        // Two pieces must never share the same place.
        let mut s = pieces.clone();
        s.sort();
        if s.windows(2).any(|w| w[0].0 + w[0].1 > w[1].0) {
            return Err("the file's pieces overlap".into());
        }
        Ok(File { size, written, pieces })
    }

    /// Where a file's contents are, for files that matter: nothing unusual
    /// about them is accepted.
    fn data(&self, rec: &[u8]) -> Res<File> {
        let all = attrs(rec)?;
        if all.iter().any(|a| a.kind == 0x20) {
            return Err("the file is in too many pieces".into());
        }
        let mut d = all.iter().filter(|a| a.kind == 0x80 && !a.named);
        let (Some(a), None) = (d.next(), d.next()) else { return Err("the file has no contents".into()) };
        if a.flags != 0 {
            return Err("the file is compressed, encrypted or has holes".into());
        }
        if a.raw[8] == 0 {
            return Err("the file is too small".into());
        }
        let pieces = self.runs(a, 0)?;
        self.whole(a.sizes(), pieces)
    }

    /// Finds a file at the top level by name (upper and lower case are the same).
    pub fn find(&mut self, name: &str) -> Res<Option<File>> {
        match self.lookup(name)? {
            Some(id) => self.file(id).map(Some),
            None => Ok(None),
        }
    }

    /// Where the file that `lookup` found is.
    pub fn file(&mut self, id: u64) -> Res<File> {
        let rec = self.record_at(id & 0xffff_ffff_ffff, Some((id >> 48) as u16))?;
        if u16_at(&rec, 0x16) & 2 != 0 {
            return Err("it's a folder".into());
        }
        self.data(&rec)
    }

    /// Looks up a name at the top level. The answer is for `file`.
    pub fn lookup(&mut self, name: &str) -> Res<Option<u64>> {
        self.lookup_in(5, name)
    }

    /// The same in another folder, by the number `lookup` gave for it.
    pub fn lookup_in(&mut self, folder: u64, name: &str) -> Res<Option<u64>> {
        // Number 5 is the top folder, which has no age to check.
        let (id, age) = (folder & 0xffff_ffff_ffff, (folder >> 48) as u16);
        let root = self.record_at(id, (age != 0).then_some(age))?;
        // Folder contents: a short list in the record, longer ones in blocks.
        let top = self.inside(id, &root, 0x90, "$I30")?.filter(|t| t.len() >= 32).ok_or("the partition's top folder is stored in an unusual way")?;
        let block = u32_at(&top, 8) as usize;
        let more: Vec<_> = self.spread(id, &root, 0xa0, "$I30")?.map_or(vec![], |f| f.pieces).into_iter().map(|p| (p.0 + self.base, p.1)).collect();
        if !matches!(block, 512..=65536) || !block.is_power_of_two() {
            return Err("the partition's top folder is damaged".into());
        }
        let mut todo = vec![top[16..].to_vec()];
        let mut seen = 0;
        while let Some(list) = todo.pop() {
            seen += 1;
            if seen > 5000 {
                return Err("the partition's top folder is damaged".into());
            }
            let (mut at, end) = (u32_at(&list, 0) as usize, (u32_at(&list, 4) as usize).min(list.len()));
            while at + 16 <= end {
                let len = u16_at(&list, at + 8) as usize;
                let flags = u16_at(&list, at + 12);
                if len < 16 || at + len > end {
                    return Err("the partition's top folder is damaged".into());
                }
                let e = &list[at..at + len];
                if flags & 1 != 0 {
                    // Smaller names are in another block.
                    let vcn = u64_at(e, len - 8);
                    let unit = if self.cluster <= block as u64 { self.cluster } else { 512 };
                    let at = vcn.checked_mul(unit).ok_or("the partition's top folder is damaged")?;
                    let mut b = Pieces { disk: &mut self.disk, list: &more }.read_at(at, block).map_err(|e| format!("can't read the top folder: {e}"))?;
                    unfix(&mut b, b"INDX")?;
                    if u64_at(&b, 0x10) != vcn {
                        return Err("the partition's top folder is damaged".into());
                    }
                    todo.push(b[0x18..].to_vec());
                }
                if flags & 2 != 0 {
                    break;
                }
                let n = *e.get(0x50).unwrap_or(&0) as usize;
                let text: Vec<u16> = e.get(0x52..0x52 + n * 2).unwrap_or(&[]).chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
                if String::from_utf16_lossy(&text).eq_ignore_ascii_case(name) {
                    return Ok(Some(u64_at(e, 0)));
                }
                at += len;
            }
        }
        Ok(None)
    }

    /// Reads from the start of a file at the top level.
    pub fn read(&mut self, f: &File, at: u64, len: usize) -> std::io::Result<Vec<u8>> {
        let list: Vec<(u64, u64)> = f.pieces.iter().map(|p| (p.0 + self.base, p.1)).collect();
        Pieces { disk: &mut self.disk, list: &list }.read_at(at, len)
    }

    /// True when Windows is asleep (or "shut down" with fast startup) and
    /// expects to find everything exactly as it left it.
    pub fn asleep(&mut self) -> Res<bool> {
        let Some(id) = self.lookup("hiberfil.sys")? else { return Ok(false) };
        let n = id & 0xffff_ffff_ffff;
        let rec = self.record_at(n, Some((id >> 48) as u16))?;
        let Some(f) = self.spread(n, &rec, 0x80, "")? else { return Ok(false) };
        let b = self.read(&f, 0, 4).map_err(|e| e.to_string())?;
        Ok(b.eq_ignore_ascii_case(b"hibr"))
    }
}
