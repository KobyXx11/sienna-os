//! Windows Apps: runs .exe and .msi files with Wine, and lists what's installed.

use crate::{sys, Res};
use sienna_kit::{apps, client, files, icons, Align, Cmd, Color, Paint, Rect, Sym, TextStyle, Ui};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};

/// Programs that come with Wine.
const TOOLS: &[(&str, &str, &str)] = &[
    ("Notepad", "notepad", "Edit text"),
    ("Minesweeper", "winemine", "The classic game"),
    ("WordPad", "wordpad", "Write documents"),
    ("File Explorer", "explorer", "Browse drive C:"),
    ("Task Manager", "taskmgr", "Running Windows programs"),
    ("Registry Editor", "regedit", "Windows settings database"),
    ("Remove Programs", "uninstaller", "Uninstall Windows programs"),
    ("Control Panel", "control", "Windows add-ons and devices"),
    ("Wine Settings", "winecfg", "Windows version, graphics, drives"),
];

enum Msg {
    Ready(Result<(), String>),
    Ended(String, Option<String>),
}

struct Win {
    ready: Option<Result<(), String>>,
    list: Vec<apps::AppInfo>,
    found: Vec<PathBuf>,
    note: Option<(String, bool)>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    waker: client::Waker,
    scan: f64,
    have: bool,
}

fn prefix() -> PathBuf {
    std::env::var("WINEPREFIX").map(PathBuf::from).unwrap_or_else(|_| files::home().join(".wine"))
}

fn wine(args: &[&str]) -> Command {
    let mut c = Command::new("wine");
    c.args(args).env("WINEDEBUG", "-all").stdin(Stdio::null());
    c
}

/// Creates the Windows folder structure the first time.
fn prepare() -> Result<(), String> {
    if prefix().join("system.reg").exists() {
        return Ok(());
    }
    let o = wine(&["wineboot", "--init"]).stdout(Stdio::null()).stderr(Stdio::piped()).output().map_err(|e| format!("Wine couldn't start: {e}"))?;
    let _ = Command::new("wineserver").arg("-w").status();
    if prefix().join("drive_c/windows").exists() { Ok(()) } else { Err(String::from_utf8_lossy(&o.stderr).lines().last().unwrap_or("Wine couldn't set itself up.").to_string()) }
}

/// Starts a program and waits for it. Err says what went wrong.
fn launch(p: &Path) -> Result<(), String> {
    prepare()?;
    let s = p.to_string_lossy().into_owned();
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let mut c = match ext.as_str() {
        "msi" => wine(&["msiexec", "/i", &s]),
        "bat" | "cmd" | "lnk" => wine(&["start", "/wait", "/unix", &s]),
        _ => wine(&[&s]),
    };
    c.env("WINEDEBUG", "err+module,err+seh");
    // Opened straight from its file, so that's what it's listed as.
    c.env(apps::MARK, format!("exe:{}", p.file_name().unwrap_or_default().to_string_lossy()));
    if let Some(d) = p.parent().filter(|d| d.is_dir()) {
        c.current_dir(d);
    }
    let before = menu();
    let t = std::time::Instant::now();
    let o = c.stdout(Stdio::null()).stderr(Stdio::piped()).output().map_err(|e| format!("Wine couldn't start: {e}"))?;
    let err = String::from_utf8_lossy(&o.stderr);
    // Tell people where to find what an installer added.
    let new: Vec<String> = menu().into_iter().filter(|a| !before.contains(a)).collect();
    if !new.is_empty() {
        let names = match new.as_slice() {
            [a] => a.clone(),
            [a, b] => format!("{a} and {b}"),
            [a, b, r @ ..] => format!("{a}, {b} and {} more", r.len()),
            [] => String::new(),
        };
        sys::notify(&format!("{names} installed"), "You'll find it in Launchpad and in Windows Apps.", "sienna-winapps");
    }
    if o.status.success() || !new.is_empty() || t.elapsed().as_secs() > 20 {
        return Ok(());
    }
    if let Some(l) = err.lines().find(|l| l.contains("Library") && l.contains("not found")) {
        let dll = l.split("Library ").nth(1).and_then(|s| s.split(' ').next()).unwrap_or("a file");
        return Err(format!("It needs {dll}, which isn't installed. The program's maker usually offers it as a separate download."));
    }
    if err.contains("Bad EXE format") || err.contains("not supported on this") {
        return Err("This kind of Windows program isn't supported by Wine.".into());
    }
    Err(format!("It closed straight away (code {}). Some Windows programs don't work with Wine.", o.status.code().unwrap_or(-1)))
}

