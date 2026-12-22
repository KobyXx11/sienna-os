//! For tests: takes a boot file apart and makes the start-up entry for it, the
//! way the swap does.   entry DISK BOOTFILE OUTDIR
use sienna_boot::{efi, fat, gpt, read_at, KERNEL, NAME};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mut d = std::fs::File::open(&a[1]).unwrap();
    let size = std::io::Seek::seek(&mut d, std::io::SeekFrom::End(0)).unwrap();
    let t = gpt::read(|at, n| read_at(&mut d, at, n), size).unwrap();
    let p = t.iter().find(|p| p.kind == gpt::EFI).unwrap();
    let f = std::fs::read(&a[2]).unwrap();
    let b = fat::split(&f).unwrap();
    std::fs::write(format!("{}/linux.efi", a[3]), b.kernel).unwrap();
    std::fs::write(format!("{}/start.img", a[3]), b.start).unwrap();
    let e = efi::build(NAME, &efi::Place { number: p.number, start: p.start, len: p.len, id: p.id }, KERNEL, &b.options);
    println!("{}", e.iter().map(|x| format!("{x:02x}")).collect::<String>());
}
