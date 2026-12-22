//! App Store: finds, installs and removes apps from the Arch Linux collection.

use crate::remove::{self, From};
use crate::{sys, Res};
use serde_json::json;
use sienna_kit::{apps, client, icons, Align, Color, Look, Paint, Rect, Settings, Sym, TextStyle, Ui};
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{channel, Receiver, Sender};

struct Item {
    pkg: &'static str,
    name: &'static str,
    what: &'static str,
    cat: usize,
    col: u32,
}
const fn i(pkg: &'static str, name: &'static str, what: &'static str, cat: usize, col: u32) -> Item {
    Item { pkg, name, what, cat, col }
}
const CATS: [(&str, &str); 8] = [("Discover", "star"), ("Internet", "globe"), ("Create", "brush"), ("Work", "doc-text"), ("Play", "gamepad"), ("Music & Video", "note"), ("Develop", "terminal"), ("Installed", "apps")];
/// The page with what's on this computer, to delete things from.
const INSTALLED: usize = 7;
const ITEMS: &[Item] = &[
    i("firefox", "Firefox", "Full web browser, for sites the built-in one can't show", 1, 0xff7139),
    i("microsoft-edge-stable", "Microsoft Edge", "Sign in to bring your passwords and tabs", 1, 0x0c7bd0),
    i("discord", "Discord", "Voice, video and text chat", 1, 0x5865f2),
    i("chromium", "Chromium", "The open-source base of Google Chrome", 1, 0x4285f4),
    i("telegram-desktop", "Telegram", "Fast messages that sync everywhere", 1, 0x2aabee),
    i("signal-desktop", "Signal", "Private messages and calls", 1, 0x3a76f0),
    i("thunderbird", "Thunderbird", "Email, calendar and contacts", 1, 0x1f6fd6),
    i("qbittorrent", "qBittorrent", "Downloads torrents", 1, 0x3b7dd8),
    i("filezilla", "FileZilla", "Moves files to and from servers", 1, 0xb5241c),
    i("gimp", "GIMP", "Edits photos in depth", 2, 0x8c7a5c),
    i("krita", "Krita", "Digital painting", 2, 0xd84fbf),
    i("inkscape", "Inkscape", "Vector drawing", 2, 0x3a3a3c),
    i("blender", "Blender", "3D modelling, animation and effects", 2, 0xf5792a),
    i("darktable", "darktable", "Develops raw photos", 2, 0x4a4a4f),
    i("kdenlive", "Kdenlive", "Edits video", 2, 0x3e7ab8),
    i("libreoffice-fresh", "LibreOffice", "Documents, spreadsheets and slides", 3, 0x18a303),
    i("obsidian", "Obsidian", "Linked notes in plain files", 3, 0x7c3aed),
    i("evince", "Document Viewer", "Reads PDF files", 3, 0xc0392b),
    i(CLAUDE, "Claude", "Builds, fixes and explains things with you", 3, 0xd97757),
    i("keepassxc", "KeePassXC", "Keeps passwords in a locked file", 3, 0x4c9a2a),
    i("qalculate-gtk", "Qalculate!", "A very capable calculator", 3, 0x3b6ea5),
    i("supertuxkart", "SuperTuxKart", "Kart racing with Tux and friends", 4, 0xe0a100),
    i("luanti", "Luanti", "Open block-building worlds", 4, 0x53a245),
    i("prismlauncher", "Prism Launcher", "Runs Minecraft: Java Edition", 4, 0x5fb35f),
    i("0ad", "0 A.D.", "Ancient-history strategy game", 4, 0x8c5a2b),
    i("retroarch", "RetroArch", "Plays classic console games", 4, 0x2c2c2e),
    i("lutris", "Lutris", "Installs and organises Windows games", 4, 0xff9900),
    i("steam", "Steam", "The Steam game store. Needs a graphics card.", 4, 0x1b2838),
    i("gnome-mines", "Mines", "Clear the field without hitting a mine", 4, 0x5e81ac),
    i("vlc", "VLC", "Plays almost any video or song", 5, 0xff8800),
    i("obs-studio", "OBS Studio", "Records and streams your screen", 5, 0x302e31),
    i("audacity", "Audacity", "Records and edits sound", 5, 0x1d4ed8),
    i("spotify-launcher", "Spotify", "Music streaming", 5, 0x1db954),
    i("strawberry", "Strawberry", "Organises a music collection", 5, 0xd6336c),
    i("code", "Code - OSS", "The open-source build of VS Code", 6, 0x2a7ad1),
    i("zed", "Zed", "A fast code editor written in Rust", 6, 0x084ccf),
    i("godot", "Godot", "Makes 2D and 3D games", 6, 0x478cbf),
    i("git", "Git", "Tracks changes to code", 6, 0xf05033),
    i("rustup", "Rust", "The language Sienna is written in", 6, 0xb7410e),
    i("nodejs", "Node.js", "Runs JavaScript outside the browser", 6, 0x539e43),
    i("python", "Python", "A friendly programming language", 6, 0x3776ab),
    i("neovim", "Neovim", "Text editing in the terminal", 6, 0x57a143),
];

