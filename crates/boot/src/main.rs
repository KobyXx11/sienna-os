//! sienna-disk: runs while a PC starts, before Sienna itself.
//!
//! In a virtual machine Sienna's disk is simply there, and this does nothing.
//! On a real PC the disk is one file on its own Windows partition. This finds
//! the file, checks it from every side, and only then lets Linux use exactly
//! those parts of that one partition. If anything looks wrong it stops with a
//! plain message, having changed nothing.
//!
//! There can be a second such file with extra space. That one gets the same
//! checks, but Sienna starts without it if something is wrong with it.

#[cfg(unix)]
mod start {
    use sienna_boot::{gpt, ntfs, pieces, read_at, vhd, FILE, MORE};
    use std::fs::{self, File};
    use std::io::Write;
    use std::os::fd::AsRawFd;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    type Res<T> = Result<T, String>;

    struct Part {
        dev: String,
        bytes: u64,
    }

    /// Every partition of every disk, as the system sees them right now.
    fn partitions() -> Vec<Part> {
        let mut v = vec![];
        for e in fs::read_dir("/sys/class/block").into_iter().flatten().flatten() {
            let (p, n) = (e.path(), e.file_name().to_string_lossy().into_owned());
            if p.join("partition").exists() {
                let sectors: u64 = fs::read_to_string(p.join("size")).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
                v.push(Part { dev: format!("/dev/{n}"), bytes: sectors * 512 });
            }
        }
        v.sort_by(|a, b| a.dev.cmp(&b.dev));
        v
    }

    /// The name of a Linux file system, read straight from the disk.
    fn label(f: &mut File, at: u64) -> Option<String> {
        let b = read_at(f, at + 1024, 256).ok()?;
        (b[56..58] == [0x53, 0xef]).then(|| String::from_utf8_lossy(&b[120..136]).trim_end_matches('\0').to_string())
    }

