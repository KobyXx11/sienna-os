//! Newer versions of Sienna itself. An update is one signed file, found in the
//! "Updates" folder on the Windows side or, once the project is public, with
//! its releases on GitHub. Nothing without the right signature is installed,
//! and the version before stays around to go back to.

use crate::{from_arch, run};
use sienna_boot::ntfs;
use sienna_update::{install, installed, newer, open, public_key, unpack, About};
use std::fs;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Command, Stdio};

const DIR: &str = "/var/lib/sienna/update";
const NAME: &str = "sienna.update";
type Res<T> = Result<T, String>;

/// A file on the PC's own Sienna partition. That can't be opened the usual
/// way while Sienna runs from the same partition, but it can be read.
struct FromPc {
    v: ntfs::Volume<fs::File>,
    f: ntfs::File,
    at: u64,
}
impl Read for FromPc {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        let n = (self.f.size - self.at).min(b.len() as u64) as usize;
        b[..n].copy_from_slice(&self.v.read(&self.f, self.at, n)?);
        self.at += n as u64;
        Ok(n)
    }
}

fn from_pc() -> Option<FromPc> {
    let dev = fs::read_to_string("/run/sienna-pc/partition").ok()?;
    let mut v = ntfs::Volume::open(fs::File::open(dev.trim()).ok()?, 0).ok()?;
    let folder = v.lookup("Updates").ok()??;
    let id = v.lookup_in(folder, NAME).ok()??;
    let f = v.file(id).ok()?;
    (f.written == f.size).then_some(FromPc { v, f, at: 0 })
}

/// In a window on Windows, the folder is shared with the virtual machine.
fn from_window() -> Option<fs::File> {
    let at = "/run/sienna/updates";
    let tag = |e: fs::DirEntry| fs::read_to_string(e.path().join("mount_tag")).is_ok_and(|t| t.trim_end_matches(['\0', '\n']) == "updates");
    let _ = Command::new("/usr/bin/modprobe").args(["-aq", "9pnet_virtio", "9p"]).status();
    if !fs::read_dir("/sys/bus/virtio/drivers/9pnet_virtio").ok()?.flatten().any(tag) {
        return None;
    }
    let f = Path::new(at).join(NAME);
    if fs::read_dir(at).map_or(0, |d| d.count()) == 0 {
        fs::create_dir_all(at).ok()?;
        let _ = Command::new("/usr/bin/mount").args(["-t", "9p", "-o", "ro,nosuid,nodev,noexec,trans=virtio,version=9p2000.L", "updates", at]).stderr(Stdio::null()).status();
    }
    fs::File::open(f).ok()
}

/// "OWNER/NAME" on GitHub, once there is such a place anyone may read.
fn repo() -> Option<String> {
    let t = fs::read_to_string("/usr/share/sienna/updates-from").ok()?;
    let r = t.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#'))?.to_string();
    r.chars().all(|c| c.is_ascii_alphanumeric() || "-_./".contains(c)).then_some(r)
}
fn curl(args: &[&str]) -> Command {
    let mut c = Command::new("/usr/bin/curl");
    c.args(["-fsSL", "--proto", "=https", "--retry", "2", "--connect-timeout", "6"]).args(args).env_clear().stdin(Stdio::null()).stderr(Stdio::null());
    c
}
/// The start of the newest release is enough to see what it is.
fn from_web(all: bool) -> Option<Box<dyn Read>> {
    let url = format!("https://github.com/{}/releases/latest/download/{NAME}", repo()?);
    if all {
        let to = format!("{DIR}/web.update");
        fs::create_dir_all(DIR).ok()?;
        return curl(&["-o", &to, &url]).status().is_ok_and(|s| s.success()).then(|| fs::File::open(&to).ok())?.map(|f| Box::new(f) as _);
    }
    let o = curl(&["--max-time", "15", "-r", "0-2097151", &url]).output().ok().filter(|o| o.status.success())?;
    Some(Box::new(std::io::Cursor::new(o.stdout)))
}

struct Found {
    about: About,
    from: Box<dyn Read>,
    web: bool,
}

/// The newest update there is, wherever it is, and what was wrong with others.
fn find(file: Option<&str>) -> (Option<Found>, Option<String>) {
    let mut from: Vec<(Box<dyn Read>, bool)> = vec![];
    if let Some(p) = file {
        // Only ordinary files: reading from anything else could wait forever.
        if fs::metadata(p).is_ok_and(|m| m.is_file()) {
            from.extend(fs::File::open(p).ok().map(|f| (Box::new(f) as Box<dyn Read>, false)));
        }
    } else {
        from.extend(from_pc().map(|f| (Box::new(f) as _, false)));
        from.extend(from_window().map(|f| (Box::new(f) as _, false)));
        from.extend(from_web(false).map(|f| (f, true)));
    }
    let key = match public_key() {
        Ok(k) => k,
        Err(e) => return (None, Some(e)),
    };
    let (mut best, mut bad): (Option<Found>, _) = (None, None);
    for (mut r, web) in from {
        match open(&mut r, &key) {
            Ok(about) if best.as_ref().is_none_or(|b| newer(&about.version, &b.about.version)) => best = Some(Found { about, from: r, web }),
            Ok(_) => {}
            Err(e) => bad = Some(e),
        }
    }
    (best, bad)
}