/// Comes from claude.ai, not from Arch. Its icon downloads it when needed.
const CLAUDE: &str = "claude";

/// Some apps come without parts most people expect them to have.
fn extras(pkg: &str) -> &'static [&'static str] {
    match pkg {
        "vlc" => &["vlc-plugins-all"],
        "retroarch" => &["retroarch-assets-ozone", "retroarch-assets-glui", "libretro-core-info", "libretro-snes9x", "libretro-nestopia", "libretro-mgba", "libretro-genesis-plus-gx", "libretro-mupen64plus-next", "libretro-beetle-psx-hw"],
        "kdenlive" => &["frei0r-plugins"],
        "libreoffice-fresh" => &["hunspell-en_gb", "hunspell-en_us", "hunspell-es_es"],
        _ => &[],
    }
}
/// What to ask for when installing an app.
fn wanted(pkg: &str) -> Vec<&str> {
    std::iter::once(pkg).chain(extras(pkg).iter().copied()).collect()
}

#[derive(Clone)]
struct Found {
    pkg: String,
    ver: String,
    what: String,
}

enum Msg {
    Found(String, Vec<Found>),
    Line(String, String),
    Done(String, bool, Result<(), String>),
    Installed(HashSet<String>),
    Mine(Vec<Mine>),
}

/// An app on this computer.
struct Mine {
    app: apps::AppInfo,
    from: From,
    size: u64,
}

/// Everything in Launchpad, with where it's from and how big it is. Takes a moment.
fn mine() -> Vec<Mine> {
    let (all, owners, pkgs) = (apps::all(), remove::owners(), remove::packages());
    let home = sienna_kit::files::home();
    let mut v: Vec<Mine> = all
        .iter()
        .map(|a| {
            let from = remove::origin(a, &owners, &all);
            let size = match &from {
                From::Store { pkg, .. } => pkgs.iter().find(|p| p.0 == *pkg).map_or(0, |p| remove::package_size(&p.1)),
                From::Windows { dir: Some(d), .. } => remove::size_of(d),
                From::Claude => remove::size_of(&home.join(".local/share/claude")),
                _ => 0,
            };
            Mine { app: a.clone(), from, size }
        })
        .collect();
    // What you added comes first.
    v.sort_by_key(|m| (m.from == From::Sienna, m.app.name.to_lowercase()));
    v
}

/// Changes whenever an app is added, deleted, hidden or shown.
fn signature() -> Vec<Option<std::time::SystemTime>> {
    let menu = sienna_kit::files::home().join(".local/share/applications");
    let at = [menu.clone(), menu.join("wine/Programs"), "/usr/share/applications".into(), "/var/lib/pacman/local".into(), Settings::path()];
    at.iter().map(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok()).collect()
}

