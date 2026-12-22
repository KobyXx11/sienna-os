//! Files: browse, preview, copy, rename and delete.

use crate::sys;
use crate::Res;
use sienna_kit::{client, files as fs, icons, text, Align, Cmd, Color, Image, Look, Menu, MenuItem as M, Rect, Sym, TextStyle, Ui};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::SystemTime;

#[derive(Clone)]
struct Entry {
    path: PathBuf,
    name: String,
    dir: bool,
    size: u64,
    at: SystemTime,
    icon: String,
}

enum Msg {
    Thumb(PathBuf, Option<Image>),
    Done(Result<(), String>),
}

#[derive(Clone, Copy, PartialEq)]
enum Sort {
    Name,
    Date,
    Size,
    Kind,
}

struct Files {
    dir: PathBuf,
    back: Vec<PathBuf>,
    fwd: Vec<PathBuf>,
    items: Vec<Entry>,
    sel: HashSet<PathBuf>,
    last: Option<usize>,
    view: usize,
    q: String,
    hidden: bool,
    sort: Sort,
    desc: bool,
    rename: Option<(PathBuf, String)>,
    confirm: Option<Confirm>,
    preview: Option<PathBuf>,
    info: Option<PathBuf>,
    error: Option<String>,
    thumbs: HashMap<PathBuf, Option<Rc<Image>>>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    waker: client::Waker,
    seen: Option<SystemTime>,
    checked: f64,
    /// Files were just dragged out: look for changes more often until then.
    hurry: f64,
    busy: usize,
    title: String,
    disks: Vec<(String, PathBuf)>,
    typed: (String, f64),
    /// The folder that dragged files are over, and since when.
    aim: Option<PathBuf>,
    aimed: (Option<PathBuf>, f64),
    /// Where a box to select with started, in the list's own space, and what
    /// was selected before it.
    band: Option<((f32, f32), HashSet<PathBuf>)>,
}

#[derive(Clone, PartialEq)]
enum Confirm {
    Delete(Vec<PathBuf>),
    EmptyBin,
}

const SIDE: f32 = 196.0;
const BAR: f32 = 52.0;

fn clip_file() -> PathBuf {
    PathBuf::from(std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into())).join("sienna-files-clipboard.json")
}

fn kind(e: &Entry) -> String {
    if e.dir {
        return "Folder".into();
    }
    let x = e.path.extension().map(|x| x.to_string_lossy().to_uppercase()).unwrap_or_default();
    match e.icon.as_str() {
        "file-image" => format!("{x} image"),
        "file-audio" => format!("{x} audio"),
        "file-video" => format!("{x} video"),
        "file-pdf" => "PDF document".into(),
        "file-archive" => format!("{x} archive"),
        "file-exe" => "Windows program".into(),
        "file-code" => format!("{x} source"),
        "file-text" => "Text".into(),
        _ if x.is_empty() => "File".into(),
        _ => format!("{x} file"),
    }
}