/// Windows programs that show in Launchpad.
fn menu() -> Vec<String> {
    apps::all().into_iter().filter(|a| a.path.to_string_lossy().contains("/applications/wine/")).map(|a| a.name).collect()
}

/// Whether Proton, Valve's version of Wine for games, has been downloaded.
fn have_proton() -> bool {
    let d = files::home().join(".local/share/Steam/compatibilitytools.d");
    std::fs::read_dir(d).is_ok_and(|mut d| d.any(|e| e.is_ok_and(|e| e.path().join("proton").exists())))
}

/// Starts a game with Proton. The first time, that downloads Proton itself, so
/// it happens in a Terminal window where the progress shows.
fn play(p: &Path) -> Result<(), String> {
    if !apps::on_path("umu-run") {
        return Err("The game helper isn't installed. Get umu-launcher from the App Store.".into());
    }
    let s = p.to_string_lossy().into_owned();
    let dir = p.parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
    let fast = if apps::on_path("gamemoderun") { "gamemoderun " } else { "" };
    let run = if have_proton() {
        apps::spawn_str(&["sh", "-c", &format!("cd \"$0\"; exec {fast}umu-run \"$1\""), &dir, &s])
    } else {
        let hello = "echo 'The first game needs Proton: about 1 GB from GitHub and Valve, once.'; printf 'Download it now? [y/N] '; read a; case $a in [yYsS]*) ;; *) exit;; esac";
        apps::spawn_str(&["sienna-apps", "terminal", "-e", "sh", "-c", &format!("{hello}; cd \"$0\"; umu-run \"$1\"; echo; echo 'Press Enter to close.'; read a"), &dir, &s])
    };
    run.map_err(|e| e.to_string())
}

impl Win {
    fn run(&mut self, p: PathBuf) {
        self.note = Some((format!("Starting {}…", p.file_name().unwrap_or_default().to_string_lossy()), true));
        let (tx, w) = (self.tx.clone(), self.waker.clone());
        std::thread::spawn(move || {
            let r = launch(&p);
            let n = p.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            let _ = tx.send(Msg::Ended(n, r.err()));
            w.wake();
        });
    }
    fn tool(&mut self, exe: &'static str, name: &str) {
        self.note = Some((format!("Starting {name}…"), true));
        let (tx, w, n) = (self.tx.clone(), self.waker.clone(), name.to_string());
        std::thread::spawn(move || {
            let r = wine(&[exe]).stdout(Stdio::null()).stderr(Stdio::null()).status();
            let _ = tx.send(Msg::Ended(n, r.err().map(|e| e.to_string())));
            w.wake();
        });
    }
    fn rescan(&mut self) {
        self.list = apps::all().into_iter().filter(|a| !a.builtin && a.exec.contains("wine") && a.path.to_string_lossy().contains("/applications/wine/")).collect();
        self.found.clear();
        for d in ["Downloads", "Desktop", "Documents"] {
            for e in std::fs::read_dir(files::home().join(d)).into_iter().flatten().flatten() {
                let p = e.path();
                if matches!(p.extension().map(|x| x.to_string_lossy().to_lowercase()).as_deref(), Some("exe" | "msi")) {
                    self.found.push(p);
                }
            }
        }
        self.found.sort();
    }
}