struct Store {
    cat: usize,
    q: String,
    sent: String,
    found: Vec<Found>,
    have: HashSet<String>,
    busy: HashMap<String, String>,
    queue: Vec<(String, bool)>,
    err: Option<(String, String)>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    waker: client::Waker,
    list: Vec<apps::AppInfo>,
    /// Which app each installed package brings, looked up once.
    known: HashMap<String, Option<apps::AppInfo>>,
    mine: Option<Vec<Mine>>,
    seen: Vec<Option<std::time::SystemTime>>,
    looked: f64,
    hidden: Vec<String>,
    /// Opened with a file for another kind of Linux.
    instead: bool,
}
const SIDE: f32 = 196.0;

impl Store {
    fn bg(&self, f: impl FnOnce(&dyn Fn(Msg)) + Send + 'static) {
        let (tx, w) = (self.tx.clone(), self.waker.clone());
        std::thread::spawn(move || {
            f(&|m| {
                let _ = tx.send(m);
                w.wake();
            })
        });
    }
    fn refresh(&self) {
        self.bg(|send| send(Msg::Installed(sys::output("pacman", &["-Qq"]).unwrap_or_default().lines().map(String::from).collect())));
        self.bg(|send| send(Msg::Mine(mine())));
    }
    /// Notices what other windows changed, such as the one that deletes apps.
    fn watch(&mut self, now: f64) {
        if now - self.looked < 1.0 {
            return;
        }
        self.looked = now;
        let s = signature();
        if s != self.seen {
            self.seen = s;
            self.hidden = Settings::load().hidden_apps;
            self.list = apps::all();
            self.known.clear();
            self.refresh();
        }
    }
    fn start(&mut self, pkg: &str, install: bool) {
        self.err = None;
        self.busy.insert(pkg.into(), "Waiting…".into());
        self.queue.push((pkg.into(), install));
        self.pump();
    }
    /// One at a time: the package database can't be changed twice at once.
    fn pump(&mut self) {
        if self.busy.values().any(|v| v != "Waiting…") {
            return;
        }
        let Some((pkg, install)) = (!self.queue.is_empty()).then(|| self.queue.remove(0)) else { return };
        self.busy.insert(pkg.clone(), "Starting…".into());
        self.bg(move |send| {
            let req = if install { json!({"op": "install", "pkgs": wanted(&pkg)}) } else { json!({"op": "remove", "pkgs": [pkg]}) };
            let r = sys::helper(req, |l| send(Msg::Line(pkg.clone(), l.to_string())));
            send(Msg::Done(pkg, install, r));
        });
    }
    fn button(&mut self, ui: &mut Ui, r: Rect, pkg: &str) {
        let th = ui.th;
        if let Some(s) = self.busy.get(pkg) {
            ui.spinner(Rect::new(r.right() - 24.0, r.cy() - 10.0, 20.0, 20.0));
            ui.label(Rect::new(r.x - 150.0, r.y, r.w + 116.0, r.h), s, &TextStyle::new(11.5, th.text2), Align::Right);
            return;
        }
        let have = if pkg == CLAUDE { !self.hidden.iter().any(|h| h == CLAUDE) && have_claude() } else { self.have.contains(pkg) };
        let app = have.then(|| self.app_for(pkg)).flatten();
        let (t, c) = if app.is_some() { ("Open", th.text) } else if have { ("Installed", th.text2) } else { ("Get", th.accent) };
        let resp = ui.interact(sienna_kit::ui::hash_id(("get", pkg)), r);
        let fill = if th.dark { Color::white(0.13) } else { Color::black(0.065) };
        ui.cv.fill(r, r.h / 2.0, if resp.held { fill.fade(1.8) } else { fill });
        ui.label(r, t, &TextStyle::new(13.0, c).bold(), Align::Center);
        if resp.clicked {
            match app {
                Some(a) => {
                    let _ = apps::launch(&a, &[]);
                }
                None if !have && pkg == CLAUDE => {
                    remove::hide_app(CLAUDE, false);
                    if let Some(a) = self.list.iter().find(|a| a.id == CLAUDE) {
                        let _ = apps::launch(a, &[]);
                    }
                }
                None if !have => self.start(pkg, true),
                _ => {}
            }
        }
        if resp.right && have {
            ui.context_menu(sienna_kit::ui::hash_id(("rm", pkg)), vec![sienna_kit::MenuItem::new("remove", "Delete…")]);
        }
        if ui.menu_choice(sienna_kit::ui::hash_id(("rm", pkg))).is_some() {
            match self.app_for(pkg) {
                Some(a) => delete(&a.id),
                None => self.start(pkg, false),
            }
        }
    }
    fn app_for(&mut self, pkg: &str) -> Option<apps::AppInfo> {
        if let Some(a) = self.known.get(pkg) {
            return a.clone();
        }
        let a = app_of(&self.list, pkg);
        self.known.insert(pkg.into(), a.clone());
        a
    }
}

