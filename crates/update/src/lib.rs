//! Sienna's update files.
//!
//! An update is one file: a line saying what it is, a description, a signature
//! over those two, and then the files themselves, packed. The description
//! names every file with its checksum, so the signature vouches for all of it.
//! Whoever holds the secret key decides what a Sienna installs; the key isn't
//! part of the project, only its public half is.

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

pub type Res<T> = Result<T, String>;

const MAGIC: &[u8; 16] = b"SIENNA UPDATE 1\n";
/// Goes with the secret key that updates are signed with.
const PUBLIC: &str = include_str!("../public-key.txt");
/// Where the version that's installed is written down.
pub const INSTALLED: &str = "usr/share/sienna/version.json";

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct About {
    pub version: String,
    pub date: String,
    /// What's new, one line each, for the person who installs it.
    pub notes: Vec<String>,
    /// Everything this version needs from Arch.
    pub packages: Vec<String>,
    pub files: Vec<Entry>,
    /// Files older versions had that this one doesn't.
    pub gone: Vec<String>,
    /// The packed part: its size and checksum.
    pub size: u64,
    pub sum: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub path: String,
    pub mode: u32,
    pub size: u64,
    pub sum: String,
}

pub fn public_key() -> Res<VerifyingKey> {
    let b = unhex(PUBLIC.trim()).and_then(|b| b.try_into().ok()).ok_or("the public key is damaged")?;
    VerifyingKey::from_bytes(&b).map_err(|_| "the public key is damaged".into())
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}
pub fn unhex(s: &str) -> Option<Vec<u8>> {
    (s.len() % 2 == 0 && s.is_ascii()).then(|| (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect())?
}

/// "1.10.0" is newer than "1.9.2".
pub fn newer(a: &str, b: &str) -> bool {
    let v = |s: &str| s.split('.').map(|p| p.parse::<u64>().unwrap_or(0)).chain([0, 0, 0]).take(3).collect::<Vec<_>>();
    v(a) > v(b)
}

/// The version that's installed under `root`.
pub fn installed(root: &Path) -> String {
    let t = fs::read_to_string(root.join(INSTALLED)).unwrap_or_default();
    serde_json::from_str::<About>(&t).map(|a| a.version).ok().filter(|v| !v.is_empty()).unwrap_or_else(|| "1.0.0".into())
}

/// Updates only bring programs and settings of the system. Anything else in
/// one, such as people's own files or accounts, must be a mistake.
fn allowed(p: &str) -> bool {
    const NEVER: &[&str] = &["/etc/passwd", "/etc/shadow", "/etc/group", "/etc/gshadow", "/etc/fstab", "/etc/machine-id", "/etc/hostname", "/etc/sudoers"];
    let path = Path::new(p);
    let plain = path.components().skip(1).all(|c| matches!(c, Component::Normal(_)));
    path.is_absolute() && plain && !p.ends_with('/') && !p.contains("//") && !p.contains(['\n', '\0']) && (p.starts_with("/usr/") || p.starts_with("/etc/")) && !NEVER.iter().any(|n| p.starts_with(n))
}

// ---------------------------------------------------------------- reading

/// Reads an update's description and checks who made it. Afterwards `r` is at
/// the start of the packed part.
pub fn open(r: &mut impl Read, key: &VerifyingKey) -> Res<About> {
    let short = |_| "This isn't a complete Sienna update.".to_string();
    let mut head = [0u8; 20];
    r.read_exact(&mut head).map_err(short)?;
    if &head[..16] != MAGIC {
        return Err("This isn't a Sienna update.".into());
    }
    let n = u32::from_le_bytes(head[16..].try_into().unwrap()) as usize;
    if n > 4 << 20 {
        return Err("This isn't a Sienna update.".into());
    }
    let mut all = head.to_vec();
    all.resize(20 + n, 0);
    r.read_exact(&mut all[20..]).map_err(short)?;
    let mut sig = [0u8; 64];
    r.read_exact(&mut sig).map_err(short)?;
    key.verify_strict(&all, &Signature::from_bytes(&sig)).map_err(|_| "This update wasn't made by the people who make your Sienna, so it can't be installed.".to_string())?;
    let a: About = serde_json::from_slice(&all[20..]).map_err(|e| format!("This update can't be read: {e}"))?;
    if let Some(p) = a.files.iter().map(|f| &f.path).chain(&a.gone).find(|p| !allowed(p)) {
        return Err(format!("This update wants to change {p}, which isn't part of Sienna."));
    }
    Ok(a)
}

fn sum_of(p: &Path) -> Res<(u64, String)> {
    let mut f = fs::File::open(p).map_err(|e| format!("{}: {e}", p.display()))?;
    let (mut h, mut n, mut b) = (Sha256::new(), 0, vec![0u8; 1 << 16]);
    loop {
        let k = f.read(&mut b).map_err(|e| format!("{}: {e}", p.display()))?;
        if k == 0 {
            return Ok((n, hex(&h.finalize())));
        }
        h.update(&b[..k]);
        n += k as u64;
    }
}

/// Unpacks into an empty folder. Every file has to be exactly what the
/// description says, with nothing missing and nothing extra.
pub fn unpack(a: &About, r: &mut impl Read, to: &Path) -> Res<()> {
    let _ = fs::remove_dir_all(to);
    fs::create_dir_all(to).map_err(|e| format!("There's no room to unpack the update: {e}"))?;
    let mut tar = Command::new("bsdtar").args(["--no-same-owner", "-xf", "-", "-C"]).arg(to).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(|e| format!("The update can't be unpacked: {e}"))?;
    let mut pipe = tar.stdin.take().unwrap();
    let (mut h, mut left, mut b) = (Sha256::new(), a.size, vec![0u8; 1 << 16]);
    while left > 0 {
        let want = left.min(b.len() as u64) as usize;
        let k = r.read(&mut b[..want]).map_err(|e| format!("The update can't be read: {e}"))?;
        if k == 0 {
            break;
        }
        h.update(&b[..k]);
        left -= k as u64;
        if pipe.write_all(&b[..k]).is_err() {
            break; // It says why below.
        }
    }
    drop(pipe);
    let o = tar.wait_with_output().map_err(|e| e.to_string())?;
    if left > 0 || hex(&h.finalize()) != a.sum {
        return Err("The update is damaged or incomplete.".into());
    }
    if !o.status.success() {
        return Err(format!("The update can't be unpacked: {}", String::from_utf8_lossy(&o.stderr).lines().last().unwrap_or("")));
    }
    for f in &a.files {
        let p = to.join(&f.path[1..]);
        if !fs::symlink_metadata(&p).is_ok_and(|m| m.is_file()) || sum_of(&p)? != (f.size, f.sum.clone()) {
            return Err(format!("{} in the update isn't what it should be.", f.path));
        }
    }
    let n = walk(to)?.len();
    if n != a.files.len() {
        return Err("The update has more in it than it says.".into());
    }
    Ok(())
}

/// Every file below a folder, as paths from there.
fn walk(dir: &Path) -> Res<Vec<PathBuf>> {
    let (mut out, mut todo) = (vec![], vec![dir.to_path_buf()]);
    while let Some(d) = todo.pop() {
        for e in fs::read_dir(&d).map_err(|e| format!("{}: {e}", d.display()))?.flatten() {
            let p = e.path();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                todo.push(p);
            } else {
                out.push(p.strip_prefix(dir).unwrap().to_path_buf());
            }
        }
    }
    out.sort();
    Ok(out)
}

