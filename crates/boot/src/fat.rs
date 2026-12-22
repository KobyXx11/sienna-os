//! Reads one file from a FAT32 start-up partition, and checks that a boot file
//! is really Sienna's. Never writes.

use crate::{u16_at, u32_at, START};

type Res<T> = Result<T, String>;

/// Reads a file with short names, such as EFI/BOOT/BOOTX64.EFI. `get(at, len)`
/// reads bytes from the partition.
pub fn read(mut get: impl FnMut(u64, usize) -> std::io::Result<Vec<u8>>, path: &str) -> Res<Vec<u8>> {
    let mut get = |at: u64, n: usize| get(at, n).map_err(|e| format!("can't read the start-up partition: {e}"));
    let b = get(0, 512)?;
    let (sector, per, reserved, fats, size) = (u16_at(&b, 11) as u64, b[13] as u64, u16_at(&b, 14) as u64, b[16] as u64, u32_at(&b, 36) as u64);
    if sector != 512 || !per.is_power_of_two() || fats == 0 || size == 0 || &b[82..87] != b"FAT32" {
        return Err("the start-up partition has an unknown format".into());
    }
    let cluster = sector * per;
    let table = get(reserved * sector, (size * sector) as usize)?;
    let data = (reserved + fats * size) * sector;
    let mut chain = |first: u32, want: Option<usize>| -> Res<Vec<u8>> {
        let (mut c, mut out, mut n) = (first, vec![], 0u32);
        while (2..0x0fff_fff7).contains(&c) {
            n += 1;
            if n > 2_000_000 || c as usize * 4 + 4 > table.len() {
                return Err("the start-up partition is damaged".into());
            }
            out.extend(get(data + (c as u64 - 2) * cluster, cluster as usize)?);
            if want.is_some_and(|w| out.len() >= w) {
                break;
            }
            c = u32_at(&table, c as usize * 4) & 0x0fff_ffff;
        }
        Ok(out)
    };
    let mut dir = u32_at(&b, 44);
    let names: Vec<&str> = path.split('/').collect();
    for (i, name) in names.iter().enumerate() {
        let (stem, ext) = name.split_once('.').unwrap_or((name, ""));
        let short = format!("{:<8}{:<3}", stem.to_ascii_uppercase(), ext.to_ascii_uppercase());
        let list = chain(dir, None)?;
        // Skip deleted entries, long names and the volume's own name.
        let e = list.chunks_exact(32).take_while(|e| e[0] != 0).find(|e| e[0] != 0xe5 && e[11] & 0x08 == 0 && e[..11] == *short.as_bytes()).ok_or(format!("{name} is missing from the start-up partition"))?;
        let first = (u16_at(e, 20) as u32) << 16 | u16_at(e, 26) as u32;
        if i + 1 < names.len() {
            dir = first;
            continue;
        }
        let len = u32_at(e, 28) as usize;
        if len == 0 || len > 200 << 20 {
            return Err(format!("{name} has an odd size"));
        }
        let mut f = chain(first, Some(len))?;
        if f.len() < len {
            return Err(format!("{name} is cut short"));
        }
        f.truncate(len);
        return Ok(f);
    }
    Err("no such file".into())
}

/// The parts of Sienna's boot file.
#[derive(Debug)]
pub struct Boot<'a> {
    pub kernel: &'a [u8],
    pub start: &'a [u8],
    /// What the firmware should pass to the kernel.
    pub options: String,
}

/// Makes sure this is a complete boot file for Sienna, made of a Linux kernel,
/// the start-up files and a command line, and takes it apart.
pub fn split(f: &[u8]) -> Res<Boot<'_>> {
    let bad = |w: &str| format!("Sienna's boot file {w}");
    let program = |f: &[u8]| -> bool {
        let pe = u32_at(f, 0x3c) as usize;
        f.get(..2) == Some(b"MZ") && f.get(pe..pe.saturating_add(4)) == Some(b"PE\0\0") && u16_at(f, pe + 4) == 0x8664
    };
    if !program(f) {
        return Err(bad("isn't a 64-bit start-up program"));
    }
    let pe = u32_at(f, 0x3c) as usize;
    let (n, opt) = (u16_at(f, pe + 6) as usize, u16_at(f, pe + 20) as usize);
    let (mut kernel, mut start, mut line) = (None, None, None);
    for i in 0..n.min(96) {
        let at = pe + 24 + opt + i * 40;
        let s = f.get(at..at + 40).ok_or_else(|| bad("is damaged"))?;
        // The real length, then the padded one, then where it starts.
        let (real, len, from) = (u32_at(s, 8) as usize, u32_at(s, 16) as usize, u32_at(s, 20) as usize);
        let body = f.get(from..from.saturating_add(len)).ok_or_else(|| bad("is cut short"))?;
        let body = &body[..real.min(len)];
        match s[..8].split(|b| *b == 0).next().unwrap_or(&[]) {
            b".linux" => kernel = Some(body),
            b".initrd" => start = Some(body),
            b".cmdline" => line = Some(String::from_utf8_lossy(body).trim_matches(|c: char| c == '\0' || c.is_whitespace()).to_string()),
            _ => {}
        }
    }
    let kernel = kernel.filter(|k| k.len() > 1 << 20 && program(k) && k.get(0x202..0x206) == Some(b"HdrS")).ok_or_else(|| bad("has no Linux kernel in it"))?;
    // Start-up files are an archive, or a compressed one.
    let start = start.filter(|s| s.len() > 1 << 20 && (s.starts_with(b"070701") || s.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]))).ok_or_else(|| bad("has no start-up files in it"))?;
    let line = line.filter(|l| l.contains("root=LABEL=sienna ") && l.is_ascii() && l.len() < 1000).ok_or_else(|| bad("has the wrong settings"))?;
    Ok(Boot { kernel, start, options: format!("initrd={START} {line}") })
}