fn delete(id: &str) {
    let _ = apps::spawn_str(&["sienna-apps", "delete", id]);
}
fn have_claude() -> bool {
    sienna_kit::files::home().join(".local/bin/claude").exists()
}

/// The app to open for a package, found through the package's own file list.
fn app_of(list: &[apps::AppInfo], pkg: &str) -> Option<apps::AppInfo> {
    if pkg == CLAUDE {
        return list.iter().find(|a| a.id == CLAUDE).cloned();
    }
    let mut ids = vec![];
    for e in std::fs::read_dir("/var/lib/pacman/local").ok()?.flatten() {
        // Folders are called name-version-release.
        let n = e.file_name().to_string_lossy().into_owned();
        if n.rsplitn(3, '-').nth(2) == Some(pkg) {
            let files = std::fs::read_to_string(e.path().join("files")).unwrap_or_default();
            ids.extend(files.lines().filter_map(|l| l.strip_prefix("usr/share/applications/")?.strip_suffix(".desktop")).map(|s| s.replace('/', "-")));
        }
    }
    let main = match pkg {
        "libreoffice-fresh" => "startcenter",
        p => p.trim_end_matches("-desktop").trim_end_matches("-launcher").trim_start_matches("gnome-").trim_end_matches("-gtk"),
    };
    let fit = |a: &&apps::AppInfo| {
        let id = a.id.to_lowercase();
        (id != pkg, !id.ends_with(main), !id.contains(main), id.len())
    };
    list.iter().filter(|a| !a.builtin && ids.contains(&a.id)).min_by_key(fit).cloned()
}

/// `sienna-apps get firefox` and `sienna-apps drop firefox`: the App Store
/// without its window. `--app` only prints which app a package brings.
pub fn command(op: &str, args: Vec<String>) -> Res {
    for p in args.iter().filter(|a| !a.starts_with("--")) {
        if !args.iter().any(|a| a == "--app") {
            let pkgs = if op == "install" { wanted(p) } else { vec![p.as_str()] };
            sys::helper(json!({"op": op, "pkgs": pkgs}), |l| println!("{l}"))?;
        }
        if op == "install" {
            println!("app: {}", app_of(&apps::all(), p).map_or("none".into(), |a| a.id));
        }
    }
    Ok(())
}

fn badge(ui: &mut Ui, r: Rect, name: &str, col: u32, icon: Option<&str>) {
    let s = ui.cv.scale;
    if let Some(i) = icon.filter(|i| icons::find_icon_file(i, 64).is_some()) {
        ui.cv.image(&icons::icon(i, (r.w * s) as u32), r, 0.0, 1.0);
        return;
    }
    let c = Color::hex(col);
    let q = r.inset(r.w * 0.05);
    ui.cv.shadow(q.offset(0.0, 1.0), q.w * 0.22, 4.0, Color::black(0.25));
    ui.cv.fill(q, q.w * 0.23, Paint::vertical(c.mix(Color::WHITE, 0.22), c.mix(Color::BLACK, 0.10)));
    let t: String = name.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().collect()).unwrap_or_default();
    ui.label(q, &t, &TextStyle::new(q.w * 0.52, Color::WHITE).bold(), Align::Center);
}

