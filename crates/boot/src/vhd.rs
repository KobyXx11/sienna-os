//! The footer that turns plain disk contents into a disk file Windows knows.

pub const FOOTER: u64 = 512;

/// The disk's size in bytes, if this is the footer of a fixed-size disk file.
pub fn check(footer: &[u8]) -> Result<u64, String> {
    if footer.len() != 512 || &footer[..8] != b"conectix" {
        return Err("the disk file has no proper ending".into());
    }
    let be = |at: usize, n: usize| footer[at..at + n].iter().fold(0u64, |a, b| a << 8 | *b as u64);
    if be(60, 4) != 2 {
        return Err("the disk file isn't a fixed-size one".into());
    }
    if be(64, 4) as u32 != sum(footer) {
        return Err("the disk file's ending is damaged".into());
    }
    Ok(be(48, 8))
}

fn sum(f: &[u8]) -> u32 {
    !f.iter().enumerate().filter(|(i, _)| !(64..68).contains(i)).map(|(_, b)| *b as u32).sum::<u32>()
}

/// Makes a footer for a disk of this many bytes. `id` should be random.
pub fn footer(size: u64, seconds_since_2000: u32, id: [u8; 16]) -> [u8; 512] {
    let mut f = [0u8; 512];
    f[..8].copy_from_slice(b"conectix");
    f[8..12].copy_from_slice(&2u32.to_be_bytes());
    f[12..16].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    f[16..24].copy_from_slice(&u64::MAX.to_be_bytes());
    f[24..28].copy_from_slice(&seconds_since_2000.to_be_bytes());
    f[28..32].copy_from_slice(b"win ");
    f[32..36].copy_from_slice(&0x000a_0000u32.to_be_bytes());
    f[36..40].copy_from_slice(b"Wi2k");
    f[40..48].copy_from_slice(&size.to_be_bytes());
    f[48..56].copy_from_slice(&size.to_be_bytes());
    let (c, h, s) = shape(size / 512);
    f[56..58].copy_from_slice(&c.to_be_bytes());
    (f[58], f[59]) = (h, s);
    f[60..64].copy_from_slice(&2u32.to_be_bytes());
    f[68..84].copy_from_slice(&id);
    let k = sum(&f);
    f[64..68].copy_from_slice(&k.to_be_bytes());
    f
}

/// The old cylinder, head and sector numbers, worked out as the format says.
fn shape(sectors: u64) -> (u16, u8, u8) {
    let t = sectors.min(65535 * 16 * 255);
    if t >= 65535 * 16 * 63 {
        return ((t / 255 / 16) as u16, 16, 255);
    }
    let mut spt = 17;
    let mut cth = t / spt;
    let mut heads = cth.div_ceil(1024).max(4);
    if cth >= heads * 1024 || heads > 16 {
        (spt, heads) = (31, 16);
        cth = t / spt;
    }
    if cth >= heads * 1024 {
        (spt, heads) = (63, 16);
        cth = t / spt;
    }
    ((cth / heads) as u16, heads as u8, spt as u8)
}