impl client::App for Win {
    fn drops(&self) -> client::Drops {
        client::Drops::Own
    }
    fn ui(&mut self, ui: &mut Ui) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Ready(r) => self.ready = Some(r),
                Msg::Ended(n, None) => {
                    if self.note.as_ref().is_some_and(|x| x.1) {
                        self.note = None;
                    }
                    let _ = n;
                    self.scan = 0.0;
                }
                Msg::Ended(n, Some(e)) => self.note = Some((format!("{n} couldn't run. {e}"), false)),
            }
        }
        if self.scan == 0.0 || ui.inp.time - self.scan > 2.0 {
            self.scan = ui.inp.time.max(0.01);
            self.rescan();
        }
        ui.repaint_in(2.0);
        for f in std::mem::take(&mut ui.inp.dropped) {
            self.run(PathBuf::from(f));
        }
        let b = ui.bounds();
        let th = ui.th;
        ui.cv.rect(b, th.window);
        let bar = Rect::new(0.0, 0.0, b.w, 46.0);
        sys::toolbar(ui, bar);
        ui.label(bar, "Windows Apps", &TextStyle::new(13.5, th.text).semibold(), Align::Center);
        ui.drag_area(bar);
        let body = Rect::new(0.0, 46.0, b.w, b.h - 46.0);
        if !self.have {
            ui.label(Rect::new(0.0, b.cy() - 20.0, b.w, 26.0), "Wine isn't installed", &TextStyle::new(18.0, th.text).semibold(), Align::Center);
            if ui.primary(Rect::new(b.cx() - 90.0, b.cy() + 20.0, 180.0, 30.0), "Get It in the App Store") {
                let _ = apps::spawn_str(&["sienna-apps", "store", "wine"]);
                ui.cmd(Cmd::Close);
            }
            return;
        }
        match &self.ready {
            None => {
                ui.spinner(Rect::new(b.cx() - 16.0, b.cy() - 50.0, 32.0, 32.0));
                ui.label(Rect::new(0.0, b.cy(), b.w, 24.0), "Setting up Windows support", &TextStyle::new(16.0, th.text).semibold(), Align::Center);
                ui.label(Rect::new(0.0, b.cy() + 26.0, b.w, 20.0), "This takes about a minute, and only happens once.", &TextStyle::new(12.5, th.text2), Align::Center);
                return;
            }
            Some(Err(e)) => {
                ui.label(Rect::new(20.0, b.cy() - 20.0, b.w - 40.0, 24.0), e, &TextStyle::new(14.0, th.red), Align::Center);
                return;
            }
            _ => {}
        }
        let cols = (((b.w - 40.0) / 220.0) as usize).max(2);
        let cw = (b.w - 40.0 - 12.0 * (cols as f32 - 1.0)) / cols as f32;
        let rows = |n: usize| n.div_ceil(cols) as f32 * 66.0;
        let h = 150.0 + 40.0 + rows(self.list.len()).max(54.0) + 40.0 + rows(self.found.len()) + 40.0 + rows(TOOLS.len()) + 40.0;
        let mut go: Option<PathBuf> = None;
        let mut game: Option<PathBuf> = None;
        let mut tool = None;
        ui.scroll(body, "body", h, |ui, _| {
            let r = Rect::new(20.0, 18.0, b.w - 40.0, 110.0);
            ui.cv.fill(r, 13.0, Paint::diagonal(Color::hex(0x1fa2f5), Color::hex(0x1450c0)));
            ui.cv.symbol("window", Rect::new(r.x + 24.0, r.y + 29.0, 52.0, 52.0), Color::WHITE, 0.9);
            ui.label(Rect::new(r.x + 98.0, r.y + 26.0, r.w - 120.0, 26.0), "Run Windows programs on Sienna", &TextStyle::new(18.0, Color::WHITE).bold(), Align::Left);
            ui.cv.paragraph(Rect::new(r.x + 98.0, r.y + 55.0, r.w - 120.0, 44.0), "Double-click any .exe or .msi in Files, or put it in Downloads and pick it below. Many programs work. For games, right-click and choose Proton. Games with anti-cheat usually don't work.", &TextStyle::new(12.5, Color::white(0.88)), Align::Left);
            let mut y = 146.0;
            let mut cell = |ui: &mut Ui, y: f32, i: usize, icon: &str, name: &str, sub: &str| -> bool {
                let c = Rect::new(20.0 + (i % cols) as f32 * (cw + 12.0), y + (i / cols) as f32 * 66.0, cw, 58.0);
                let resp = ui.interact(sienna_kit::ui::hash_id(("cell", name, y as i32)), c);
                ui.group(c);
                if resp.hovered {
                    ui.cv.fill(c, 9.0, if resp.held { th.press } else { th.hover });
                }
                let s = ui.cv.scale;
                ui.cv.image(&icons::icon(icon, (36.0 * s) as u32), Rect::new(c.x + 11.0, c.y + 11.0, 36.0, 36.0), 0.0, 1.0);
                ui.label(Rect::new(c.x + 57.0, c.y + 11.0, c.w - 66.0, 19.0), name, &TextStyle::new(13.0, th.text).semibold(), Align::Left);
                ui.label(Rect::new(c.x + 57.0, c.y + 30.0, c.w - 66.0, 17.0), sub, &TextStyle::new(11.5, th.text2), Align::Left);
                resp.clicked
            };
            ui.label(Rect::new(22.0, y, 300.0, 22.0), "Installed", &TextStyle::new(14.0, th.text).semibold(), Align::Left);
            y += 30.0;
            if self.list.is_empty() {
                ui.label(Rect::new(22.0, y, b.w - 44.0, 40.0), "Programs you install show up here and in Launchpad.", &TextStyle::new(12.5, th.text2), Align::Left);
            }
            for (i, a) in self.list.iter().enumerate() {
                if cell(ui, y, i, if a.icon.is_empty() { "sienna-winapps" } else { &a.icon }, &a.name, "Windows program") {
                    let _ = apps::launch(a, &[]);
                }
            }
            y += rows(self.list.len()).max(54.0) + 10.0;
            if !self.found.is_empty() {
                ui.label(Rect::new(22.0, y, 300.0, 22.0), "In your folders", &TextStyle::new(14.0, th.text).semibold(), Align::Left);
                y += 30.0;
                for (i, p) in self.found.iter().enumerate() {
                    let d = p.parent().and_then(|p| p.file_name()).unwrap_or_default().to_string_lossy().into_owned();
                    if cell(ui, y, i, "file-exe", &p.file_name().unwrap_or_default().to_string_lossy(), &format!("{} in {d}", files::human_size(std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)))) {
                        go = Some(p.clone());
                    }
                    let c = Rect::new(20.0 + (i % cols) as f32 * (cw + 12.0), y + (i / cols) as f32 * 66.0, cw, 58.0);
                    let id = sienna_kit::ui::hash_id(("menu", p));
                    if ui.hovering(c) && ui.inp.pressed[1] {
                        ui.context_menu(id, vec![sienna_kit::MenuItem::new("open", "Open"), sienna_kit::MenuItem::new("game", "Open as a Game (Proton)")]);
                    }
                    match ui.menu_choice(id).as_deref() {
                        Some("open") => go = Some(p.clone()),
                        Some("game") => game = Some(p.clone()),
                        _ => {}
                    }
                }
                y += rows(self.found.len()) + 10.0;
            }
            ui.label(Rect::new(22.0, y, 300.0, 22.0), "Included", &TextStyle::new(14.0, th.text).semibold(), Align::Left);
            y += 30.0;
            for (i, (n, e, d)) in TOOLS.iter().enumerate() {
                if cell(ui, y, i, "sienna-winapps", n, d) {
                    tool = Some((*e, *n));
                }
            }
        });
        if let Some(p) = go {
            self.run(p);
        }
        if let Some(p) = game {
            if let Err(e) = play(&p) {
                self.note = Some((e, false));
            }
        }
        if let Some((e, n)) = tool {
            self.tool(e, n);
        }
        if let Some((n, ok)) = self.note.clone() {
            let st = TextStyle::new(12.5, Color::WHITE);
            let h = sienna_kit::text::wrapped(&n, &st, b.w - 130.0, Align::Left, 1.0).height;
            let r = Rect::new(20.0, b.h - h - 40.0, b.w - 40.0, h + 24.0);
            ui.cv.shadow(r.offset(0.0, 4.0), 11.0, 18.0, Color::black(0.3));
            ui.cv.fill(r, 11.0, if ok { Color::hex(0x2c2c30) } else { Color::hex(0x8e2320) });
            ui.cv.paragraph(Rect::new(r.x + 16.0, r.y + 12.0, b.w - 130.0, h), &n, &st, Align::Left);
            let x = Rect::new(r.right() - 34.0, r.cy() - 12.0, 24.0, 24.0);
            ui.cv.symbol("xmark", x.inset(5.0), Color::white(0.8), 1.6);
            if ui.interact(sienna_kit::ui::hash_id("dismiss"), x).clicked || ui.key_sym(Sym::Escape) {
                self.note = None;
            }
        }
    }
}