impl Store {
    /// Everything on this computer, with a way to delete it.
    fn installed(&mut self, ui: &mut Ui, a: Rect) {
        let th = ui.th;
        ui.label(Rect::new(a.x + 26.0, 14.0, 500.0, 40.0), "Installed", &TextStyle::new(27.0, th.text).bold(), Align::Left);
        let Some(all) = self.mine.take() else {
            ui.spinner(Rect::new(a.cx() - 14.0, a.cy() - 14.0, 28.0, 28.0));
            return;
        };
        let own = all.iter().take_while(|m| m.from != From::Sienna).count();
        let head = |ui: &mut Ui, y: f32, t: &str| ui.label(Rect::new(26.0, y, 400.0, 30.0), t, &TextStyle::new(14.0, th.text).semibold(), Align::Left);
        let (row, gap) = (58.0, if own == 0 { 30.0 } else { 0.0 });
        let h = 36.0 + gap + own as f32 * row + 50.0 + (all.len() - own) as f32 * row + 16.0;
        let body = Rect::new(a.x, 60.0, a.w, a.h - 60.0);
        ui.scroll(body, "mine", h, |ui, v| {
            head(ui, 4.0, "Added by you");
            if own == 0 {
                ui.label(Rect::new(26.0, 34.0, a.w - 52.0, 24.0), "Nothing yet. What you get here, or install from an .exe, shows up on this page.", &TextStyle::new(12.5, th.text2), Align::Left);
            }
            head(ui, 36.0 + gap + own as f32 * row + 16.0, "Part of Sienna");
            for (n, m) in all.iter().enumerate() {
                let y = 36.0 + gap + n as f32 * row + if n >= own { 50.0 } else { 0.0 };
                if y + row < v.y || y > v.bottom() {
                    continue;
                }
                let r = Rect::new(26.0, y, a.w - 52.0, row);
                let hidden = self.hidden.contains(&m.app.id);
                let s = ui.cv.scale;
                let icon = if m.app.icon.is_empty() { "file-app" } else { &m.app.icon };
                ui.cv.image(&icons::icon(icon, (40.0 * s) as u32), Rect::new(r.x, r.y + 9.0, 40.0, 40.0), 0.0, if hidden { 0.45 } else { 1.0 });
                ui.label(Rect::new(r.x + 54.0, r.y + 11.0, r.w - 240.0, 19.0), &m.app.name, &TextStyle::new(13.5, if hidden { th.text2 } else { th.text }).semibold(), Align::Left);
                let mut t = m.from.label().to_string();
                if m.size > 0 {
                    t += &format!(" · {}", sienna_kit::files::human_size(m.size));
                }
                if hidden {
                    t += " · Hidden";
                }
                ui.label(Rect::new(r.x + 54.0, r.y + 30.0, r.w - 240.0, 17.0), &t, &TextStyle::new(11.5, th.text2), Align::Left);
                let (b1, b2) = (Rect::new(r.right() - 158.0, r.cy() - 13.0, 74.0, 26.0), Rect::new(r.right() - 76.0, r.cy() - 13.0, 74.0, 26.0));
                if ui.button(b1, "Open") {
                    let _ = apps::launch(&m.app, &[]);
                }
                if hidden {
                    if ui.button(b2, "Show") {
                        remove::hide_app(&m.app.id, false);
                    }
                } else if m.from == From::Sienna {
                    if !apps::NEEDED.contains(&m.app.id.as_str()) && ui.button(b2, "Hide") {
                        remove::hide_app(&m.app.id, true);
                    }
                } else if ui.button_look(b2, "Delete", Look::Danger, true) {
                    delete(&m.app.id);
                }
                ui.hline(r.x + 54.0, r.bottom(), r.w - 54.0);
            }
        });
        self.mine = Some(all);
    }
}