// ------------------------------------------------------------- installing

/// Puts unpacked files in place under `root`. What was there before is kept in
/// `keep`, where `lib/sienna/go-back` finds it: "files", a copy of everything
/// that gets replaced, and "added", a list of what wasn't there. The mark
/// "placing" is there while files are being swapped, so that a power cut in
/// the middle can be put right.
pub fn install(a: &About, from: &Path, root: &Path, keep: &Path) -> Res<()> {
    let err = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    let _ = fs::remove_dir_all(keep);
    let old = keep.join("files");
    fs::create_dir_all(&old).map_err(|e| err(&old, e))?;
    let mut added = String::new();
    let place = |p: &str| root.join(&p[1..]);
    for p in a.files.iter().map(|f| &f.path).chain(&a.gone) {
        let now = place(p);
        if fs::symlink_metadata(&now).is_err() {
            added += &format!("{p}\n");
            continue;
        }
        let to = old.join(&p[1..]);
        fs::create_dir_all(to.parent().unwrap()).map_err(|e| err(&to, e))?;
        copy(&now, &to).map_err(|e| err(&now, e))?;
    }
    fs::write(keep.join("added"), added).map_err(|e| err(keep, e))?;
    fs::write(keep.join("version"), installed(root)).map_err(|e| err(keep, e))?;
    // All of it goes next to the old files first. Only if that works does
    // anything change, and then it's only a matter of names.
    let new = |p: &Path| PathBuf::from(format!("{}.sienna-new", p.display()));
    let ready = (|| {
        for f in &a.files {
            let to = place(&f.path);
            let d = to.parent().unwrap();
            fs::create_dir_all(d).map_err(|e| err(d, e))?;
            let n = new(&to);
            fs::copy(from.join(&f.path[1..]), &n).map_err(|e| err(&n, e))?;
            fs::set_permissions(&n, fs::Permissions::from_mode(f.mode & 0o7777)).map_err(|e| err(&n, e))?;
            fs::File::open(&n).and_then(|f| f.sync_all()).map_err(|e| err(&n, e))?;
        }
        fs::write(keep.join("placing"), "").map_err(|e| err(keep, e))?;
        fs::File::open(keep).and_then(|d| d.sync_all()).map_err(|e| err(keep, e))
    })();
    let done = ready.and_then(|_| {
        for f in &a.files {
            let to = place(&f.path);
            fs::rename(new(&to), &to).map_err(|e| err(&to, e))?;
        }
        for p in &a.gone {
            let _ = fs::remove_file(place(p));
        }
        Ok(())
    });
    if done.is_err() {
        for f in &a.files {
            let _ = fs::remove_file(new(&place(&f.path)));
        }
        if keep.join("placing").exists() {
            go_back(root, keep)?;
        }
    }
    let _ = Command::new("sync").status();
    let _ = fs::remove_file(keep.join("placing"));
    done
}