pub fn run(args: Vec<String>) -> Res {
    // "--game FILE" uses Proton, which suits games better.
    if args.first().map(|a| a.as_str()) == Some("--game") {
        if let Err(e) = play(Path::new(args.get(1).map_or("", |s| s.as_str()))) {
            sys::notify("Can't start the game", &e, "sienna-winapps");
        }
        return Ok(());
    }
    // "--run FILE" starts a program without showing this window.
    if args.first().map(|a| a.as_str()) == Some("--run") {
        let p = PathBuf::from(args.get(1).cloned().unwrap_or_default());
        let n = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if !prefix().join("system.reg").exists() {
            sys::notify("Setting up Windows support", "This takes about a minute, and only happens once.", "sienna-winapps");
        }
        if let Err(e) = launch(&p) {
            sys::notify(&format!("{n} couldn't run"), &e, "sienna-winapps");
            return Err(e.into());
        }
        return Ok(());
    }
    let have = Command::new("wine").arg("--version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
    let mut o = client::WindowOptions::new("sienna-winapps", "Windows Apps", 780, 600);
    o.min = (520, 400);
    o.lights = (20, 23);
    client::run(o, |waker| {
        let (tx, rx) = channel();
        if have {
            let (t, w) = (tx.clone(), waker.clone());
            std::thread::spawn(move || {
                let _ = t.send(Msg::Ready(prepare()));
                w.wake();
            });
        }
        Win { ready: None, list: vec![], found: vec![], note: None, tx, rx, waker, scan: 0.0, have }
    })
}