impl client::App for Store {
    fn frost(&self, _: f32, h: f32) -> Option<Rect> {
        Some(Rect::new(0.0, 0.0, SIDE, h))
    }
    fn closing(&mut self) -> bool {
        true
    }
    fn ui(&mut self, ui: &mut Ui) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Found(q, v) if q == self.sent => self.found = v,
                Msg::Found(..) => {}
                Msg::Installed(h) => self.have = h,
                Msg::Mine(m) => self.mine = Some(m),
                Msg::Line(p, l) => {
                    let l = l.trim();
                    let s = if l.contains("etrieving") || l.contains("ownload") { "Downloading…" } else if l.contains("nstalling") || l.contains("pgrading") { "Installing…" } else if l.contains("emoving") { "Removing…" } else if l.contains("ynchroni") { "Checking…" } else { continue };
                    self.busy.insert(p, s.into());
                }
                Msg::Done(p, install, r) => {
                    self.busy.remove(&p);
                    let name = ITEMS.iter().find(|i| i.pkg == p).map_or(p.as_str(), |i| i.name).to_string();
                    match r {
                        Ok(()) => {
                            self.list = apps::all();
                            self.known.clear();
                            let t = if install { format!("{name} is ready") } else { format!("{name} was removed") };
                            std::thread::spawn(move || sys::notify(&t, "", "sienna-store"));
                        }
                        Err(e) => self.err = Some((if install { format!("{name} couldn't be installed") } else { format!("{name} couldn't be removed") }, e)),
                    }
                    self.refresh();
                    self.pump();
                }
            }
        }
        self.watch(ui.inp.time);
        ui.repaint_in(1.0);
        let b = ui.bounds();
        let th = ui.th;
        let open = self.err.is_some();
        ui.enable(!open, |ui| {
            let main = Rect::new(SIDE, 0.0, b.w - SIDE, b.h);
            ui.cv.rect(main, th.content);
            ui.cv.rect(Rect::new(0.0, 0.0, SIDE, b.h), th.sidebar);
            ui.vline(SIDE, 0.0, b.h);
            let f = ui.search(Rect::new(12.0, 48.0, SIDE - 24.0, 28.0), "q", &mut self.q, "Search");
            if f.changed || f.submitted || self.sent.is_empty() && self.q.trim().len() > 1 {
                self.instead &= !f.changed;
                let q = self.q.trim().to_string();
                self.sent = q.clone();
                self.found.clear();
                if q.len() > 1 {
                    self.bg(move |send| {
                        let o = sys::output("pacman", &["-Ss", "--", &q]).unwrap_or_default();
                        let mut v = vec![];
                        let mut it = o.lines();
                        while let (Some(a), Some(d)) = (it.next(), it.next()) {
                            let mut p = a.split_whitespace();
                            let name = p.next().unwrap_or("").rsplit('/').next().unwrap_or("").to_string();
                            v.push(Found { pkg: name, ver: p.next().unwrap_or("").into(), what: d.trim().into() });
                        }
                        // Best name matches first.
                        let l = q.to_lowercase();
                        v.sort_by_key(|f| (f.pkg != l, !f.pkg.starts_with(&l), !f.pkg.contains(&l), f.pkg.len()));
                        v.truncate(200);
                        send(Msg::Found(q, v));
                    });
                }
            }
            for (n, (c, s)) in CATS.iter().enumerate() {
                let y = 90.0 + n as f32 * 31.0 + if n == INSTALLED { 14.0 } else { 0.0 };
                if sys::sidebar_row(ui, Rect::new(10.0, y, SIDE - 20.0, 30.0), s, c, self.cat == n && self.q.trim().is_empty()) {
                    self.cat = n;
                    self.q.clear();
                    ui.scroll_jump("page", 0.0);
                }
            }
            ui.drag_area(Rect::new(0.0, 0.0, b.w, 44.0));
            let a = Rect::new(SIDE + 1.0, 0.0, main.w - 1.0, b.h);
            let q = self.q.trim().to_lowercase();
            if !q.is_empty() {
                let mut v: Vec<Found> = ITEMS.iter().filter(|i| i.name.to_lowercase().contains(&q) || i.what.to_lowercase().contains(&q)).map(|i| Found { pkg: i.pkg.into(), ver: String::new(), what: i.what.into() }).collect();
                v.extend(self.found.iter().filter(|f| !ITEMS.iter().any(|i| i.pkg == f.pkg)).cloned());
                let t = if self.instead { "That file is for another kind of Linux. Here's what fits Sienna:".to_string() } else { format!("Results for \u{201c}{}\u{201d}", self.q.trim()) };
                ui.label(Rect::new(a.x + 28.0, 0.0, a.w - 40.0, 52.0), &t, &TextStyle::new(if self.instead { 15.0 } else { 19.0 }, th.text).bold(), Align::Left);
                if v.is_empty() {
                    ui.label(a, if q.len() < 2 { "Keep typing…" } else { "Nothing found" }, &TextStyle::new(16.0, th.text2), Align::Center);
                }
                ui.rows(Rect::new(a.x, 56.0, a.w, b.h - 56.0), "found", v.len(), 64.0, |ui, n, r| {
                    let f = &v[n];
                    let it = ITEMS.iter().find(|i| i.pkg == f.pkg);
                    let r = r.inset_xy(26.0, 0.0);
                    let col = it.map_or([0x5e81ac, 0x8f6fd1, 0x3f9d6d, 0xc0803a, 0x4b7bd1][sienna_kit::ui::hash_id(&f.pkg) as usize % 5], |i| i.col);
                    let ic = self.app_for(&f.pkg).map(|a| a.icon);
                    let name = it.map_or(f.pkg.as_str(), |i| i.name);
                    badge(ui, Rect::new(r.x, r.y + 10.0, 44.0, 44.0), name, col, ic.as_deref());
                    let t = if f.ver.is_empty() { name.to_string() } else { format!("{name}  {}", f.ver) };
                    ui.label(Rect::new(r.x + 58.0, r.y + 13.0, r.w - 170.0, 20.0), &t, &TextStyle::new(14.0, th.text).semibold(), Align::Left);
                    ui.label(Rect::new(r.x + 58.0, r.y + 33.0, r.w - 170.0, 18.0), &f.what, &TextStyle::new(12.0, th.text2), Align::Left);
                    let p = f.pkg.clone();
                    self.button(ui, Rect::new(r.right() - 84.0, r.cy() - 14.0, 80.0, 28.0), &p);
                    ui.hline(r.x + 58.0, r.bottom(), r.w - 58.0);
                });
                return;
            }
            if self.cat == INSTALLED {
                return self.installed(ui, a);
            }
            let list: Vec<&Item> = ITEMS.iter().filter(|i| self.cat == 0 || i.cat == self.cat).collect();
            let cols = ((a.w - 40.0) / 310.0).floor().max(1.0) as usize;
            let cw = (a.w - 52.0 - 18.0 * (cols as f32 - 1.0)) / cols as f32;
            let banner = if self.cat == 0 { 196.0 } else { 0.0 };
            let h = 62.0 + banner + list.len().div_ceil(cols) as f32 * 76.0 + 20.0;
            ui.scroll(a, "page", h, |ui, _| {
                ui.label(Rect::new(26.0, 14.0, 500.0, 40.0), CATS[self.cat].0, &TextStyle::new(27.0, th.text).bold(), Align::Left);
                if self.cat == 0 {
                    let r = Rect::new(26.0, 62.0, a.w - 52.0, 172.0);
                    ui.cv.fill(r, 14.0, Paint::Linear { from: (0.0, 0.0), to: (1.0, 1.0), stops: vec![(0.0, Color::hex(0xff9a56)), (0.5, Color::hex(0xc8472b)), (1.0, Color::hex(0x5a1d4b))] });
                    ui.label(Rect::new(r.x + 26.0, r.y + 28.0, 300.0, 18.0), "MADE WITH RUST", &TextStyle::new(11.5, Color::white(0.75)).bold(), Align::Left);
                    ui.label(Rect::new(r.x + 26.0, r.y + 48.0, 380.0, 34.0), "Zed", &TextStyle::new(28.0, Color::WHITE).bold(), Align::Left);
                    ui.label(Rect::new(r.x + 26.0, r.y + 84.0, 420.0, 22.0), "A code editor that keeps up with you.", &TextStyle::new(14.5, Color::white(0.88)), Align::Left);
                    let ic = Rect::new(r.right() - 150.0, r.y + 32.0, 108.0, 108.0);
                    let z = self.app_for("zed").map(|a| a.icon);
                    badge(ui, ic, "Zed", 0x084ccf, z.as_deref());
                    let g = Rect::new(r.x + 26.0, r.y + 122.0, 84.0, 30.0);
                    if self.busy.contains_key("zed") {
                        self.button(ui, g.offset(150.0, 0.0), "zed");
                    } else {
                        ui.cv.fill(g, 15.0, Color::white(0.24));
                        self.button(ui, g, "zed");
                    }
                }
                for (n, it) in list.iter().enumerate() {
                    let c = Rect::new(26.0 + (n % cols) as f32 * (cw + 18.0), 62.0 + banner + (n / cols) as f32 * 76.0, cw, 76.0);
                    let ic = self.app_for(it.pkg).map(|a| a.icon);
                    badge(ui, Rect::new(c.x, c.y + 10.0, 54.0, 54.0), it.name, it.col, ic.as_deref());
                    let busy = self.busy.contains_key(it.pkg);
                    let tw = cw - 66.0 - if busy { 120.0 } else { 86.0 };
                    ui.label(Rect::new(c.x + 66.0, c.y + 17.0, tw, 20.0), it.name, &TextStyle::new(14.0, th.text).semibold(), Align::Left);
                    ui.label(Rect::new(c.x + 66.0, c.y + 37.0, tw, 18.0), it.what, &TextStyle::new(12.0, th.text2), Align::Left);
                    self.button(ui, Rect::new(c.right() - 76.0, c.cy() - 14.0, 74.0, 28.0), it.pkg);
                    ui.hline(c.x + 66.0, c.bottom(), c.w - 66.0);
                }
            });
        });
        if let Some((t, d)) = self.err.clone() {
            ui.cv.rect(b, Color::black(0.22));
            let st = TextStyle::new(12.5, th.text2);
            let h = sienna_kit::text::wrapped(&d, &st, 376.0, Align::Left, 1.0).height.min(200.0);
            let r = b.centered(420.0, h + 104.0);
            sys::sheet(ui, r);
            ui.label(Rect::new(r.x + 22.0, r.y + 16.0, 376.0, 24.0), &t, &TextStyle::new(14.5, th.text).semibold(), Align::Left);
            ui.clip(Rect::new(r.x + 22.0, r.y + 46.0, 376.0, h), |ui| ui.cv.paragraph(Rect::new(r.x + 22.0, r.y + 46.0, 376.0, h), &d, &st, Align::Left));
            if ui.button_look(Rect::new(r.right() - 106.0, r.bottom() - 42.0, 86.0, 28.0), "OK", Look::Primary, true) || ui.key_sym(Sym::Escape) || ui.key_sym(Sym::Enter) {
                self.err = None;
            }
        }
    }
}

pub fn run(args: Vec<String>) -> Res {
    let mut o = client::WindowOptions::new("sienna-store", "App Store", 940, 640);
    o.min = (640, 420);
    o.lights = (20, 23);
    client::run(o, |waker| {
        let (tx, rx) = channel();
        let installed = args.iter().any(|a| a == "--installed");
        let q = args.iter().find(|a| !a.starts_with("--")).cloned().unwrap_or_default();
        let more = |s: Store| Store { cat: if installed { INSTALLED } else { 0 }, instead: args.iter().any(|a| a == "--instead"), hidden: Settings::load().hidden_apps, ..s };
        let s = more(Store { cat: 0, q, sent: String::new(), found: vec![], have: HashSet::new(), busy: HashMap::new(), queue: vec![], err: None, tx, rx, waker, known: HashMap::new(), list: apps::all(), mine: None, seen: signature(), looked: 0.0, hidden: vec![], instead: false });
        s.refresh();
        s
    })
}