impl Files {
    fn bin(&self) -> bool {
        self.dir == fs::trash_dir().join("files")
    }
    fn go(&mut self, d: PathBuf) {
        if d != self.dir {
            self.back.push(std::mem::replace(&mut self.dir, d));
            self.fwd.clear();
        }
        self.arrive();
    }
    fn arrive(&mut self) {
        self.q.clear();
        self.sel.clear();
        self.last = None;
        self.rename = None;
        self.seen = None;
        self.load();
    }
    fn load(&mut self) {
        let _ = self.bin().then(|| std::fs::create_dir_all(&self.dir));
        self.seen = std::fs::metadata(&self.dir).and_then(|m| m.modified()).ok();
        let rd = match std::fs::read_dir(&self.dir) {
            Ok(r) => r,
            Err(e) => {
                self.items.clear();
                self.error = Some(match e.kind() {
                    std::io::ErrorKind::PermissionDenied => "You don't have permission to open this folder.".into(),
                    _ => format!("This folder can't be opened: {e}"),
                });
                return;
            }
        };
        self.items = rd
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                if name.starts_with('.') && !self.hidden {
                    return None;
                }
                let path = e.path();
                let m = std::fs::metadata(&path).or_else(|_| e.metadata()).ok()?;
                if let Some(a) = sienna_kit::apps::shortcut(&path) {
                    return Some(Entry { icon: a.icon, name: a.name, dir: false, size: m.len(), at: m.modified().unwrap_or(SystemTime::UNIX_EPOCH), path });
                }
                Some(Entry { icon: icons::for_file(&path, m.is_dir()), name, dir: m.is_dir(), size: m.len(), at: m.modified().unwrap_or(SystemTime::UNIX_EPOCH), path })
            })
            .collect();
        self.order();
        let have: HashSet<PathBuf> = self.items.iter().map(|i| i.path.clone()).collect();
        self.sel.retain(|p| have.contains(p));
        self.disks = disks();
    }
    fn order(&mut self) {
        let s = self.sort;
        self.items.sort_by(|a, b| {
            let n = || natural(&a.name, &b.name);
            b.dir.cmp(&a.dir).then_with(|| match s {
                Sort::Name => n(),
                Sort::Date => b.at.cmp(&a.at).then_with(n),
                Sort::Size => b.size.cmp(&a.size).then_with(n),
                Sort::Kind => kind(a).cmp(&kind(b)).then_with(n),
            })
        });
        if self.desc {
            self.items.reverse();
        }
    }
    fn shown(&self) -> Vec<usize> {
        let q = self.q.to_lowercase();
        (0..self.items.len()).filter(|i| q.is_empty() || self.items[*i].name.to_lowercase().contains(&q)).collect()
    }
    fn picked(&self) -> Vec<PathBuf> {
        self.items.iter().filter(|i| self.sel.contains(&i.path)).map(|i| i.path.clone()).collect()
    }
    fn open(&mut self, p: &Path) {
        if p.is_dir() {
            return self.go(p.to_path_buf());
        }
        if self.bin() {
            self.error = Some("Put this back first, then open it.".into());
            return;
        }
        let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        if matches!(ext.as_str(), "zip" | "tar" | "gz" | "xz" | "zst" | "7z" | "rar" | "bz2" | "tgz") {
            return self.extract(p);
        }
        if let Err(e) = sienna_kit::apps::open(&p.to_string_lossy()) {
            self.error = Some(e);
        }
    }
    /// Runs slow file work on another thread.
    fn job(&mut self, f: impl FnOnce() -> Result<(), String> + Send + 'static) {
        self.busy += 1;
        let (tx, w) = (self.tx.clone(), self.waker.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Done(f()));
            w.wake();
        });
    }
    fn extract(&mut self, p: &Path) {
        let (p, dir) = (p.to_path_buf(), self.dir.clone());
        self.job(move || {
            let stem = p.file_stem().unwrap_or_default().to_string_lossy().trim_end_matches(".tar").to_string();
            let to = fs::free_name(&dir, &stem);
            std::fs::create_dir_all(&to).map_err(|e| e.to_string())?;
            let o = std::process::Command::new("bsdtar").arg("-xf").arg(&p).arg("-C").arg(&to).output().map_err(|e| e.to_string())?;
            if !o.status.success() {
                let _ = std::fs::remove_dir(&to);
                return Err(format!("That archive couldn't be opened. {}", String::from_utf8_lossy(&o.stderr).lines().last().unwrap_or("")));
            }
            Ok(())
        });
    }
    fn compress(&mut self) {
        let (items, dir) = (self.picked(), self.dir.clone());
        if items.is_empty() {
            return;
        }
        self.job(move || {
            let base = if items.len() == 1 { items[0].file_stem().unwrap_or_default().to_string_lossy().into_owned() } else { "Archive".into() };
            let to = fs::free_name(&dir, &format!("{base}.zip"));
            let names: Vec<_> = items.iter().filter_map(|p| p.file_name()).collect();
            let o = std::process::Command::new("bsdtar").arg("-a").arg("-cf").arg(&to).arg("-C").arg(&dir).arg("--").args(names).output().map_err(|e| e.to_string())?;
            if o.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&o.stderr).trim().to_string()) }
        });
    }
    fn clip(&mut self, cut: bool) {
        let v = self.picked();
        if !v.is_empty() {
            let _ = std::fs::write(clip_file(), serde_json::json!({"cut": cut, "files": v}).to_string());
        }
    }
    fn paste(&mut self) {
        let Some(j) = std::fs::read_to_string(clip_file()).ok().and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()) else { return };
        let cut = j["cut"] == true;
        let v: Vec<PathBuf> = serde_json::from_value(j["files"].clone()).unwrap_or_default();
        if cut {
            let _ = std::fs::remove_file(clip_file());
        }
        self.put(v, cut);
    }
    fn put(&mut self, v: Vec<PathBuf>, cut: bool) {
        let dir = self.dir.clone();
        self.job(move || {
            for p in v {
                let Some(n) = p.file_name() else { continue };
                if cut && p.parent() == Some(&dir) {
                    continue;
                }
                let to = fs::free_name(&dir, &n.to_string_lossy());
                if cut { fs::move_path(&p, &to)? } else { fs::copy_path(&p, &to)? }
            }
            Ok(())
        });
    }
    /// Files were let go over a folder.
    fn take(&mut self, v: Vec<PathBuf>, to: PathBuf, copy: bool) {
        self.job(move || {
            // The rest still goes when one of them can't.
            let bad: Vec<String> = v.iter().filter_map(|p| fs::put(p, &to, copy).err()).collect();
            bad.into_iter().next().map_or(Ok(()), Err)
        });
    }
    /// Marks a folder as the place for dragged files while they're over it.
    fn landing(&mut self, ui: &mut Ui, r: Rect, p: &Path) {
        let over = ui.inp.dragging || !ui.inp.dropped.is_empty();
        if over && ui.hovering(r) && !ui.inp.carrying.iter().any(|c| c == p) {
            self.aim = Some(p.to_path_buf());
            let c = ui.th.accent;
            ui.cv.fill(r, 7.0, c.alpha(0.22));
            ui.cv.stroke(r, 7.0, 2.0, c);
        }
    }
    /// The selection, on its way out of the window. The item under the pointer
    /// comes first.
    fn pick_up(&mut self, ui: &mut Ui, e: &Entry, size: f32, hold: (f32, f32)) {
        let mut v = vec![e.path.clone()];
        v.extend(self.picked().into_iter().filter(|p| *p != e.path));
        let icons: Vec<String> = v.iter().map(|p| self.items.iter().find(|i| i.path == *p).map_or(String::new(), |i| i.icon.clone())).collect();
        let picture = fs::drag_picture(&icons, size, ui.cv.scale);
        ui.cmd(Cmd::Drag { files: v, picture, hold: (hold.0.clamp(0.0, size), hold.1.clamp(0.0, size)) });
    }
    fn new_folder(&mut self, ui: &mut Ui) {
        let p = fs::free_name(&self.dir, "New Folder");
        match std::fs::create_dir(&p) {
            Ok(()) => {
                self.load();
                self.sel = HashSet::from([p.clone()]);
                self.start_rename(p, ui);
            }
            Err(e) => self.error = Some(format!("A folder can't be made here: {e}")),
        }
    }
    fn start_rename(&mut self, p: PathBuf, ui: &mut Ui) {
        let n = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        self.rename = Some((p, n));
        ui.focus("rename");
    }
    fn finish_rename(&mut self) {
        let Some((p, n)) = self.rename.take() else { return };
        let n = n.trim();
        if n.is_empty() || Some(n) == p.file_name().and_then(|x| x.to_str()) {
            return;
        }
        if n.contains('/') || n == "." || n == ".." {
            self.error = Some("A name can't contain \"/\".".into());
            return;
        }
        let to = p.with_file_name(n);
        if to.exists() {
            self.error = Some(format!("There's already something called \"{n}\" here."));
            return;
        }
        match std::fs::rename(&p, &to) {
            Ok(()) => {
                self.load();
                self.sel = HashSet::from([to]);
            }
            Err(e) => self.error = Some(format!("That couldn't be renamed: {e}")),
        }
    }
    fn to_bin(&mut self) {
        let v = self.picked();
        if v.is_empty() {
            return;
        }
        if self.bin() {
            self.confirm = Some(Confirm::Delete(v));
            return;
        }
        for p in v {
            if let Err(e) = fs::trash(&p) {
                self.error = Some(format!("That couldn't be moved to the Bin: {e}"));
                break;
            }
        }
        self.load();
    }

    fn act(&mut self, a: &str, ui: &mut Ui) {
        match a {
            "window" => {
                let _ = sienna_kit::apps::spawn_str(&["sienna-apps", "files", &self.dir.to_string_lossy()]);
            }
            "folder" => self.new_folder(ui),
            "file" => {
                let p = fs::free_name(&self.dir, "Untitled.txt");
                match std::fs::write(&p, "") {
                    Ok(()) => {
                        self.load();
                        self.sel = HashSet::from([p.clone()]);
                        self.start_rename(p, ui);
                    }
                    Err(e) => self.error = Some(format!("A file can't be made here: {e}")),
                }
            }
            "open" => {
                for p in self.picked() {
                    self.open(&p);
                }
            }
            "game" => {
                for p in self.picked().into_iter().take(1) {
                    let _ = sienna_kit::apps::spawn_str(&["sienna-apps", "winapps", "--game", &p.to_string_lossy()]);
                }
            }
            "edit-text" => {
                for p in self.picked() {
                    let _ = sienna_kit::apps::spawn_str(&["sienna-apps", "editor", &p.to_string_lossy()]);
                }
            }
            "terminal" => {
                let d = self.dir.to_string_lossy().into_owned();
                let _ = sienna_kit::apps::spawn_str(&["sienna-apps", "terminal", "-e", "bash", "-c", "cd \"$0\" && exec \"${SHELL:-bash}\"", &d]);
            }
            "rename" => {
                if let Some(p) = self.picked().first().cloned() {
                    self.start_rename(p, ui);
                }
            }
            "copy" => self.clip(false),
            "cut" => self.clip(true),
            "paste" => self.paste(),
            "duplicate" => {
                let v = self.picked();
                self.put(v, false);
            }
            "compress" => self.compress(),
            "extract" => {
                for p in self.picked() {
                    self.extract(&p);
                }
            }
            "trash" => self.to_bin(),
            "putback" => {
                for p in self.picked() {
                    if let Err(e) = fs::restore(&p.file_name().unwrap_or_default().to_string_lossy()) {
                        self.error = Some(format!("That couldn't be put back: {e}"));
                    }
                }
                self.load();
            }
            "empty" => self.confirm = Some(Confirm::EmptyBin),
            "wallpaper" => {
                if let Some(p) = self.picked().first() {
                    let p = p.to_string_lossy().into_owned();
                    sienna_kit::Settings::change(|s| s.wallpaper = p);
                }
            }
            "look" => self.preview = if self.preview.is_some() { None } else { self.picked().first().cloned() },
            "info" => self.info = self.picked().first().cloned().or(Some(self.dir.clone())),
            "all" => self.sel = self.shown().iter().map(|i| self.items[*i].path.clone()).collect(),
            "icons" => self.view = 0,
            "list" => self.view = 1,
            "hidden" => {
                self.hidden = !self.hidden;
                self.load();
            }
            "back" => {
                if let Some(d) = self.back.pop() {
                    self.fwd.push(std::mem::replace(&mut self.dir, d));
                    self.arrive();
                }
            }
            "forward" => {
                if let Some(d) = self.fwd.pop() {
                    self.back.push(std::mem::replace(&mut self.dir, d));
                    self.arrive();
                }
            }
            "up" => {
                if let Some(p) = self.dir.parent().map(Path::to_path_buf) {
                    let from = self.dir.clone();
                    self.go(p);
                    self.sel = HashSet::from([from]);
                }
            }
            a if a.starts_with("go:") => self.go(fs::home().join(&a[3..])),
            a if a.starts_with("sort:") => {
                let s = [Sort::Name, Sort::Date, Sort::Size, Sort::Kind][a[5..].parse::<usize>().unwrap_or(0)];
                self.desc = self.sort == s && !self.desc;
                self.sort = s;
                self.order();
            }
            _ => {}
        }
    }

    fn thumb(&mut self, p: &Path) -> Option<Rc<Image>> {
        if let Some(t) = self.thumbs.get(p) {
            return t.clone();
        }
        self.thumbs.insert(p.to_path_buf(), None);
        let (p, tx, w) = (p.to_path_buf(), self.tx.clone(), self.waker.clone());
        std::thread::spawn(move || {
            let big = std::fs::metadata(&p).map(|m| m.len() > 60_000_000).unwrap_or(true);
            let i = if big { None } else { Image::load(&p) }.map(|i| {
                let k = (192.0 / i.w.max(i.h) as f32).min(1.0);
                i.resized(((i.w as f32 * k) as usize).max(1), ((i.h as f32 * k) as usize).max(1))
            });
            let _ = tx.send(Msg::Thumb(p, i));
            w.wake();
        });
        None
    }

    fn click(&mut self, ui: &mut Ui, id: u64, r: Rect, ic: Rect, n: usize, order: &[usize]) -> bool {
        let e = self.items[order[n]].clone();
        if e.dir {
            self.landing(ui, r, &e.path);
        }
        let resp = ui.interact(id, r);
        let m = ui.inp.mods;
        let plain = !m.ctrl && !m.logo && !m.shift;
        let far = resp.drag.0.abs().max(resp.drag.1.abs());
        if resp.held && far > 6.0 && self.sel.contains(&e.path) {
            let at = ui.mouse();
            self.pick_up(ui, &e, ic.w.max(40.0), (at.0 - resp.drag.0 - ic.x, at.1 - resp.drag.1 - ic.y));
            return true;
        }
        if resp.clicked && plain && far < 4.0 && self.sel.len() > 1 {
            // Several stay selected while they're dragged; a click picks one.
            self.sel = HashSet::from([e.path.clone()]);
            self.last = Some(n);
        }
        if resp.pressed && !resp.double {
            if m.ctrl || m.logo {
                if !self.sel.remove(&e.path) {
                    self.sel.insert(e.path.clone());
                }
                self.last = Some(n);
            } else if m.shift && self.last.is_some() {
                let l = self.last.unwrap();
                self.sel = order[l.min(n)..=l.max(n)].iter().map(|i| self.items[*i].path.clone()).collect();
            } else if !self.sel.contains(&e.path) {
                self.sel = HashSet::from([e.path.clone()]);
                self.last = Some(n);
            }
        }
        if resp.right {
            if !self.sel.contains(&e.path) {
                self.sel = HashSet::from([e.path.clone()]);
                self.last = Some(n);
            }
            self.item_menu(ui, &e);
        }
        if resp.double {
            self.open(&e.path);
            return true;
        }
        false
    }

    fn item_menu(&mut self, ui: &mut Ui, e: &Entry) {
        let id = sienna_kit::ui::hash_id("ctx");
        let one = self.sel.len() == 1;
        let v = if self.bin() {
            vec![M::new("putback", "Put Back"), M::sep(), M::new("trash", "Delete Immediately…")]
        } else {
            let mut v = vec![M::new("open", "Open")];
            if e.icon == "file-exe" && e.path.extension().is_some_and(|x| x.eq_ignore_ascii_case("exe")) {
                v.push(M::new("game", "Open as a Game (Proton)"));
            }
            if !e.dir && !matches!(e.icon.as_str(), "file-exe" | "file-image" | "file-audio" | "file-video" | "file-archive") {
                v.push(M::new("edit-text", "Open in Text Editor"));
            }
            if e.icon == "file-archive" {
                v.push(M::new("extract", "Extract Here"));
            }
            if e.icon == "file-image" && one {
                v.push(M::new("wallpaper", "Set as Wallpaper"));
            }
            v.extend([M::sep(), M::key("look", "Quick Look", "Space").enable(one), M::new("info", "Get Info").enable(one), M::key("rename", "Rename", "F2").enable(one)]);
            v.extend([M::sep(), M::key("copy", "Copy", "Ctrl+C"), M::key("cut", "Cut", "Ctrl+X"), M::new("duplicate", "Duplicate"), M::new("compress", "Compress"), M::sep(), M::key("trash", "Move to Bin", "Del")]);
            v
        };
        ui.context_menu(id, v);
    }

    /// Files over the window, or let go there.
    fn dropping(&mut self, ui: &mut Ui, a: Rect) {
        let v: Vec<PathBuf> = std::mem::take(&mut ui.inp.dropped).into_iter().map(PathBuf::from).collect();
        if !v.is_empty() {
            let to = self.aim.take().unwrap_or_else(|| self.dir.clone());
            self.aimed = (None, 0.0);
            return self.take(v, to, ui.inp.drop_copy);
        }
        if !ui.inp.dragging {
            self.aimed = (None, 0.0);
            return;
        }
        if self.aim.is_none() && !ui.inp.carrying.iter().any(|c| c.parent() == Some(&self.dir)) {
            ui.cv.stroke(a.inset(2.0), 6.0, 3.0, ui.th.accent.alpha(0.8));
        }
        // Waiting over a folder opens it, to put things further inside.
        if self.aim != self.aimed.0 {
            self.aimed = (self.aim.clone(), ui.inp.time);
        }
        if let Some(p) = self.aim.clone().filter(|p| *p != self.dir && !p.ends_with("Trash/files")) {
            if ui.inp.time - self.aimed.1 > 1.0 {
                self.aimed = (None, ui.inp.time);
                return self.go(p);
            }
            ui.repaint_in(0.1);
        }
    }

    fn sidebar(&mut self, ui: &mut Ui, r: Rect) {
        let th = ui.th;
        ui.cv.rect(r, th.sidebar);
        let home = fs::home();
        let mut y = 50.0;
        let row = |y: &mut f32| {
            let q = Rect::new(8.0, *y, SIDE - 16.0, 28.0);
            *y += 28.0;
            q
        };
        sys::sidebar_head(ui, row(&mut y), "Favourites");
        let mut to = None;
        for (n, s, d) in [("Home", "house", ""), ("Desktop", "desktop", "Desktop"), ("Documents", "doc", "Documents"), ("Downloads", "download", "Downloads"), ("Pictures", "photo", "Pictures"), ("Music", "note", "Music"), ("Videos", "film", "Videos")] {
            let p = if d.is_empty() { home.clone() } else { home.join(d) };
            let r = row(&mut y);
            if sys::sidebar_row(ui, r, s, n, self.dir == p) {
                to = Some(p.clone());
            }
            self.landing(ui, r, &p);
        }
        y += 8.0;
        sys::sidebar_head(ui, row(&mut y), "Places");
        if sys::sidebar_row(ui, row(&mut y), "drive", "Sienna", self.dir == Path::new("/")) {
            to = Some("/".into());
        }
        let c = home.join(".wine/drive_c");
        if c.exists() {
            let r = row(&mut y);
            if sys::sidebar_row(ui, r, "window", "Windows C:", self.dir == c) {
                to = Some(c.clone());
            }
            self.landing(ui, r, &c);
        }
        for (n, p) in self.disks.clone() {
            let r = row(&mut y);
            if sys::sidebar_row(ui, r, "drive", &n, self.dir == p) {
                to = Some(p.clone());
            }
            self.landing(ui, r, &p);
        }
        let (r, bin) = (row(&mut y), fs::trash_dir().join("files"));
        if sys::sidebar_row(ui, r, "trash", "Bin", self.bin()) {
            to = Some(bin.clone());
        }
        self.landing(ui, r, &bin);
        if let Some(p) = to {
            self.go(p);
        }
        ui.drag_area(Rect::new(0.0, 0.0, SIDE, 46.0));
        ui.vline(SIDE, 0.0, r.h);
    }

    fn icon_view(&mut self, ui: &mut Ui, a: Rect, order: &[usize]) {
        let th = ui.th;
        let cols = (((a.w - 12.0) / 112.0) as usize).max(1);
        let (cw, ch) = ((a.w - 12.0) / cols as f32, 116.0);
        let rows = order.len().div_ceil(cols);
        self.keys(ui, order, cols, |ui, n| ui.scroll_into_view("grid", a.h, (n / cols) as f32 * ch, ch + 10.0));
        ui.scroll(a, "grid", rows as f32 * ch + 16.0, |ui, v| {
            let first = ((v.y - 8.0) / ch).floor().max(0.0) as usize * cols;
            let last = ((((v.bottom()) / ch).ceil() as usize) * cols).min(order.len());
            for n in first..last {
                let e = self.items[order[n]].clone();
                let c = Rect::new(6.0 + (n % cols) as f32 * cw, 8.0 + (n / cols) as f32 * ch, cw, ch);
                let on = self.sel.contains(&e.path);
                let ic = Rect::new(c.cx() - 32.0, c.y + 6.0, 64.0, 64.0);
                if on {
                    ui.cv.fill(ic.inset(-5.0), 9.0, th.select_dim);
                }
                let t = (e.icon == "file-image").then(|| self.thumb(&e.path)).flatten();
                if let Some(t) = t {
                    let k = (64.0 / t.w.max(t.h) as f32).min(1.0);
                    let r = ic.centered(t.w as f32 * k, t.h as f32 * k);
                    ui.cv.shadow(r.offset(0.0, 1.0), 3.0, 5.0, Color::black(0.30));
                    ui.cv.image(&t, r, 3.0, 1.0);
                } else {
                    let s = ui.cv.scale;
                    ui.cv.image(&icons::icon(&e.icon, (64.0 * s) as u32), ic, 0.0, 1.0);
                }
                let hot = icon_spot(n, cols, cw, ch);
                if self.rename.as_ref().is_some_and(|r| r.0 == e.path) {
                    self.rename_field(ui, Rect::new(c.x + 3.0, c.y + 76.0, c.w - 6.0, 24.0), true);
                    continue;
                }
                let st = TextStyle::new(12.0, if on && ui.inp.active { Color::WHITE } else { th.text }).line_height(1.25);
                let l = text::wrapped(&e.name, &st, c.w - 14.0, Align::Center, 1.0);
                let lines = l.runs.len().min(2);
                let w = l.runs.iter().take(2).map(|r| r.width).fold(0.0, f32::max).min(c.w - 12.0);
                let lr = Rect::new(c.cx() - w / 2.0 - 5.0, c.y + 76.0, w + 10.0, lines as f32 * 15.0 + 4.0);
                if on {
                    ui.cv.fill(lr, 4.5, if ui.inp.active { th.accent } else { th.select_dim });
                }
                ui.clip(Rect::new(c.x, lr.y, c.w, lr.h), |ui| {
                    ui.cv.paragraph(Rect::new(c.x + 7.0, lr.y + 2.0, c.w - 14.0, 40.0), &e.name, &st, Align::Center);
                });
                if self.click(ui, sienna_kit::ui::hash_id(("i", &e.path)), hot, ic, n, order) {
                    return;
                }
            }
        });
    }

    fn list_view(&mut self, ui: &mut Ui, a: Rect, order: &[usize]) {
        let th = ui.th;
        let head = Rect::new(a.x, a.y, a.w, 26.0);
        let cols = [(a.w * 0.46, "Name", 0), (a.w * 0.22, "Date Modified", 1), (a.w * 0.13, "Size", 2), (a.w * 0.19, "Kind", 3)];
        let mut x = a.x;
        for (w, n, i) in cols {
            let r = Rect::new(x, head.y, w, 26.0);
            let cur = self.sort as usize == i;
            ui.label(r.inset_xy(12.0, 0.0), n, &TextStyle::new(11.5, if cur { th.text } else { th.text2 }).medium(), Align::Left);
            if cur {
                ui.cv.symbol(if self.desc { "chevron-down" } else { "chevron-up" }, Rect::new(r.right() - 20.0, r.cy() - 5.0, 10.0, 10.0), th.text2, 1.6);
            }
            if ui.interact(sienna_kit::ui::hash_id(("h", i)), r).clicked {
                self.act(&format!("sort:{i}"), ui);
            }
            x += w;
        }
        ui.hline(a.x, head.bottom(), a.w);
        let body = Rect::new(a.x, head.bottom() + 1.0, a.w, a.h - 27.0);
        let rh = 26.0;
        self.keys(ui, order, 1, |ui, n| ui.scroll_into_view("list", body.h, n as f32 * rh, rh));
        let mut stop = false;
        ui.rows(body, "list", order.len(), rh, |ui, n, r| {
            if stop {
                return;
            }
            let e = self.items[order[n]].clone();
            let on = self.sel.contains(&e.path);
            let r = r.inset_xy(6.0, 0.0);
            if on {
                ui.cv.fill(r, 5.0, if ui.inp.active { th.accent } else { th.select_dim });
            } else if n % 2 == 1 {
                ui.cv.fill(r, 5.0, th.content_alt);
            }
            let lit = on && ui.inp.active;
            let (c, c2) = if lit { (Color::WHITE, Color::white(0.85)) } else { (th.text, th.text2) };
            let s = ui.cv.scale;
            ui.cv.image(&icons::icon(&e.icon, (20.0 * s) as u32), Rect::new(r.x + 6.0, r.cy() - 10.0, 20.0, 20.0), 0.0, 1.0);
            if self.rename.as_ref().is_some_and(|q| q.0 == e.path) {
                self.rename_field(ui, Rect::new(r.x + 30.0, r.y + 1.0, cols[0].0 - 44.0, 24.0), false);
                return;
            }
            ui.label(Rect::new(r.x + 34.0, r.y, cols[0].0 - 46.0, rh), &e.name, &TextStyle::new(13.0, c), Align::Left);
            let at: chrono::DateTime<chrono::Local> = e.at.into();
            let mut x = cols[0].0 + 6.0;
            ui.label(Rect::new(x, r.y, cols[1].0 - 16.0, rh), &at.format("%-d %b %Y, %H:%M").to_string(), &TextStyle::new(12.0, c2), Align::Left);
            x += cols[1].0;
            ui.label(Rect::new(x, r.y, cols[2].0 - 16.0, rh), &if e.dir { "—".into() } else { fs::human_size(e.size) }, &TextStyle::new(12.0, c2), Align::Left);
            x += cols[2].0;
            ui.label(Rect::new(x, r.y, cols[3].0 - 24.0, rh), &kind(&e), &TextStyle::new(12.0, c2), Align::Left);
            let ic = Rect::new(r.x + 6.0, r.cy() - 10.0, 20.0, 20.0);
            stop = self.click(ui, sienna_kit::ui::hash_id(("l", &e.path)), r, ic, n, order);
        });
    }

    fn rename_field(&mut self, ui: &mut Ui, r: Rect, center: bool) {
        let th = ui.th;
        let Some((_, n)) = &mut self.rename else { return };
        ui.cv.fill(r, 4.5, th.field);
        ui.cv.fill(r, 4.5, th.content);
        ui.cv.stroke(r, 4.5, 2.0, th.accent);
        let q = ui.field_core(r.inset_xy(5.0, 0.0), "rename", n, "", false, center, 12.5);
        if q.cancelled {
            self.rename = None;
            ui.key_sym(Sym::Escape);
        } else if q.submitted || !q.focused {
            self.finish_rename();
        }
    }

    /// Arrow keys, Enter, Delete and typing a name.
    fn keys(&mut self, ui: &mut Ui, order: &[usize], cols: usize, show: impl Fn(&mut Ui, usize)) {
        if self.rename.is_some() || ui.mem.focus.is_some() || order.is_empty() {
            return;
        }
        let cur = self.last.filter(|l| *l < order.len());
        for (s, d) in [(Sym::Right, 1i32), (Sym::Left, -1), (Sym::Down, cols as i32), (Sym::Up, -(cols as i32))] {
            if cols == 1 && matches!(s, Sym::Left | Sym::Right) {
                continue;
            }
            if let Some(k) = ui.key(|k| k.sym == s && !k.mods.ctrl && !k.mods.alt) {
                let n = cur.map_or(0, |c| (c as i32 + d).clamp(0, order.len() as i32 - 1) as usize);
                if !k.mods.shift {
                    self.sel.clear();
                }
                self.sel.insert(self.items[order[n]].path.clone());
                self.last = Some(n);
                if self.preview.is_some() {
                    self.preview = Some(self.items[order[n]].path.clone());
                }
                show(ui, n);
            }
        }
        if ui.key_sym(Sym::Enter) {
            for p in self.picked() {
                self.open(&p);
            }
            return;
        }
        if ui.key_sym(Sym::Backspace) {
            self.act("up", ui);
            return;
        }
        if ui.key(|k| k.sym == Sym::Char(' ') && !k.mods.ctrl).is_some() {
            self.act("look", ui);
        }
        while let Some(k) = ui.key(|k| matches!(k.sym, Sym::Char(c) if !c.is_whitespace()) && !k.mods.ctrl && !k.mods.alt && !k.mods.logo) {
            let now = ui.inp.time;
            if now - self.typed.1 > 0.8 {
                self.typed.0.clear();
            }
            self.typed.0 += &k.text.unwrap_or_default().to_lowercase();
            self.typed.1 = now;
            if let Some(n) = order.iter().position(|i| self.items[*i].name.to_lowercase().starts_with(&self.typed.0)) {
                self.sel = HashSet::from([self.items[order[n]].path.clone()]);
                self.last = Some(n);
                show(ui, n);
            }
        }
    }

    fn quick_look(&mut self, ui: &mut Ui, b: Rect) {
        let Some(p) = self.preview.clone() else { return };
        let th = ui.th;
        if ui.key_sym(Sym::Escape) || ui.key(|k| k.sym == Sym::Char(' ')).is_some() || ui.key_sym(Sym::Enter) {
            self.preview = None;
            return;
        }
        ui.cv.rect(b, Color::black(0.35));
        let r = b.inset_xy((b.w * 0.12).max(20.0), 40.0);
        sys::sheet(ui, r);
        ui.label(Rect::new(r.x + 50.0, r.y, r.w - 100.0, 40.0), &p.file_name().unwrap_or_default().to_string_lossy(), &TextStyle::new(13.5, th.text).semibold(), Align::Center);
        if ui.icon_button(Rect::new(r.x + 8.0, r.y + 7.0, 28.0, 26.0), "xmark") {
            self.preview = None;
        }
        if ui.button(Rect::new(r.right() - 74.0, r.y + 8.0, 64.0, 25.0), "Open") {
            self.preview = None;
            self.open(&p);
        }
        let body = Rect::new(r.x + 12.0, r.y + 42.0, r.w - 24.0, r.h - 54.0);
        let icon = icons::for_file(&p, p.is_dir());
        if icon == "file-image" {
            let key = p.join("@big");
            let img = match self.thumbs.get(&key) {
                Some(i) => i.clone(),
                None => {
                    let i = Image::load(&p).map(|i| {
                        let k = (1400.0 / i.w.max(i.h) as f32).min(1.0);
                        Rc::new(i.resized(((i.w as f32 * k) as usize).max(1), ((i.h as f32 * k) as usize).max(1)))
                    });
                    self.thumbs.insert(key, i.clone());
                    i
                }
            };
            if let Some(i) = img {
                let k = (body.w / i.w as f32).min(body.h / i.h as f32).min(2.0);
                ui.cv.image(&i, body.centered(i.w as f32 * k, i.h as f32 * k), 4.0, 1.0);
                return;
            }
        }
        if !p.is_dir() && sienna_kit::apps::looks_like_text(&p) {
            let t = std::fs::read(&p).map(|b| String::from_utf8_lossy(&b[..b.len().min(24_000)]).into_owned()).unwrap_or_default();
            ui.cv.fill(body, 6.0, th.content);
            let st = TextStyle::new(12.5, th.text).mono().line_height(1.4);
            let h = text::wrapped(&t, &st, body.w - 28.0, Align::Left, 1.0).height + 20.0;
            ui.scroll(body, "look", h, |ui, v| {
                ui.cv.paragraph(Rect::new(14.0, 10.0, v.w - 28.0, h), &t, &st, Align::Left);
            });
            return;
        }
        let s = ui.cv.scale;
        ui.cv.image(&icons::icon(&icon, (160.0 * s) as u32), Rect::new(body.cx() - 80.0, body.cy() - 110.0, 160.0, 160.0), 0.0, 1.0);
        let m = std::fs::metadata(&p).ok();
        let e = Entry { path: p.clone(), name: String::new(), dir: p.is_dir(), size: 0, at: SystemTime::now(), icon };
        ui.label(Rect::new(body.x, body.cy() + 60.0, body.w, 24.0), &format!("{} — {}", kind(&e), m.map(|m| fs::human_size(m.len())).unwrap_or_default()), &TextStyle::new(14.0, th.text2), Align::Center);
    }

    fn info_sheet(&mut self, ui: &mut Ui, b: Rect) {
        let Some(p) = self.info.clone() else { return };
        let th = ui.th;
        ui.cv.rect(b, Color::black(0.22));
        let r = b.centered(380.0, 330.0);
        sys::sheet(ui, r);
        let m = std::fs::metadata(&p).ok();
        let icon = icons::for_file(&p, p.is_dir());
        let s = ui.cv.scale;
        ui.cv.image(&icons::icon(&icon, (64.0 * s) as u32), Rect::new(r.cx() - 32.0, r.y + 18.0, 64.0, 64.0), 0.0, 1.0);
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into());
        ui.label(Rect::new(r.x + 20.0, r.y + 86.0, r.w - 40.0, 24.0), &name, &TextStyle::new(15.0, th.text).semibold(), Align::Center);
        let when = |t: std::io::Result<SystemTime>| t.map(|t| chrono::DateTime::<chrono::Local>::from(t).format("%-d %B %Y, %H:%M").to_string()).unwrap_or_else(|_| "Unknown".into());
        let e = Entry { path: p.clone(), name: String::new(), dir: p.is_dir(), size: 0, at: SystemTime::now(), icon };
        let mut rows = vec![("Kind", kind(&e))];
        if let Some(m) = &m {
            use std::os::unix::fs::PermissionsExt;
            if m.is_dir() {
                rows.push(("Contains", match std::fs::read_dir(&p).map(|d| d.count()).unwrap_or(0) {
                    1 => "1 item".into(),
                    n => format!("{n} items"),
                }));
            } else {
                rows.push(("Size", fs::human_size(m.len())));
            }
            rows.push(("Changed", when(m.modified())));
            rows.push(("Made", when(m.created())));
            rows.push(("Access", if m.permissions().mode() & 0o200 == 0 { "Read only".into() } else { "Read and write".into() }));
        }
        rows.push(("Where", p.parent().map(|p| p.display().to_string()).unwrap_or_default()));
        let mut y = r.y + 120.0;
        for (k, v) in rows {
            ui.label(Rect::new(r.x + 16.0, y, 90.0, 22.0), k, &TextStyle::new(12.5, th.text2), Align::Right);
            ui.label(Rect::new(r.x + 118.0, y, r.w - 138.0, 22.0), &v, &TextStyle::new(12.5, th.text), Align::Left);
            y += 24.0;
        }
        if ui.primary(Rect::new(r.cx() - 45.0, r.bottom() - 42.0, 90.0, 28.0), "Done") || ui.key_sym(Sym::Escape) || ui.key_sym(Sym::Enter) {
            self.info = None;
        }
    }
}

