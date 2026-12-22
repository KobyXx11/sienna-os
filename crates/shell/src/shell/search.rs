//! Search: opens apps, finds files and settings, and does sums.

use super::{card, Act, Panel};
use crate::state::Sienna;
use sienna_kit::{apps, icons, Align, Color, Rect, Sym, TextStyle};
use std::path::PathBuf;
use std::sync::{mpsc, Arc, atomic::{AtomicU64, Ordering}};

const W: f32 = 640.0;
const FIELD: f32 = 58.0;
const ROW: f32 = 44.0;

pub struct Hit {
    title: String,
    sub: String,
    icon: String,
    act: What,
}
enum What {
    App(String),
    File(String),
    Settings(&'static str),
    Web(String),
    Copy(String),
}

pub struct Search {
    pub panel: Panel,
    q: String,
    hits: Vec<Hit>,
    files: Vec<PathBuf>,
    sel: usize,
    rx: mpsc::Receiver<(u64, Vec<PathBuf>)>,
    tx: mpsc::Sender<(u64, Vec<PathBuf>)>,
    turn: Arc<AtomicU64>,
}

const PANES: &[(&str, &str, &str)] = &[
    ("Appearance", "appearance", "dark light mode theme accent colour color"),
    ("Wallpaper", "wallpaper", "background picture desktop"),
    ("Dock & Menu Bar", "dock", "clock size magnification hide"),
    ("Displays", "display", "resolution screen scale brightness night"),
    ("Sound", "sound", "volume mute audio output"),
    ("Network", "network", "wifi internet ip ethernet"),
    ("Bluetooth", "bluetooth", "headphones earbuds controller pair wireless"),
    ("Keyboard", "keyboard", "layout repeat language"),
    ("Mouse", "mouse", "pointer speed scroll natural trackpad"),
    ("Users", "users", "password name account"),
    ("Date & Time", "date", "timezone clock"),
    ("Storage", "storage", "disk space free"),
    ("Software Update", "update", "upgrade version"),
    ("About", "about", "version memory processor"),
];

impl Sienna {
    pub fn toggle_search(&mut self) {
        if self.ui.search.is_some() {
            return self.close_search();
        }
        self.close_menus();
        self.close_pad();
        let (tx, rx) = mpsc::channel();
        let r = Rect::new((self.size.0 - W) / 2.0, self.size.1 * 0.20, W, FIELD);
        self.ui.search =
            Some(Search { panel: Panel::at(r), q: String::new(), hits: vec![], files: vec![], sel: 0, rx, tx, turn: Arc::default() });
        let kb = self.keyboard.clone();
        kb.set_focus(self, None, crate::state::next_serial());
        self.queue_redraw();
    }
    pub fn close_search(&mut self) {
        if self.ui.search.take().is_some() {
            self.return_focus();
            self.queue_redraw();
        }
    }

    pub fn paint_search(&mut self, acts: &mut Vec<Act>) {
        let Some(mut s) = self.ui.search.take() else { return };
        while let Ok((turn, f)) = s.rx.try_recv() {
            if turn == s.turn.load(Ordering::Relaxed) {
                s.files = f;
                self.find(&mut s);
                s.panel.dirty = true;
            }
        }
        if !s.panel.due() {
            self.ui.search = Some(s);
            return;
        }
        let th = self.theme();
        let (scale, time) = (self.scale, self.time());
        let h = FIELD + if s.hits.is_empty() { 0.0 } else { 10.0 + s.hits.len() as f32 * ROW };
        s.panel.rect.h = h;
        let (q, hits, sel) = (&mut s.q, &s.hits, &mut s.sel);
        let mut changed = false;
        let mut pick = None;
        let mut close = false;
        s.panel.paint(th, scale, time, |ui| {
            let b = ui.bounds();
            card(ui.cv, &th, b, 22.0);
            let n = hits.len();
            if ui.key_sym(Sym::Down) && n > 0 {
                *sel = (*sel + 1) % n;
            }
            if ui.key_sym(Sym::Up) && n > 0 {
                *sel = (*sel + n - 1) % n;
            }
            ui.cv.symbol("search", Rect::new(18.0, 17.0, 24.0, 24.0), th.text2, 1.1);
            if !ui.is_focused("q") {
                ui.focus("q");
            }
            let r = ui.field_core(Rect::new(54.0, 0.0, b.w - 74.0, FIELD), "q", q, "Search apps, files and settings", false, false, 23.0);
            changed = r.changed;
            if r.submitted && n > 0 {
                pick = Some(*sel);
            }
            if ui.key_sym(Sym::Escape) {
                close = true;
            }
            if n > 0 {
                ui.hline(16.0, FIELD, b.w - 32.0);
            }
            for (i, hit) in hits.iter().enumerate() {
                let r = Rect::new(8.0, FIELD + 5.0 + i as f32 * ROW, b.w - 16.0, ROW);
                let resp = ui.interact(sienna_kit::ui::hash_id(("hit", i)), r);
                if resp.hovered && ui.mem.drag_from != ui.inp.mouse {
                    *sel = i;
                    ui.mem.drag_from = ui.inp.mouse;
                }
                if resp.clicked {
                    pick = Some(i);
                }
                let on = *sel == i;
                if on {
                    ui.cv.fill(r.inset_xy(0.0, 1.0), 9.0, th.accent);
                }
                let img = icons::icon(&hit.icon, (32.0 * scale) as u32);
                ui.cv.image(&img, Rect::new(r.x + 10.0, r.cy() - 16.0, 32.0, 32.0), 0.0, 1.0);
                let (c, c2) = if on { (Color::WHITE, Color::white(0.8)) } else { (th.text, th.text2) };
                let w = ui.cv.text(Rect::new(r.x + 54.0, r.y, r.w * 0.62, r.h), &hit.title, &TextStyle::new(15.0, c).weight(450), Align::Left);
                ui.cv.text(Rect::new(r.x + 66.0 + w, r.y, r.w - w - 80.0, r.h), &hit.sub, &TextStyle::new(12.5, c2), Align::Right);
            }
        });
        if changed {
            s.sel = 0;
            s.files.clear();
            self.find(&mut s);
            let turn = s.turn.fetch_add(1, Ordering::Relaxed) + 1;
            if s.q.trim().chars().count() >= 2 {
                let (q, tx, now) = (s.q.trim().to_lowercase(), s.tx.clone(), s.turn.clone());
                std::thread::spawn(move || {
                    let f = find_files(&q, &now, turn);
                    let _ = tx.send((turn, f));
                });
            }
            s.panel.dirty = true;
        }
        if let Some(i) = pick {
            if let Some(h) = s.hits.get(i) {
                match &h.act {
                    What::App(a) => acts.push(Act::Activate(a.clone())),
                    What::File(f) => acts.push(Act::Open(f.clone())),
                    What::Settings(p) => acts.push(Act::Settings(p)),
                    What::Web(u) => acts.push(Act::Open(u.clone())),
                    What::Copy(_) => {}
                }
                close = true;
            }
        }
        self.ui.search = Some(s);
        if close {
            self.close_search();
        }
    }

