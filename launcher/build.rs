//! Gives the program its icon, by writing a Windows resource file by hand.
use std::path::Path;

fn entry(out: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]) {
    let mut h = vec![];
    h.extend((data.len() as u32).to_le_bytes());
    h.extend(32u32.to_le_bytes());
    for v in [0xffff, kind, 0xffff, id] {
        h.extend(v.to_le_bytes());
    }
    h.extend([0; 4]); // data version
    h.extend(0x1030u16.to_le_bytes());
    h.extend(0x0409u16.to_le_bytes());
    h.extend([0; 8]);
    out.extend(h);
    out.extend(data);
    while out.len() % 4 != 0 {
        out.push(0);
    }
}

fn main() {
    println!("cargo:rerun-if-changed=assets");
    let mut res = vec![];
    entry(&mut res, 0, 0, &[]);
    let mut group = vec![0, 0, 1, 0];
    let sizes: Vec<u16> = [256, 64, 48, 32, 24, 16].into_iter().filter(|s| Path::new(&format!("assets/icon-{s}.png")).exists()).collect();
    if sizes.is_empty() {
        return;
    }
    group.extend((sizes.len() as u16).to_le_bytes());
    for (i, s) in sizes.iter().enumerate() {
        let png = std::fs::read(format!("assets/icon-{s}.png")).unwrap();
        entry(&mut res, 3, i as u16 + 1, &png);
        group.extend([*s as u8, *s as u8, 0, 0, 1, 0, 32, 0]);
        group.extend((png.len() as u32).to_le_bytes());
        group.extend((i as u16 + 1).to_le_bytes());
    }
    entry(&mut res, 14, 1, &group);
    let to = Path::new(&std::env::var("OUT_DIR").unwrap()).join("icon.res");
    std::fs::write(&to, res).unwrap();
    println!("cargo:rustc-link-arg-bins={}", to.display());
}
