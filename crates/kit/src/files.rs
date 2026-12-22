//! File chores shared by the desktop and apps: the bin, sizes and dates.

use std::path::{Path, PathBuf};

pub fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/root".into()))
}

pub fn trash_dir() -> PathBuf {
    let base = std::env::var("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|_| home().join(".local/share"));
    base.join("Trash")
}

fn encode(p: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut s = String::new();
    for b in p.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(b) {
            s.push(*b as char);
        } else {
            s += &format!("%{b:02X}");
        }
    }
    s
}

/// Moves something to the bin, remembering where it was.
pub fn trash(p: &Path) -> Result<(), String> {
    let t = trash_dir();
    let (files, info) = (t.join("files"), t.join("info"));
    std::fs::create_dir_all(&files).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&info).map_err(|e| e.to_string())?;
    let name = p.file_name().ok_or("that has no name")?.to_string_lossy().into_owned();
    let to = free_name(&files, &name);
    let n = to.file_name().unwrap().to_string_lossy().into_owned();
    let date = {
        let tm = crate::icons::local_time();
        format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}", tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday, tm.tm_hour, tm.tm_min, tm.tm_sec)
    };
    let note = info.join(format!("{n}.trashinfo"));
    std::fs::write(&note, format!("[Trash Info]\nPath={}\nDeletionDate={date}\n", encode(p))).map_err(|e| e.to_string())?;
    move_path(p, &to).map_err(|e| {
        let _ = std::fs::remove_file(&note);
        e
    })
}

/// Puts something from the bin back where it came from.
pub fn restore(name: &str) -> Result<PathBuf, String> {
    let t = trash_dir();
    let note = t.join("info").join(format!("{name}.trashinfo"));
    let text = std::fs::read_to_string(&note).map_err(|_| "there's no record of where this came from".to_string())?;
    let from = text.lines().find_map(|l| l.strip_prefix("Path=")).map(crate::apps::url_decode).ok_or("the record is damaged")?;
    let mut to = PathBuf::from(from);
    let dir = to.parent().map(Path::to_path_buf).unwrap_or_else(home);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    if to.exists() {
        to = free_name(&dir, &to.file_name().unwrap_or_default().to_string_lossy());
    }
    move_path(&t.join("files").join(name), &to)?;
    let _ = std::fs::remove_file(note);
    Ok(to)
}

pub fn empty_trash() -> Result<(), String> {
    let t = trash_dir();
    for d in ["files", "info"] {
        let Ok(rd) = std::fs::read_dir(t.join(d)) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            let r = if p.is_dir() && !p.is_symlink() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
            r.map_err(|e| format!("{}: {e}", p.display()))?;
        }
    }
    Ok(())
}

/// What `trash` noted about where something in the bin came from.
fn note_of(name: &str) -> PathBuf {
    trash_dir().join("info").join(format!("{name}.trashinfo"))
}