/// The part of an item in the icon view that reacts, in the list's own space.
fn icon_spot(n: usize, cols: usize, cw: f32, ch: f32) -> Rect {
    let c = Rect::new(6.0 + (n % cols) as f32 * cw, 8.0 + (n / cols) as f32 * ch, cw, ch);
    Rect::new(c.cx() - 46.0, c.y + 2.0, 92.0, ch - 8.0)
}

/// "file 2" before "file 10".
fn natural(a: &str, b: &str) -> std::cmp::Ordering {
    let split = |s: &str| -> Vec<(String, u64)> {
        let mut v = vec![];
        let (mut t, mut n) = (String::new(), String::new());
        for c in s.to_lowercase().chars() {
            if c.is_ascii_digit() {
                n.push(c);
            } else {
                if !n.is_empty() {
                    v.push((std::mem::take(&mut t), n.parse().unwrap_or(u64::MAX)));
                    n.clear();
                }
                t.push(c);
            }
        }
        v.push((t, if n.is_empty() { 0 } else { n.parse().unwrap_or(u64::MAX) }));
        v
    };
    split(a).cmp(&split(b))
}

/// Other disks and USB sticks.
fn disks() -> Vec<(String, PathBuf)> {
    std::fs::read_to_string("/proc/mounts")
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split(' ').nth(1))
        .filter(|m| m.starts_with("/run/media/") || m.starts_with("/media/") || m.starts_with("/mnt/") && m.len() > 6)
        .map(|m| {
            let p = PathBuf::from(m.replace("\\040", " "));
            (p.file_name().unwrap_or_default().to_string_lossy().into_owned(), p)
        })
        .collect()
}