/// Says in one line what's installed, what's new and what there is to go back to.
pub fn look(file: Option<&str>, c: &mut UnixStream) -> Res<()> {
    let have = installed(Path::new("/"));
    let (best, bad) = find(file);
    let new = best.map(|f| f.about).filter(|a| newer(&a.version, &have));
    let back = fs::read_to_string(format!("{DIR}/old/version")).ok();
    let went = fs::read_to_string(format!("{DIR}/went-back")).ok();
    let new = new.map(|a| serde_json::json!({"version": a.version, "date": a.date, "notes": a.notes, "size": a.size}));
    let say = serde_json::json!({"have": have, "new": new, "bad": bad, "back": back, "went_back": went});
    writeln!(c, "{say}").map_err(|e| e.to_string())
}

/// What the start-up file is built from. If none of it changes, that can stay.
fn boot_parts(p: &str) -> bool {
    p == "/usr/bin/sienna-disk" || p.starts_with("/etc/initcpio/") || p.starts_with("/etc/mkinitcpio") || p == "/etc/kernel/cmdline" || p.ends_with("/splash.bmp")
}

pub fn renew(file: Option<&str>, c: &mut UnixStream) -> Res<()> {
    let _ = writeln!(c, "Checking the update…");
    let (best, bad) = find(file);
    let Some(mut f) = best else { return Err(bad.unwrap_or_else(|| "There's no update to install.".into())) };
    if !newer(&f.about.version, &installed(Path::new("/"))) {
        return Err(format!("This Sienna already is version {} or newer.", f.about.version));
    }
    if f.web {
        let _ = writeln!(c, "Downloading…");
        f.from = from_web(true).ok_or("The download didn't work. Check the internet connection and try again.")?;
        // It could have been replaced in between, so look again.
        f.about = open(&mut f.from, &public_key()?)?;
    }
    let (a, new, old) = (&f.about, format!("{DIR}/new"), format!("{DIR}/old"));
    let _ = writeln!(c, "Unpacking…");
    let r = unpack(a, &mut f.from, Path::new(&new)).and_then(|_| {
        let missing = missing(&a.packages);
        if !missing.is_empty() {
            let _ = writeln!(c, "Getting what it needs…");
            from_arch(&missing, c)?;
        }
        let boot = a.files.iter().any(|e| boot_parts(&e.path) && fs::read(&e.path).ok() != fs::read(format!("{new}{}", e.path)).ok());
        let _ = writeln!(c, "Installing…");
        install(a, Path::new(&new), Path::new("/"), Path::new(&old))?;
        // Counted up by "go-back" at every start until this version has proved itself.
        fs::write(format!("{DIR}/trying"), "0\n").map_err(|e| e.to_string())?;
        let _ = fs::remove_file(format!("{DIR}/went-back"));
        // The new files are in place by now. If one of these last steps has a
        // problem, Sienna still works; it's only worth writing down.
        if let Err(e) = run("/usr/lib/sienna/settle", &[], c) {
            eprintln!("sienna-helper: after the update: {e}");
        }
        if boot {
            let _ = writeln!(c, "Preparing the next start…");
            run("mkinitcpio", &["-p", "linux"], c).map_err(|e| format!("Sienna was updated, but its start-up file wasn't: {e}"))?;
            for e in fs::read_dir("/boot").into_iter().flatten().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("initramfs")) {
                let _ = fs::remove_file(e.path());
            }
        }
        Ok(())
    });
    let _ = fs::remove_dir_all(&new);
    let _ = fs::remove_file(format!("{DIR}/web.update"));
    r
}

/// Packages that aren't there yet, also not under another name.
fn missing(want: &[String]) -> Vec<String> {
    let want: Vec<&String> = want.iter().filter(|p| crate::valid_package(p)).collect();
    let o = Command::new("/usr/bin/pacman").arg("-T").arg("--").args(&want).env_clear().stderr(Stdio::null()).output();
    o.map(|o| String::from_utf8_lossy(&o.stdout).lines().map(String::from).filter(|p| crate::valid_package(p)).collect()).unwrap_or_default()
}

/// The version before this one, right away.
pub fn go_back(c: &mut UnixStream) -> Res<()> {
    if !Path::new(DIR).join("old/files").exists() {
        return Err("There's no earlier version to go back to.".into());
    }
    run("/usr/lib/sienna/go-back", &["--now"], c)
}

/// The desktop has been up for a while, so its version stays.
pub fn settled() {
    let f = format!("{DIR}/trying");
    // Still at nought, the new version hasn't started yet: this is the old one
    // talking, and it can't speak for the new one.
    if fs::read_to_string(&f).is_ok_and(|t| t.trim() != "0") {
        let _ = fs::remove_file(f);
    }
}

/// Starts the desktop afresh, with whatever version is installed now.
pub fn reopen() -> Res<()> {
    let ok = Command::new("/usr/bin/systemctl").args(["--no-block", "restart", "sienna-desktop", "sienna-helper"]).status().is_ok_and(|s| s.success());
    if ok { Ok(()) } else { Err("Sienna's desktop couldn't be restarted.".into()) }
}