/// Puts something into a folder: this is what dragging does. On the same disk
/// it moves, unless `copy`. To another disk it's always a copy, so nothing can
/// get lost on the way. Nothing is ever replaced: a name that's taken already
/// gets a number.
pub fn put(from: &Path, dir: &Path, copy: bool) -> Result<PathBuf, String> {
    use std::os::unix::fs::MetadataExt;
    let mut name = from.file_name().ok_or("that has no name")?.to_string_lossy().into_owned();
    let bin = trash_dir().join("files");
    if dir == bin {
        return if from.parent() == Some(&bin) { Ok(from.into()) } else { trash(from).map(|_| dir.into()) };
    }
    if !copy && from.parent() == Some(dir) {
        return Ok(from.into());
    }
    if dir.starts_with(from) {
        return Err(format!("\u{201c}{name}\u{201d} can't go into itself."));
    }
    if !dir.is_dir() {
        return Err("That folder isn't there any more.".into());
    }
    let note = (from.parent() == Some(&bin)).then(|| note_of(&name));
    if let Some(t) = note.as_ref().and_then(|n| std::fs::read_to_string(n).ok()) {
        // In the bin it may have been given another name.
        let was = t.lines().find_map(|l| l.strip_prefix("Path=")).map(crate::apps::url_decode);
        name = was.and_then(|w| Path::new(&w).file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or(name);
    }
    let to = free_name(dir, &name);
    let disk = |p: &Path| std::fs::symlink_metadata(p).map(|m| m.dev()).ok();
    if copy || note.is_none() && disk(from) != disk(dir) {
        copy_path(from, &to).inspect_err(|_| {
            // Half a copy is no use to anyone.
            let _ = if to.is_dir() && !to.is_symlink() { std::fs::remove_dir_all(&to) } else { std::fs::remove_file(&to) };
        })?;
    } else {
        move_path(from, &to)?;
        if let Some(n) = note {
            let _ = std::fs::remove_file(n);
        }
    }
    Ok(to)
}

/// Files as other programs expect them in a drag: one address per line.
pub fn to_list(v: &[PathBuf]) -> String {
    v.iter().map(|p| format!("file://{}\r\n", encode(p))).collect()
}
pub fn from_list(s: &str) -> Vec<PathBuf> {
    let host = |l: &str| l.strip_prefix("file://").map(|r| r.find('/').map_or(String::new(), |i| r[i..].to_string()));
    s.lines().filter_map(host).filter(|p| !p.is_empty()).map(|p| PathBuf::from(crate::apps::url_decode(&p))).collect()
}
/// How files are described while they're dragged, and a mark on drags that
/// started in Sienna, which move files. Other programs mean to copy.
pub const LIST: &str = "text/uri-list";
pub const OURS: &str = "application/x-sienna-files";

/// The picture under the pointer while files are dragged: their icons, and how
/// many there are. The first icon is in the top left corner.
pub fn drag_picture(names: &[String], size: f32, scale: f32) -> crate::Image {
    use crate::{Align, Canvas, Color, Image, Rect, TextStyle};
    let side = size + 26.0;
    let px = (side * scale).ceil() as usize;
    let mut img = Image::new(px, px);
    let mut cv = Canvas::on_image(&mut img, scale);
    cv.clear(Color::CLEAR);
    for (i, n) in names.iter().take(3).enumerate().rev() {
        let d = i as f32 * 7.0;
        cv.image(&crate::icons::icon(n, (size * scale) as u32), Rect::new(d, d, size, size), 0.0, if i == 0 { 1.0 } else { 0.7 });
    }
    if names.len() > 1 {
        let t = names.len().to_string();
        let st = TextStyle::new(11.5, Color::WHITE).bold();
        let w = (crate::text::width(&t, &st) + 11.0).max(20.0);
        let r = Rect::new(side - w - 1.0, side - 22.0, w, 20.0);
        cv.fill(r, 10.0, Color::hex(0xff3b30));
        cv.stroke(r, 10.0, 1.2, Color::WHITE);
        cv.text(r, &t, &st, Align::Center);
    }
    img
}

/// Renames, or copies and deletes when the target is on another disk.
pub fn move_path(from: &Path, to: &Path) -> Result<(), String> {
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    copy_path(from, to)?;
    let r = if from.is_dir() && !from.is_symlink() { std::fs::remove_dir_all(from) } else { std::fs::remove_file(from) };
    r.map_err(|e| e.to_string())
}

pub fn copy_path(from: &Path, to: &Path) -> Result<(), String> {
    let err = |e: std::io::Error| format!("{}: {e}", from.display());
    if from.is_symlink() {
        let l = std::fs::read_link(from).map_err(err)?;
        return std::os::unix::fs::symlink(l, to).map_err(err);
    }
    if from.is_dir() {
        if to.starts_with(from) {
            return Err("A folder can't be copied into itself.".into());
        }
        std::fs::create_dir_all(to).map_err(err)?;
        for e in std::fs::read_dir(from).map_err(err)? {
            let e = e.map_err(err)?;
            copy_path(&e.path(), &to.join(e.file_name()))?;
        }
        return Ok(());
    }
    std::fs::copy(from, to).map(|_| ()).map_err(err)
}

/// A name that isn't taken yet: "Report 2.txt", "Report 3.txt"…
pub fn free_name(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    if !p.exists() && !p.is_symlink() {
        return p;
    }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    (2..).map(|n| dir.join(format!("{stem} {n}{ext}"))).find(|p| !p.exists() && !p.is_symlink()).unwrap()
}

pub fn human_size(n: u64) -> String {
    let mut v = n as f64;
    for u in ["bytes", "KB", "MB", "GB", "TB"] {
        if v < 1000.0 || u == "TB" {
            return if u == "bytes" { format!("{n} bytes") } else if v < 10.0 { format!("{v:.1} {u}") } else { format!("{v:.0} {u}") };
        }
        v /= 1000.0;
    }
    unreachable!()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A home folder of its own, so the real bin isn't touched.
    fn place(n: &str) -> PathBuf {
        static ONCE: std::sync::Once = std::sync::Once::new();
        let h = std::env::temp_dir().join(format!("sienna-files-{}", std::process::id()));
        ONCE.call_once(|| {
            std::env::remove_var("XDG_DATA_HOME");
            std::env::set_var("HOME", &h);
        });
        let d = h.join(n);
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn dragging_moves_and_never_replaces() {
        let d = place("move");
        let (a, b) = (d.join("a"), d.join("b"));
        std::fs::create_dir_all(a.join("inner")).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("x.txt"), "one").unwrap();
        std::fs::write(b.join("x.txt"), "two").unwrap();
        // Onto the folder it's already in: nothing happens.
        assert_eq!(put(&a.join("x.txt"), &a, false).unwrap(), a.join("x.txt"));
        let to = put(&a.join("x.txt"), &b, false).unwrap();
        assert_eq!(to, b.join("x 2.txt"));
        assert!(!a.join("x.txt").exists());
        assert_eq!((std::fs::read(b.join("x.txt")).unwrap(), std::fs::read(&to).unwrap()), (b"two".to_vec(), b"one".to_vec()));
        // Copies leave the first one where it is.
        assert_eq!(put(&to, &a, true).unwrap(), a.join("x 2.txt"));
        assert!(to.exists());
        // A folder can't go into itself, or into a folder inside it.
        assert!(put(&a, &a, false).is_err() && put(&a, &a.join("inner"), false).is_err());
        assert!(a.join("inner").is_dir());
        assert!(put(&to, &d.join("nowhere"), false).is_err() && to.exists());
    }

    #[test]
    fn dragging_to_the_bin_and_back() {
        let d = place("bin");
        let bin = trash_dir().join("files");
        for _ in 0..2 {
            std::fs::write(d.join("note.txt"), "hello").unwrap();
            put(&d.join("note.txt"), &bin, false).unwrap();
            assert!(!d.join("note.txt").exists());
        }
        // The second one is "note 2.txt" in there, and gets its own name back.
        let from = bin.join("note 2.txt");
        assert!(from.exists() && note_of("note 2.txt").exists());
        assert_eq!(put(&from, &d, false).unwrap(), d.join("note.txt"));
        assert!(!note_of("note 2.txt").exists());
    }

    #[test]
    fn lists() {
        let v = vec![PathBuf::from("/home/a b/ñ%.txt"), PathBuf::from("/x#y")];
        assert_eq!(from_list(&to_list(&v)), v);
        assert_eq!(from_list("# comment\r\nfile://localhost/etc/hosts\r\nhttps://example.com/a\r\nfile:///tmp/z"), [PathBuf::from("/etc/hosts"), PathBuf::from("/tmp/z")]);
    }
}
