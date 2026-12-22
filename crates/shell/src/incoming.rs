//! Files dragged from Windows onto Sienna's window. They come in pieces through
//! a port of their own and are written down on the side. Then they're let go
//! at the same place on the desktop, as if they had been dragged from here.

use crate::system::BusMsg;
use serde::Deserialize;
use smithay::reexports::calloop::channel::Sender;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

const PORT: &str = "/dev/virtio-ports/org.sienna.files";

#[derive(Deserialize)]
struct Begin {
    x: f32,
    y: f32,
    files: Vec<Item>,
}
#[derive(Deserialize)]
struct Item {
    name: String,
    size: u64,
    dir: bool,
}

/// Files on their way in.
struct Job {
    dir: PathBuf,
    at: (f32, f32),
    /// What's still to come, last one first.
    todo: Vec<(PathBuf, u64)>,
    open: Option<(File, u64)>,
    top: Vec<PathBuf>,
    pieces: u64,
    all: u64,
    got: u64,
    since: Instant,
    shown: Instant,
}

/// Only plain names below the folder they're meant for.
fn safe(dir: &Path, name: &str) -> Option<PathBuf> {
    let p = Path::new(name);
    let plain = !name.is_empty() && p.components().all(|c| matches!(c, Component::Normal(_))) && !name.contains('\0');
    plain.then(|| dir.join(p))
}

fn free(p: &Path) -> u64 {
    rustix::fs::statvfs(p).map_or(0, |s| s.f_bavail * s.f_frsize)
}

impl Job {
    fn new(base: &Path, b: Begin) -> Result<Job, String> {
        let e = |e: std::io::Error| format!("Sienna can't write them down: {e}");
        fs::create_dir_all(base).map_err(e)?;
        // Folders of earlier ones, now that everything was moved out of them.
        for d in fs::read_dir(base).map_err(e)?.flatten() {
            let _ = fs::remove_dir(d.path());
        }
        let all: u64 = b.files.iter().map(|f| f.size).sum();
        if all + (200 << 20) > free(base) {
            return Err(format!("They need {}, and Sienna has {} free.", sienna_kit::files::human_size(all), sienna_kit::files::human_size(free(base))));
        }
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis();
        let dir = base.join(n.to_string());
        fs::create_dir(&dir).map_err(e)?;
        let (mut todo, mut top) = (vec![], vec![]);
        for f in &b.files {
            let p = safe(&dir, &f.name).ok_or_else(|| format!("\u{201c}{}\u{201d} isn't a name Sienna can use.", f.name))?;
            if p.parent() == Some(&dir) {
                top.push(p.clone());
            }
            if f.dir {
                fs::create_dir_all(&p).map_err(e)?;
                continue;
            }
            fs::create_dir_all(p.parent().unwrap()).map_err(e)?;
            File::create(&p).map_err(e)?;
            if f.size > 0 {
                todo.push((p, f.size));
            }
        }
        todo.reverse();
        let now = Instant::now();
        Ok(Job { dir, at: (b.x, b.y), todo, open: None, top, pieces: 0, all, got: 0, since: now, shown: now })
    }
    /// Pieces hold one file's contents each, in the order of the list.
    fn piece(&mut self, d: &[u8]) -> Result<(), String> {
        if self.open.is_none() {
            let (p, size) = self.todo.pop().ok_or("More arrived than was announced.")?;
            self.open = Some((OpenOptions::new().write(true).open(&p).map_err(|e| e.to_string())?, size));
        }
        let (f, left) = self.open.as_mut().unwrap();
        if d.len() as u64 > *left {
            return Err("More arrived than was announced.".into());
        }
        f.write_all(d).map_err(|e| format!("Sienna can't write them down: {e}"))?;
        *left -= d.len() as u64;
        if *left == 0 {
            self.open = None;
        }
        self.pieces += 1;
        self.got += d.len() as u64;
        Ok(())
    }
}

fn answer(port: &mut File, d: &[u8]) {
    let mut m = vec![0u8];
    m.extend((d.len() as u32).to_le_bytes());
    m.extend(d);
    let _ = port.write_all(&m);
}