    pub fn run() -> Res<()> {
        let start = Instant::now();
        let mut odd = None;
        loop {
            let parts = partitions();
            for p in &parts {
                if File::open(&p.dev).ok().and_then(|mut f| label(&mut f, 0)).as_deref() == Some("sienna") {
                    return Ok(()); // An ordinary disk.
                }
            }
            for p in &parts {
                let Ok(f) = File::open(&p.dev) else { continue };
                let Ok(mut v) = ntfs::Volume::open(f, 0) else { continue };
                match v.lookup(FILE) {
                    Ok(None) => {}
                    Ok(Some(id)) => {
                        let f = v.file(id).map_err(|e| format!("Sienna's disk file can't be used: {e}."))?;
                        connect(p, &f, v, &parts)?;
                        if let Err(e) = more(&parts) {
                            fs::write("/run/sienna-pc/more-problem", format!("{e}\n")).map_err(|e| e.to_string())?;
                        }
                        return Ok(());
                    }
                    // Most likely about another drive, so keep looking.
                    Err(e) => odd = Some(e),
                }
            }
            if start.elapsed() > Duration::from_secs(12) {
                return Err(format!("Sienna's disk wasn't found on this PC{}.", odd.map_or(String::new(), |e| format!(" ({e})"))));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn connect(p: &Part, f: &ntfs::File, mut v: ntfs::Volume<File>, all: &[Part]) -> Res<()> {
        // Windows must be fully shut down, not asleep.
        for q in all {
            if let Some(true) = File::open(&q.dev).ok().and_then(|d| ntfs::Volume::open(d, 0).ok()).and_then(|mut v| v.asleep().ok()) {
                return Err("Windows is asleep, not fully shut down. Start Windows and use \"Swap to Sienna\" there.".into());
            }
        }
        let (table, size) = table_for(p, f, &mut v, FILE)?;
        // The contents: a proper disk with the right partitions in it.
        let inner = gpt::read(|at, n| v.read(f, at, n), size)?;
        let efi = inner.iter().find(|p| p.kind == gpt::EFI).ok_or("Sienna's disk has no start-up partition.")?;
        let root = inner.iter().find(|p| p.name == "Sienna").ok_or("Sienna's disk has no system partition.")?;
        let sb = v.read(f, root.start * 512 + 1024, 256).map_err(|e| e.to_string())?;
        if sb[56..58] != [0x53, 0xef] || !sb[120..136].starts_with(b"sienna\0") {
            return Err("Sienna's system partition isn't what it should be.".into());
        }
        // All good.
        make("sienna-disk", &table)?;
        make("sienna-efi", &format!("0 {} linear /dev/mapper/sienna-disk {}\n", efi.len, efi.start))?;
        make("sienna-root", &format!("0 {} linear /dev/mapper/sienna-disk {}\n", root.len, root.start))?;
        // Look at the result the way the system will.
        let mut r = File::open("/dev/mapper/sienna-root").map_err(|e| format!("Sienna's disk can't be opened: {e}."))?;
        if read_at(&mut r, 1024, 256).ok() != Some(sb) {
            return Err("Sienna's disk reads differently than expected.".into());
        }
        let _ = fs::create_dir_all("/run/sienna-pc");
        fs::write("/run/sienna-pc/partition", format!("{}\n", p.dev)).map_err(|e| e.to_string())
    }

    /// The drive with extra space, if there is one.
    fn more(all: &[Part]) -> Res<()> {
        for p in all {
            let Ok(f) = File::open(&p.dev) else { continue };
            let Ok(mut v) = ntfs::Volume::open(f, 0) else { continue };
            let Ok(Some(id)) = v.lookup(MORE) else { continue };
            let f = v.file(id)?;
            let (table, _) = table_for(p, &f, &mut v, MORE)?;
            return make("sienna-more", &table);
        }
        Ok(())
    }

    /// Finds out in two ways where a disk file's pieces are, and describes them
    /// for Linux: from then on that itself refuses anything outside `p`. Also
    /// gives the size of the disk inside.
    fn table_for(p: &Part, f: &ntfs::File, v: &mut ntfs::Volume<File>, name: &str) -> Res<(String, u64)> {
        if f.written != f.size {
            return Err("Sienna's disk file was never completely written.".into());
        }
        if f.pieces.iter().any(|(s, n)| s + n > p.bytes) {
            return Err("Sienna's disk file reaches outside its partition.".into());
        }
        // A second opinion from Linux's own driver. Both must say the same.
        let other = ask_linux(&p.dev, name)?;
        let (a, b) = (pieces::tidy(&f.pieces, f.size), pieces::tidy(&other, f.size));
        if a.is_none() || a != b {
            let first = |v: &Option<Vec<(u64, u64)>>| v.as_ref().map_or("too short".into(), |v| format!("{} pieces from {:?}", v.len(), v.first()));
            return Err(format!("Two ways of locating Sienna's disk gave different answers ({}; {}).", first(&a), first(&b)));
        }
        let size = vhd::check(&v.read(f, f.size - vhd::FOOTER, 512).map_err(|e| e.to_string())?)?;
        if size + vhd::FOOTER != f.size {
            return Err("Sienna's disk file has the wrong size.".into());
        }
        let (mut table, mut at) = (String::new(), 0);
        for (s, n) in &f.pieces {
            let n = (*n).min(size - at);
            if n > 0 {
                table += &format!("{} {} linear {} {}\n", at / 512, n / 512, p.dev, s / 512);
            }
            at += n;
        }
        Ok((table, size))
    }

    fn make(name: &str, table: &str) -> Res<()> {
        let fail = |e: String| format!("Sienna's disk can't be set up: {e}");
        let mut c = Command::new("dmsetup").args(["create", name, "--noudevsync"]).stdin(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| fail(e.to_string()))?;
        c.stdin.take().unwrap().write_all(table.as_bytes()).map_err(|e| fail(e.to_string()))?;
        let o = c.wait_with_output().map_err(|e| fail(e.to_string()))?;
        if !o.status.success() {
            return Err(fail(String::from_utf8_lossy(&o.stderr).trim().to_string()));
        }
        let dev = format!("/dev/mapper/{name}");
        for _ in 0..100 {
            if fs::metadata(&dev).is_ok() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Err(fail(format!("{dev} didn't appear")))
    }

    /// Opens the partition read-only with Linux's driver and asks where the
    /// file's pieces are.
    fn ask_linux(dev: &str, name: &str) -> Res<Vec<(u64, u64)>> {
        let dir = "/run/sienna-look";
        let _ = fs::create_dir_all(dir);
        let c = |s: &str| std::ffi::CString::new(s).unwrap();
        let (d, t, k, o) = (c(dev), c(dir), c("ntfs3"), c(""));
        if unsafe { libc::mount(d.as_ptr(), t.as_ptr(), k.as_ptr(), libc::MS_RDONLY | libc::MS_NOATIME, o.as_ptr() as *const _) } != 0 {
            return Err(format!("Sienna's partition can't be opened: {}.", std::io::Error::last_os_error()));
        }
        let r = pieces_from_linux(&format!("{dir}/{name}"));
        unsafe { libc::umount(t.as_ptr()) };
        r
    }

    fn pieces_from_linux(path: &str) -> Res<Vec<(u64, u64)>> {
        let f = File::open(path).map_err(|e| format!("Sienna's disk file can't be opened: {e}."))?;
        const MAX: usize = 512;
        // struct fiemap: 32 bytes, then 56 bytes for each piece.
        let mut b = vec![0u64; (32 + MAX * 56) / 8];
        b[1] = u64::MAX; // the whole file
        let (flags, room) = (0u64, (MAX as u64));
        b[2] = flags;
        b[3] = room;
        const FS_IOC_FIEMAP: libc::Ioctl = 0xc020_660bu32 as libc::Ioctl;
        if unsafe { libc::ioctl(f.as_raw_fd(), FS_IOC_FIEMAP, b.as_mut_ptr()) } != 0 {
            return Err(format!("Linux can't tell where Sienna's disk is: {}.", std::io::Error::last_os_error()));
        }
        let n = (b[2] >> 32) as usize;
        if n == 0 || n >= MAX {
            return Err("Sienna's disk file is in too many pieces.".into());
        }
        let (mut v, mut next) = (vec![], 0);
        for e in b[4..].chunks_exact(7).take(n) {
            let (logical, physical, len, flags) = (e[0], e[1], e[2], e[5] as u32);
            // Unknown, not written yet, packed with other data, or not in order.
            if flags & !1 != 0 || logical != next {
                return Err("Sienna's disk file is stored in an unusual way.".into());
            }
            next += len;
            v.push((physical, len));
        }
        Ok(v)
    }
}

#[cfg(unix)]
fn main() {
    if let Err(e) = start::run() {
        // Shown to a person, so make it a proper sentence.
        let mut c = e.trim_end_matches('.').chars();
        println!("{}{}.", c.next().map(|c| c.to_uppercase().to_string()).unwrap_or_default(), c.as_str());
        std::process::exit(1);
    }
}

#[cfg(not(unix))]
fn main() {}