/// Copies a file with its rights, or a link as a link.
fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
    if from.is_symlink() {
        return std::os::unix::fs::symlink(fs::read_link(from)?, to);
    }
    fs::copy(from, to).map(|_| ())
}

/// Brings back what `install` replaced. The script `lib/sienna/go-back` does
/// the same without this program, in case that's what doesn't work any more.
pub fn go_back(root: &Path, keep: &Path) -> Res<()> {
    let old = keep.join("files");
    for p in walk(&old)? {
        let (from, to) = (old.join(&p), root.join(&p));
        let t = PathBuf::from(format!("{}.sienna-old", to.display()));
        let _ = fs::remove_file(&t);
        copy(&from, &t).and_then(|_| fs::rename(&t, &to)).map_err(|e| format!("{}: {e}", to.display()))?;
    }
    for p in fs::read_to_string(keep.join("added")).unwrap_or_default().lines().filter(|p| allowed(p)) {
        let _ = fs::remove_file(root.join(&p[1..]));
    }
    Ok(())
}

// ----------------------------------------------------------------- making

/// Packs everything in `from` into an update. `a` has the version, the date,
/// the notes and the packages; the rest is filled in here.
pub fn make(mut a: About, from: &Path, key: &SigningKey, to: &Path) -> Res<About> {
    a.files.clear();
    for p in walk(from)? {
        let (full, path) = (from.join(&p), format!("/{}", p.display()));
        if !allowed(&path) {
            return Err(format!("{path} can't be part of an update"));
        }
        let m = fs::symlink_metadata(&full).map_err(|e| e.to_string())?;
        if !m.is_file() {
            return Err(format!("{path} isn't an ordinary file"));
        }
        let (size, sum) = sum_of(&full)?;
        a.files.push(Entry { path, mode: m.permissions().mode() & 0o7777, size, sum });
    }
    let pack = to.with_extension("pack");
    let ok = Command::new("bsdtar").args(["--uid", "0", "--gid", "0", "--zstd", "--options", "zstd:compression-level=16,zstd:threads=4", "-cf"]).arg(&pack).arg("-C").arg(from).args(a.files.iter().map(|f| &f.path[1..])).status();
    if !ok.is_ok_and(|s| s.success()) {
        return Err("packing didn't work".into());
    }
    (a.size, a.sum) = sum_of(&pack)?;
    let text = serde_json::to_vec(&a).map_err(|e| e.to_string())?;
    let mut head = MAGIC.to_vec();
    head.extend((text.len() as u32).to_le_bytes());
    head.extend(text);
    let sig = key.sign(&head);
    // Written to the side, so nobody ever finds half an update.
    let part = to.with_extension("part");
    let w = || -> std::io::Result<()> {
        let mut f = fs::File::create(&part)?;
        f.write_all(&head)?;
        f.write_all(&sig.to_bytes())?;
        std::io::copy(&mut fs::File::open(&pack)?, &mut f)?;
        f.sync_all()?;
        fs::rename(&part, to)
    };
    let r = w().map_err(|e| format!("{}: {e}", to.display()));
    let _ = fs::remove_file(&pack);
    r.map(|_| a)
}