/// Fills all of `b`. False when nobody is on the other side any more.
fn full(port: &mut File, b: &mut [u8]) -> bool {
    let mut at = 0;
    while at < b.len() {
        match port.read(&mut b[at..]) {
            Ok(0) | Err(_) => return false,
            Ok(n) => at += n,
        }
    }
    true
}

pub fn listen(tell: Sender<BusMsg>) {
    std::thread::spawn(move || {
        // Only in a window on Windows, and only if that's new enough.
        let Ok(mut port) = OpenOptions::new().read(true).write(true).open(PORT) else { return };
        let base = sienna_kit::files::home().join(".cache/sienna/incoming");
        let _ = fs::remove_dir_all(&base); // Left behind by a run that was cut short.
        let mut job: Option<Job> = None;
        let mut head = [0u8; 5];
        loop {
            if !full(&mut port, &mut head) {
                if let Some(j) = job.take() {
                    let _ = fs::remove_dir_all(j.dir);
                }
                std::thread::sleep(Duration::from_millis(500));
                continue;
            }
            let n = u32::from_le_bytes(head[1..].try_into().unwrap()) as usize;
            let mut d = vec![0; n.min(1 << 20)];
            if !full(&mut port, &mut d) {
                continue;
            }
            let r = match head[0] {
                10 => {
                    if let Some(j) = job.take() {
                        let _ = fs::remove_dir_all(j.dir);
                    }
                    let made = serde_json::from_slice::<Begin>(&d).map_err(|e| e.to_string()).and_then(|b| Job::new(&base, b));
                    made.map(|j| job = Some(j))
                }
                11 => job.as_mut().map_or(Ok(()), |j| {
                    j.piece(&d)?;
                    answer(&mut port, &[&[0u8][..], &j.pieces.to_le_bytes()].concat());
                    if j.since.elapsed() > Duration::from_millis(800) && j.shown.elapsed() > Duration::from_millis(150) {
                        j.shown = Instant::now();
                        let _ = tell.send(BusMsg::Incoming(j.got as f32 / j.all.max(1) as f32));
                    }
                    Ok(())
                }),
                12 => {
                    if let Some(j) = job.take() {
                        if j.todo.is_empty() && j.open.is_none() {
                            let _ = tell.send(BusMsg::Arrived { files: j.top, x: j.at.0, y: j.at.1 });
                        } else {
                            let _ = fs::remove_dir_all(j.dir);
                        }
                    }
                    Ok(())
                }
                13 => {
                    if let Some(j) = job.take() {
                        let _ = fs::remove_dir_all(j.dir);
                    }
                    Ok(())
                }
                _ => Ok(()),
            };
            if let Err(e) = r {
                answer(&mut port, &[&[1u8][..], e.as_bytes()].concat());
                if let Some(j) = job.take() {
                    let _ = fs::remove_dir_all(j.dir);
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_arrive_in_pieces() {
        let base = std::env::temp_dir().join(format!("sienna-in-{}", std::process::id()));
        let b: Begin = serde_json::from_str(r#"{"x":5,"y":7,"files":[{"name":"a","size":0,"dir":true},{"name":"a/x.txt","size":5,"dir":false},{"name":"empty","size":0,"dir":false},{"name":"y","size":2,"dir":false}]}"#).unwrap();
        let mut j = Job::new(&base, b).unwrap();
        for p in [&b"hel"[..], b"lo", b"yo"] {
            j.piece(p).unwrap();
        }
        assert!(j.todo.is_empty() && j.open.is_none() && j.piece(b"more").is_err());
        assert_eq!(fs::read(j.dir.join("a/x.txt")).unwrap(), b"hello");
        assert_eq!(fs::read(j.dir.join("y")).unwrap(), b"yo");
        assert_eq!(j.top, [j.dir.join("a"), j.dir.join("empty"), j.dir.join("y")]);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn names_stay_inside_their_folder() {
        let d = Path::new("/tmp/x");
        for n in ["", "/etc/passwd", "../y", "a/../../y", "a/./../b", ".."] {
            assert_eq!(safe(d, n), None, "{n}");
        }
        assert_eq!(safe(d, "a/b c.txt"), Some(d.join("a/b c.txt")));
    }
}