impl client::App for Files {
    fn drops(&self) -> client::Drops {
        client::Drops::Own
    }
    fn frost(&self, _: f32, h: f32) -> Option<Rect> {
        Some(Rect::new(0.0, 0.0, SIDE, h))
    }
    fn menus(&self) -> Vec<Menu> {
        let (any, one) = (!self.sel.is_empty(), self.sel.len() == 1);
        vec![
            Menu::new(
                "File",
                vec![
                    M::key("window", "New Window", "Ctrl+N"),
                    M::key("folder", "New Folder", "Ctrl+Shift+N"),
                    M::new("file", "New Text File"),
                    M::sep(),
                    M::new("open", "Open").enable(any),
                    M::key("look", "Quick Look", "Ctrl+Y").enable(one),
                    M::key("info", "Get Info", "Ctrl+I"),
                    M::key("rename", "Rename", "F2").enable(one),
                    M::new("compress", "Compress").enable(any),
                    M::sep(),
                    if self.bin() { M::new("putback", "Put Back").enable(any) } else { M::key("trash", "Move to Bin", "Delete").enable(any) },
                    M::new("empty", "Empty Bin…"),
                ],
            ),
            Menu::new("Edit", vec![M::key("copy", "Copy", "Ctrl+C").enable(any), M::key("cut", "Cut", "Ctrl+X").enable(any), M::key("paste", "Paste", "Ctrl+V"), M::sep(), M::key("all", "Select All", "Ctrl+A")]),
            Menu::new(
                "View",
                vec![
                    M::key("icons", "As Icons", "Ctrl+1").check(self.view == 0),
                    M::key("list", "As List", "Ctrl+2").check(self.view == 1),
                    M::sep(),
                    M::sub("Sort By", vec![M::new("sort:0", "Name").check(self.sort == Sort::Name), M::new("sort:1", "Date").check(self.sort == Sort::Date), M::new("sort:2", "Size").check(self.sort == Sort::Size), M::new("sort:3", "Kind").check(self.sort == Sort::Kind)]),
                    M::key("hidden", "Show Hidden Files", "Ctrl+H").check(self.hidden),
                ],
            ),
            Menu::new(
                "Go",
                vec![
                    M::key("back", "Back", "Alt+Left").enable(!self.back.is_empty()),
                    M::key("forward", "Forward", "Alt+Right").enable(!self.fwd.is_empty()),
                    M::key("up", "Enclosing Folder", "Alt+Up"),
                    M::sep(),
                    M::new("go:", "Home"),
                    M::new("go:Desktop", "Desktop"),
                    M::new("go:Documents", "Documents"),
                    M::new("go:Downloads", "Downloads"),
                ],
            ),
        ]
    }

