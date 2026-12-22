//! Shows what the disk checks find: look IMAGE [OFFSET] [NAME] [--save FILE]
use sienna_boot::{gpt, ntfs, vhd, FILE};
use std::io::Write;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let base: u64 = a.get(2).and_then(|s| s.parse().ok()).unwrap_or(0);
    let name = a.get(3).filter(|s| !s.starts_with("--")).cloned().unwrap_or(FILE.into());
    let run = || -> Result<(), String> {
        let mut v = ntfs::Volume::open(std::fs::File::open(&a[1]).map_err(|e| e.to_string())?, base)?;
        let asleep = v.asleep();
        println!("partition of {} bytes, {} byte clusters, file list in {} pieces, asleep: {asleep:?}", v.size, v.cluster, v.list_pieces());
        let f = v.find(&name)?.ok_or("no such file")?;
        println!("{name}: {} bytes ({} written) in {} pieces", f.size, f.written, f.pieces.len());
        let show = if a.iter().any(|s| s == "--pieces") { usize::MAX } else { 6 };
        for (s, n) in f.pieces.iter().take(show) {
            println!("  {s} +{n}");
        }
        if let Some(i) = a.iter().position(|s| s == "--save") {
            let mut o = std::fs::File::create(&a[i + 1]).map_err(|e| e.to_string())?;
            let mut at = 0;
            while at < f.size {
                let n = (f.size - at).min(1 << 20) as usize;
                o.write_all(&v.read(&f, at, n).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
                at += n as u64;
            }
        }
        let size = vhd::check(&v.read(&f, f.size - 512, 512).map_err(|e| e.to_string())?)?;
        println!("disk of {size} bytes inside:");
        for p in gpt::read(|at, n| v.read(&f, at, n), size)? {
            println!("  {} {:?} start {} length {}", p.number, p.name, p.start, p.len);
        }
        Ok(())
    };
    if let Err(e) = run() {
        println!("ERROR: {e}");
        std::process::exit(1);
    }
}
