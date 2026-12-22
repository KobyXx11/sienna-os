//! Files dragged from Windows onto Sienna's window. They're sent in small
//! pieces, and the next ones only go when Sienna has written the last ones
//! down, so the mouse never waits for a big file.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

const PIECE: usize = 256 << 10;
/// How many pieces may be on their way at once.
const AHEAD: u64 = 12;

struct Way {
    sent: u64,
    there: u64,
    /// What Sienna said when it couldn't take them.
    problem: Option<String>,
    busy: bool,
}
static WAY: Mutex<Way> = Mutex::new(Way { sent: 0, there: 0, problem: None, busy: false });
static NEWS: Condvar = Condvar::new();

/// Sienna has written down this many pieces, or says what's wrong.
pub fn answer(d: &[u8]) {
    let mut w = WAY.lock().unwrap();
    match d.first() {
        Some(0) if d.len() == 9 => w.there = u64::from_le_bytes(d[1..].try_into().unwrap()),
        Some(1) => w.problem = Some(String::from_utf8_lossy(&d[1..]).into_owned()),
        _ => {}
    }
    NEWS.notify_all();
}

/// Every file and folder in what was dropped: where it is, and its name from
/// there on, with "/" between folders.
fn all(paths: &[PathBuf]) -> Vec<(PathBuf, String, u64, bool)> {
    let mut out = vec![];
    let mut todo: Vec<(PathBuf, String)> = paths.iter().rev().filter_map(|p| Some((p.clone(), p.file_name()?.to_string_lossy().into_owned()))).collect();
    while let Some((p, name)) = todo.pop() {
        // Links could go round in circles.
        let Ok(m) = std::fs::symlink_metadata(&p) else { continue };
        if m.file_type().is_symlink() {
            continue;
        }
        if m.is_dir() {
            let inside = std::fs::read_dir(&p).into_iter().flatten().flatten();
            todo.extend(inside.map(|e| (e.path(), format!("{name}/{}", e.file_name().to_string_lossy()))));
        }
        out.push((p, name, if m.is_dir() { 0 } else { m.len() }, m.is_dir()));
    }
    out
}

/// JSON text, as far as names of files need it.
fn quote(s: &str) -> String {
    let esc = |c: char| match c {
        '"' | '\\' => format!("\\{c}"),
        c if (c as u32) < 32 => format!("\\u{:04x}", c as u32),
        c => c.to_string(),
    };
    format!("\"{}\"", s.chars().map(esc).collect::<String>())
}

/// Sends what was dropped at this place on Sienna's screen. `send` passes on
/// one message; `done` hears how it went.
pub fn start(paths: Vec<PathBuf>, at: (u16, u16), send: fn(u8, &[u8]), done: fn(Result<(), String>)) {
    {
        let mut w = WAY.lock().unwrap();
        if w.busy {
            return done(Err("Sienna is still getting the files from before.".into()));
        }
        *w = Way { sent: 0, there: 0, problem: None, busy: true };
    }
    std::thread::spawn(move || {
        let r = go(&paths, at, send);
        if r.is_err() {
            send(13, &[]);
        }
        WAY.lock().unwrap().busy = false;
        done(r);
    });
}

fn go(paths: &[PathBuf], at: (u16, u16), send: fn(u8, &[u8])) -> Result<(), String> {
    let list = all(paths);
    let files: Vec<String> = list.iter().map(|(_, n, size, dir)| format!("{{\"name\":{},\"size\":{size},\"dir\":{dir}}}", quote(n))).collect();
    let head = format!("{{\"x\":{},\"y\":{},\"files\":[{}]}}", at.0, at.1, files.join(","));
    if head.len() > 900 << 10 {
        return Err("That's too many files at once. Put them in a .zip first.".into());
    }
    send(10, head.as_bytes());
    let mut b = vec![0u8; PIECE];
    for (p, name, size, _) in list.iter().filter(|f| !f.3 && f.2 > 0) {
        let e = |e: std::io::Error| format!("{name} can't be read: {e}");
        let mut f = std::fs::File::open(Path::new(p)).map_err(e)?;
        let mut left = *size;
        while left > 0 {
            let want = left.min(PIECE as u64) as usize;
            f.read_exact(&mut b[..want]).map_err(e)?;
            wait(AHEAD)?;
            send(11, &b[..want]);
            WAY.lock().unwrap().sent += 1;
            left -= want as u64;
        }
    }
    wait(1)?;
    send(12, &[]);
    Ok(())
}

/// Until fewer than `ahead` pieces are on their way.
fn wait(ahead: u64) -> Result<(), String> {
    let mut w = WAY.lock().unwrap();
    loop {
        if let Some(p) = w.problem.take() {
            return Err(p);
        }
        if w.sent < w.there + ahead {
            return Ok(());
        }
        let (g, t) = NEWS.wait_timeout(w, Duration::from_secs(20)).unwrap();
        w = g;
        if t.timed_out() {
            return Err("Sienna doesn't answer.".into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_come_before_what_is_in_them() {
        let d = std::env::temp_dir().join(format!("sienna-drop-{}", std::process::id()));
        std::fs::create_dir_all(d.join("a/b")).unwrap();
        std::fs::write(d.join("a/b/x.txt"), "123").unwrap();
        std::fs::write(d.join("y \u{e9}.txt"), "").unwrap();
        let v = all(&[d.join("a"), d.join("y \u{e9}.txt"), d.join("missing")]);
        let names: Vec<(&str, u64, bool)> = v.iter().map(|f| (f.1.as_str(), f.2, f.3)).collect();
        assert_eq!(names, [("a", 0, true), ("a/b", 0, true), ("a/b/x.txt", 3, false), ("y \u{e9}.txt", 0, false)]);
        std::fs::remove_dir_all(d).unwrap();
        assert_eq!(quote("a\"b\\c\n"), "\"a\\\"b\\\\c\\u000a\"");
    }
}