    fn ui(&mut self, ui: &mut Ui) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Thumb(p, i) => {
                    self.thumbs.insert(p, i.map(Rc::new));
                }
                Msg::Done(r) => {
                    self.busy -= 1;
                    if let Err(e) = r {
                        self.error = Some(e);
                    }
                    self.load();
                }
            }
        }
        let typing = self.rename.is_some() || ui.mem.focus.is_some();
        for a in ui.take_menu() {
            // While typing a name, these keys edit the text instead.
            if typing && matches!(a.as_str(), "copy" | "cut" | "paste" | "all" | "trash") {
                let c = match a.as_str() {
                    "copy" => 'c',
                    "cut" => 'x',
                    "paste" => 'v',
                    "all" => 'a',
                    _ => {
                        ui.inp.keys.push(sienna_kit::Key { sym: Sym::Delete, text: None, mods: Default::default() });
                        continue;
                    }
                };
                ui.inp.keys.push(sienna_kit::Key { sym: Sym::Char(c), text: None, mods: sienna_kit::Mods { ctrl: true, ..Default::default() } });
                continue;
            }
            self.act(&a, ui);
        }
        if let Some(c) = ui.menu_choice(sienna_kit::ui::hash_id("ctx")) {
            self.act(&c, ui);
        }
        self.aim = None;
        // Notice changes made by other programs.
        if !ui.inp.carrying.is_empty() {
            self.hurry = ui.inp.time + 1.5;
        }
        let soon = ui.inp.time < self.hurry;
        if soon {
            ui.repaint_in(0.15);
        }
        if ui.inp.time - self.checked > if soon { 0.12 } else { 0.9 } {
            self.checked = ui.inp.time;
            let m = std::fs::metadata(&self.dir).and_then(|m| m.modified()).ok();
            if m != self.seen && self.rename.is_none() {
                self.load();
            }
        }
        ui.repaint_in(1.0);

        let b = ui.bounds();
        let th = ui.th;
        let title = if self.bin() { "Bin".to_string() } else if self.dir == fs::home() { "Home".into() } else { self.dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Sienna".into()) };
        if title != self.title {
            self.title = title.clone();
            ui.cmd(Cmd::Title(title.clone()));
        }
        let blocked = self.confirm.is_some() || self.error.is_some() || self.preview.is_some() || self.info.is_some();
        let order = self.shown();
        // Quick Look keeps the arrow keys working underneath.
        if self.preview.is_some() && self.info.is_none() && self.confirm.is_none() {
            let cols = if self.view == 0 { (((b.w - SIDE - 12.0) / 112.0) as usize).max(1) } else { 1 };
            let keep: Vec<_> = ui.inp.keys.iter().filter(|k| matches!(k.sym, Sym::Left | Sym::Right | Sym::Up | Sym::Down)).cloned().collect();
            if !keep.is_empty() {
                self.keys(ui, &order, cols, |_, _| {});
            }
        }
        ui.enable(!blocked, |ui| {
            let main = Rect::new(SIDE, 0.0, b.w - SIDE, b.h);
            ui.cv.rect(main, th.content);
            let bar = Rect::new(SIDE, 0.0, main.w, BAR);
            sys::toolbar(ui, bar);
            if ui.icon_toggle(Rect::new(SIDE + 10.0, 12.0, 28.0, 28.0), "chevron-left", false, !self.back.is_empty()) {
                self.act("back", ui);
            }
            if ui.icon_toggle(Rect::new(SIDE + 40.0, 12.0, 28.0, 28.0), "chevron-right", false, !self.fwd.is_empty()) {
                self.act("forward", ui);
            }
            let sw = (main.w * 0.24).clamp(110.0, 210.0);
            ui.label(Rect::new(SIDE + 80.0, 0.0, main.w - sw - 290.0, BAR), &title, &TextStyle::new(15.0, th.text).semibold(), Align::Left);
            let mut x = b.w - sw - 14.0;
            let q = ui.search(Rect::new(x, 12.0, sw, 28.0), "q", &mut self.q, "Search");
            if q.changed {
                self.last = None;
            }
            if q.cancelled || q.submitted {
                ui.unfocus();
            }
            if self.bin() {
                x -= 82.0;
                if ui.button_look(Rect::new(x, 13.0, 72.0, 26.0), "Empty", Look::Normal, !self.items.is_empty()) {
                    self.confirm = Some(Confirm::EmptyBin);
                }
            } else {
                x -= 40.0;
                if ui.icon_button(Rect::new(x, 12.0, 30.0, 28.0), "folder-plus") {
                    self.new_folder(ui);
                }
            }
            x -= 88.0;
            ui.segmented(Rect::new(x, 12.0, 78.0, 28.0), "view", &["@grid", "@list"], &mut self.view);
            ui.drag_area(bar);

            let foot = Rect::new(SIDE, b.h - 26.0, main.w, 26.0);
            let a = Rect::new(SIDE + 1.0, BAR, main.w - 1.0, b.h - BAR - 26.0);
            if self.view == 0 {
                self.icon_view(ui, a, &order);
            } else {
                self.list_view(ui, a, &order);
            }
            if order.is_empty() {
                let t = if !self.q.is_empty() { "Nothing here matches" } else if self.bin() { "The Bin is empty" } else { "This folder is empty" };
                ui.label(a, t, &TextStyle::new(17.0, th.text3), Align::Center);
            }
            // Clicking empty space clears the selection; dragging from there
            // draws a box that selects what's in it.
            let resp = ui.interact(sienna_kit::ui::hash_id("blank"), a);
            let m = ui.mouse();
            let body = if self.view == 0 { a } else { Rect::new(a.x, a.y + 27.0, a.w, a.h - 27.0) };
            let key = if self.view == 0 { "grid" } else { "list" };
            let at = (m.0 - body.x, m.1 - body.y + ui.scroll_pos(key));
            if resp.pressed {
                if !ui.inp.mods.ctrl && !ui.inp.mods.shift {
                    self.sel.clear();
                }
                self.last = None;
                self.band = Some((at, self.sel.clone()));
            }
            if !resp.held {
                self.band = None;
            } else if let Some((from, before)) = &self.band {
                let q = Rect::new(from.0.min(at.0), from.1.min(at.1), (from.0 - at.0).abs(), (from.1 - at.1).abs());
                if q.w.max(q.h) > 3.0 {
                    let cols = (((a.w - 12.0) / 112.0) as usize).max(1);
                    let cw = (a.w - 12.0) / cols as f32;
                    let spot = |n: usize| if self.view == 0 { icon_spot(n, cols, cw, 116.0) } else { Rect::new(6.0, n as f32 * 26.0, a.w - 12.0, 26.0) };
                    let inside = |n: usize| {
                        let i = spot(n).intersect(&q);
                        i.w > 0.0 && i.h > 0.0
                    };
                    self.sel = (0..order.len()).map(|n| (n, &self.items[order[n]].path)).filter(|(n, p)| inside(*n) != before.contains(*p)).map(|x| x.1.clone()).collect();
                    let y = body.y - ui.scroll_pos(key);
                    ui.clip(body, |ui| {
                        let r = q.offset(body.x, y);
                        ui.cv.fill(r, 3.0, th.accent.alpha(0.14));
                        ui.cv.stroke(r, 3.0, 1.0, th.accent.alpha(0.75));
                    });
                    ui.scroll_edges(key, body);
                }
            }
            if ui.inp.dragging {
                ui.scroll_edges(key, body);
            }
            if resp.right {
                self.sel.clear();
                let can = clip_file().exists();
                let v = if self.bin() {
                    vec![M::new("empty", "Empty Bin…").enable(!self.items.is_empty())]
                } else {
                    vec![M::new("folder", "New Folder"), M::new("file", "New Text File"), M::sep(), M::new("paste", "Paste").enable(can), M::sep(), M::new("terminal", "Open Terminal Here"), M::new("info", "Get Info"), M::new("hidden", "Show Hidden Files").check(self.hidden)]
                };
                ui.context_menu(sienna_kit::ui::hash_id("ctx"), v);
            }

            // Path along the bottom; each part is a link.
            ui.cv.rect(foot, th.toolbar);
            ui.hline(foot.x, foot.y, foot.w);
            let n = order.len();
            let right = if self.busy > 0 { "Working…".to_string() } else if self.sel.is_empty() { format!("{n} item{}", if n == 1 { "" } else { "s" }) } else { format!("{} of {n} selected", self.sel.len()) };
            let right = match rustix::fs::statvfs(&self.dir) {
                Ok(s) if self.busy == 0 => format!("{right}, {} free", fs::human_size(s.f_bavail * s.f_frsize)),
                _ => right,
            };
            ui.label(foot.inset_xy(12.0, 0.0), &right, &TextStyle::new(11.5, th.text2), Align::Right);
            if !self.bin() {
                let mut parts: Vec<PathBuf> = self.dir.ancestors().map(Path::to_path_buf).collect();
                parts.reverse();
                let (mut x, mut to) = (foot.x + 12.0, None);
                for (i, p) in parts.iter().enumerate() {
                    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Sienna".into());
                    let st = TextStyle::new(11.5, th.text2);
                    let w = text::width(&name, &st);
                    if x + w > foot.right() - 190.0 {
                        break;
                    }
                    let r = Rect::new(x, foot.y, w, foot.h);
                    let resp = ui.interact(sienna_kit::ui::hash_id(("path", i)), r);
                    ui.label(Rect::new(x, foot.y, w + 4.0, foot.h), &name, &st.color(if resp.hovered { th.accent } else { th.text2 }), Align::Left);
                    if resp.clicked {
                        to = Some(p.clone());
                    }
                    if *p != self.dir && *p != Path::new("/") {
                        self.landing(ui, r.inset_xy(-4.0, 2.0), p);
                    }
                    x += w + 4.0;
                    if i + 1 < parts.len() {
                        ui.cv.symbol("chevron-right", Rect::new(x, foot.cy() - 5.0, 10.0, 10.0), th.text3, 1.6);
                        x += 13.0;
                    }
                }
                if let Some(p) = to {
                    self.go(p);
                }
            }
            self.sidebar(ui, Rect::new(0.0, 0.0, SIDE, b.h));
            self.dropping(ui, a);
        });
        ui.inp.dropped.clear();
        self.quick_look(ui, b);
        self.info_sheet(ui, b);
        if let Some(c) = self.confirm.clone() {
            let (t, d, y) = match &c {
                Confirm::EmptyBin => ("Empty the Bin?".to_string(), "Everything in it will be deleted for good. You can't undo this.", "Empty Bin"),
                Confirm::Delete(v) => (if v.len() == 1 { format!("Delete \"{}\"?", v[0].file_name().unwrap_or_default().to_string_lossy()) } else { format!("Delete {} items?", v.len()) }, "They'll be gone for good. You can't undo this.", "Delete"),
            };
            if let Some(yes) = sys::ask(ui, &t, d, y, true) {
                self.confirm = None;
                if yes {
                    let r = match c {
                        Confirm::EmptyBin => fs::empty_trash(),
                        Confirm::Delete(v) => v.iter().try_for_each(|p| {
                            let n = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
                            let r = if p.is_dir() && !p.is_symlink() { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) };
                            let _ = std::fs::remove_file(fs::trash_dir().join("info").join(format!("{n}.trashinfo")));
                            r.map_err(|e| e.to_string())
                        }),
                    };
                    self.error = r.err();
                    self.load();
                }
            }
        }
        if let Some(e) = self.error.clone() {
            ui.cv.rect(b, Color::black(0.22));
            let st = TextStyle::new(13.0, th.text);
            let h = text::wrapped(&e, &st, 336.0, Align::Center, 1.0).height;
            let r = b.centered(380.0, h + 82.0);
            sys::sheet(ui, r);
            ui.cv.paragraph(Rect::new(r.x + 22.0, r.y + 20.0, 336.0, h), &e, &st, Align::Center);
            if ui.primary(Rect::new(r.cx() - 45.0, r.bottom() - 42.0, 90.0, 28.0), "OK") || ui.key_sym(Sym::Enter) || ui.key_sym(Sym::Escape) {
                self.error = None;
            }
        }
    }
}