/// The secret key, made the first time it's needed.
pub fn secret_key(p: &Path) -> Res<SigningKey> {
    if let Ok(t) = fs::read_to_string(p) {
        let b = unhex(t.trim()).and_then(|b| b.try_into().ok()).ok_or("that isn't a key for updates")?;
        return Ok(SigningKey::from_bytes(&b));
    }
    let mut b = [0u8; 32];
    fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).map_err(|e| e.to_string())?;
    if let Some(d) = p.parent() {
        fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    fs::write(p, hex(&b) + "\n").map_err(|e| format!("{}: {e}", p.display()))?;
    let _ = fs::set_permissions(p, fs::Permissions::from_mode(0o600));
    Ok(SigningKey::from_bytes(&b))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Lab(PathBuf, SigningKey);
    impl Lab {
        fn new(n: &str) -> Self {
            let d = std::env::temp_dir().join(format!("sienna-update-{}-{n}", std::process::id()));
            let _ = fs::remove_dir_all(&d);
            fs::create_dir_all(&d).unwrap();
            Lab(d, SigningKey::from_bytes(&[7; 32]))
        }
        fn put(&self, p: &str, t: &str, mode: u32) {
            let p = self.0.join(p);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, t).unwrap();
            fs::set_permissions(&p, fs::Permissions::from_mode(mode)).unwrap();
        }
        fn read(&self, p: &str) -> Option<(String, u32)> {
            let p = self.0.join(p);
            Some((fs::read_to_string(&p).ok()?, fs::metadata(&p).ok()?.permissions().mode() & 0o7777))
        }
        /// A system with an old version, and an update for it.
        fn ready(&self) -> (About, PathBuf) {
            self.put("root/usr/bin/tool", "old", 0o755);
            self.put("root/etc/a.conf", "mine", 0o600);
            self.put("root/usr/lib/gone", "bye", 0o644);
            self.put("root/usr/share/sienna/version.json", r#"{"version":"1.1.0"}"#, 0o644);
            self.put("new/usr/bin/tool", "new tool", 0o755);
            self.put("new/usr/lib/sienna/fresh", "fresh", 0o644);
            self.put("new/usr/share/sienna/version.json", r#"{"version":"1.2.0"}"#, 0o644);
            let a = About { version: "1.2.0".into(), notes: vec!["Better".into()], gone: vec!["/usr/lib/gone".into()], ..Default::default() };
            let f = self.0.join("sienna.update");
            (make(a, &self.0.join("new"), &self.1, &f).unwrap(), f)
        }
    }
    impl Drop for Lab {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn there_and_back() {
        let l = Lab::new("all");
        let (made, f) = l.ready();
        let (root, keep, tmp) = (l.0.join("root"), l.0.join("keep"), l.0.join("tmp"));
        let mut r = fs::File::open(f).unwrap();
        let a = open(&mut r, &l.1.verifying_key()).unwrap();
        assert_eq!(a, made);
        assert!(newer(&a.version, &installed(&root)));
        unpack(&a, &mut r, &tmp).unwrap();
        install(&a, &tmp, &root, &keep).unwrap();
        assert_eq!(l.read("root/usr/bin/tool"), Some(("new tool".into(), 0o755)));
        assert_eq!(l.read("root/usr/lib/sienna/fresh"), Some(("fresh".into(), 0o644)));
        assert_eq!((l.read("root/usr/lib/gone"), installed(&root).as_str()), (None, "1.2.0"));
        assert!(!keep.join("placing").exists());
        go_back(&root, &keep).unwrap();
        assert_eq!(l.read("root/usr/bin/tool"), Some(("old".into(), 0o755)));
        assert_eq!(l.read("root/etc/a.conf"), Some(("mine".into(), 0o600)));
        assert_eq!((l.read("root/usr/lib/sienna/fresh"), installed(&root).as_str()), (None, "1.1.0"));
        assert_eq!(l.read("root/usr/lib/gone"), Some(("bye".into(), 0o644)));
    }

    #[test]
    fn a_step_that_fails_changes_nothing() {
        let l = Lab::new("fail");
        let (a, f) = l.ready();
        let (root, tmp) = (l.0.join("root"), l.0.join("tmp"));
        let mut r = fs::File::open(f).unwrap();
        unpack(&open(&mut r, &l.1.verifying_key()).unwrap(), &mut r, &tmp).unwrap();
        // A folder is where one of the files should go.
        fs::remove_file(root.join("usr/share/sienna/version.json")).unwrap();
        l.put("root/usr/share/sienna/version.json/x", "in the way", 0o644);
        assert!(install(&a, &tmp, &root, &l.0.join("keep")).is_err());
        assert_eq!(l.read("root/usr/bin/tool"), Some(("old".into(), 0o755)));
        assert!(l.read("root/usr/lib/sienna/fresh").is_none() && l.read("root/usr/lib/gone").is_some());
        assert!(walk(&root).unwrap().iter().all(|p| !p.to_string_lossy().contains("sienna-new")));
    }

    #[test]
    fn nothing_damaged_or_foreign_gets_in() {
        let l = Lab::new("bad");
        let (_, f) = l.ready();
        let good = fs::read(&f).unwrap();
        let key = l.1.verifying_key();
        let tmp = l.0.join("tmp");
        let try_it = |b: &[u8], key: &VerifyingKey| {
            let mut r = b;
            open(&mut r, key).and_then(|a| unpack(&a, &mut r, &tmp))
        };
        try_it(&good, &key).unwrap();
        assert!(try_it(&good, &SigningKey::from_bytes(&[8; 32]).verifying_key()).is_err(), "someone else's key");
        // Any single byte changed anywhere, and any length but the full one.
        for i in (0..good.len()).step_by(good.len() / 97 + 1) {
            let mut b = good.clone();
            b[i] ^= 0x11;
            assert!(try_it(&b, &key).is_err(), "byte {i} of {}", good.len());
            assert!(try_it(&good[..i], &key).is_err(), "cut at {i}");
        }
        assert!(open(&mut &b"MZ"[..], &key).is_err());
    }

    #[test]
    fn only_the_systems_own_places() {
        for p in ["/usr/bin/x", "/etc/systemd/system/a.service", "/usr/share/a b"] {
            assert!(allowed(p), "{p}");
        }
        for p in ["usr/bin/x", "/home/sienna/x", "/usr/../home/x", "/usr/bin/", "/etc/passwd", "/etc/shadow-", "/etc/sudoers.d/x", "/", "", "/usr//bin/x", "/boot/x", "/usr/bin/a\nb"] {
            assert!(!allowed(p), "{p}");
        }
        assert!(newer("1.10.0", "1.9.9") && newer("2", "1.99") && !newer("1.1.0", "1.1") && !newer("", "1.0.0"));
    }
}