    fn find(&self, s: &mut Search) {
        let q = s.q.trim();
        s.hits.clear();
        if q.is_empty() {
            return;
        }
        if let Some(v) = calculate(q) {
            s.hits.push(Hit { title: format!("{q} = {v}"), sub: "Calculator".into(), icon: "sienna-calculator".into(), act: What::Copy(v) });
        }
        let mut a: Vec<(i32, &apps::AppInfo)> = self.apps.iter().filter(|a| !self.settings.hidden_apps.contains(&a.id)).filter_map(|a| apps::score(a, q).map(|s| (s, a))).collect();
        a.sort_by_key(|x| std::cmp::Reverse(x.0));
        for (_, a) in a.iter().take(5) {
            s.hits.push(Hit { title: a.name.clone(), sub: "App".into(), icon: a.icon.clone(), act: What::App(a.id.clone()) });
        }
        let low = q.to_lowercase();
        for (n, id, words) in PANES {
            if n.to_lowercase().contains(&low) || low.len() > 2 && words.split(' ').any(|w| w.starts_with(&low)) {
                s.hits.push(Hit { title: n.to_string(), sub: "System Settings".into(), icon: "sienna-settings".into(), act: What::Settings(id) });
            }
        }
        for f in s.files.iter().take(6) {
            let home = sienna_kit::files::home();
            let dir = f.parent().map(|p| p.strip_prefix(&home).map(|r| if r.as_os_str().is_empty() { "Home".into() } else { r.display().to_string() }).unwrap_or(p.display().to_string())).unwrap_or_default();
            s.hits.push(Hit {
                title: f.file_name().unwrap_or_default().to_string_lossy().into_owned(),
                sub: dir,
                icon: icons::for_file(f, f.is_dir()),
                act: What::File(f.to_string_lossy().into_owned()),
            });
        }
        s.hits.truncate(8);
        let enc: String = q.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
        s.hits.push(Hit { title: format!("Search the web for \"{q}\""), sub: "Browser".into(), icon: "sienna-browser".into(), act: What::Web(format!("https://duckduckgo.com/?q={enc}")) });
        s.sel = s.sel.min(s.hits.len() - 1);
    }
}

fn find_files(q: &str, now: &AtomicU64, turn: u64) -> Vec<PathBuf> {
    let mut out = vec![];
    let mut dirs = std::collections::VecDeque::from([(sienna_kit::files::home(), 0)]);
    let mut seen = 0;
    while let Some((d, depth)) = dirs.pop_front() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            seen += 1;
            if seen > 40_000 || out.len() >= 12 || now.load(Ordering::Relaxed) != turn {
                return out;
            }
            let n = e.file_name().to_string_lossy().to_lowercase();
            if n.starts_with('.') {
                continue;
            }
            let p = e.path();
            if n.contains(q) {
                out.push(p.clone());
            }
            if depth < 6 && e.file_type().is_ok_and(|t| t.is_dir()) {
                dirs.push_back((p, depth + 1));
            }
        }
    }
    out
}

/// Works out sums like "12*(3+4)/2". None if it isn't one.
pub fn calculate(s: &str) -> Option<String> {
    if !s.chars().any(|c| "+-*/^%×÷".contains(c)) || !s.chars().any(|c| c.is_ascii_digit()) {
        return None;
    }
    let v = sienna_kit::calc::eval(s)?;
    Some(sienna_kit::calc::format(v))
}