pub fn run(args: Vec<String>) -> Res {
    let dir = match args.first().map(|s| s.as_str()) {
        Some("trash:") => {
            let d = fs::trash_dir().join("files");
            let _ = std::fs::create_dir_all(&d);
            d
        }
        Some(p) if Path::new(p).is_dir() => PathBuf::from(p),
        _ => fs::home(),
    };
    let mut o = client::WindowOptions::new("sienna-files", "Files", 880, 560);
    o.min = (620, 360);
    o.lights = (20, 23);
    client::run(o, |waker| {
        let (tx, rx) = channel();
        let mut f = Files {
            dir,
            back: vec![],
            fwd: vec![],
            items: vec![],
            sel: HashSet::new(),
            last: None,
            view: 0,
            q: String::new(),
            hidden: false,
            sort: Sort::Name,
            desc: false,
            rename: None,
            confirm: None,
            preview: None,
            info: None,
            error: None,
            thumbs: HashMap::new(),
            tx,
            rx,
            waker,
            seen: None,
            checked: 0.0,
            hurry: 0.0,
            busy: 0,
            title: String::new(),
            disks: vec![],
            typed: (String::new(), 0.0),
            aim: None,
            aimed: (None, 0.0),
            band: None,
        };
        f.load();
        f
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn numbers_sort_like_people_expect() {
        let mut v = vec!["file 10", "File 2", "file 1", "alpha", "file"];
        v.sort_by(|a, b| super::natural(a, b));
        assert_eq!(v, ["alpha", "file", "file 1", "File 2", "file 10"]);
    }
}
