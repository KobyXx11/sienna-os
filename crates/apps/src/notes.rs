//! Notes: a list on the left, the note on the right, saved as you type.

use crate::Res;
use sienna_kit::{client, editor::TextArea, Align, Color, Menu, MenuItem as M, Rect, TextStyle, Ui};
use std::path::PathBuf;
use std::time::SystemTime;

struct Note {
    path: PathBuf,
    text: String,
    at: SystemTime,
}

struct Notes {
    list: Vec<Note>,
    cur: Option<PathBuf>,
    area: TextArea,
    q: String,
    save_at: Option<f64>,
    confirm: bool,
}

const SIDE: f32 = 236.0;

fn dir() -> PathBuf {
    sienna_kit::files::home().join("Documents/Notes")
}

impl Notes {
    fn load(&mut self) {
        let _ = std::fs::create_dir_all(dir());
        self.list = std::fs::read_dir(dir())
            .map(|d| {
                d.flatten()
                    .filter(|e| e.path().extension().is_some_and(|x| x == "txt"))
                    .filter_map(|e| Some(Note { text: std::fs::read_to_string(e.path()).ok()?, at: e.metadata().ok()?.modified().ok()?, path: e.path() }))
                    .collect()
            })
            .unwrap_or_default();
        self.list.sort_by_key(|n| std::cmp::Reverse(n.at));
    }
    fn open(&mut self, p: PathBuf) {
        self.save();
        if let Some(n) = self.list.iter().find(|n| n.path == p) {
            self.area.set_text(&n.text);
            self.area.move_to_end();
            self.area.focus();
            self.cur = Some(p);
        }
    }
    fn save(&mut self) {
        self.save_at = None;
        let Some(p) = &self.cur else { return };
        let t = self.area.text();
        if let Some(n) = self.list.iter_mut().find(|n| n.path == *p) {
            if n.text != t && std::fs::write(p, &t).is_ok() {
                n.text = t;
                n.at = SystemTime::now();
            }
        }
        self.list.sort_by_key(|n| std::cmp::Reverse(n.at));
    }
    fn create(&mut self) {
        self.save();
        let stamp = chrono::Local::now().format("Note %Y-%m-%d %H.%M.%S.txt").to_string();
        let p = sienna_kit::files::free_name(&dir(), &stamp);
        if std::fs::write(&p, "").is_ok() {
            self.list.insert(0, Note { path: p.clone(), text: String::new(), at: SystemTime::now() });
            self.open(p);
        }
    }
    fn delete(&mut self) {
        if let Some(p) = self.cur.take() {
            self.save_at = None;
            let _ = sienna_kit::files::trash(&p);
            self.list.retain(|n| n.path != p);
            if let Some(n) = self.list.first().map(|n| n.path.clone()) {
                self.open(n);
            }
        }
    }
}

impl client::App for Notes {
    fn frost(&self, _: f32, h: f32) -> Option<Rect> {
        Some(Rect::new(0.0, 0.0, SIDE, h))
    }
    fn closing(&mut self) -> bool {
        self.save();
        true
    }
    fn menus(&self) -> Vec<Menu> {
        vec![Menu::new("File", vec![M::key("new", "New Note", "Ctrl+N"), M::sep(), M::new("delete", "Delete Note…").enable(self.cur.is_some())]), Menu::edit()]
    }
    fn ui(&mut self, ui: &mut Ui) {
        for a in ui.take_menu() {
            match a.as_str() {
                "new" => self.create(),
                "delete" => self.confirm = true,
                _ => {}
            }
        }
        let b = ui.bounds();
        let th = ui.th;
        let ask = self.confirm;
        ui.enable(!ask, |ui| {
            let side = Rect::new(0.0, 0.0, SIDE, b.h);
            ui.cv.rect(side, th.sidebar);
            let main = Rect::new(SIDE, 0.0, b.w - SIDE, b.h);
            ui.cv.rect(main, th.content);
            ui.vline(SIDE, 0.0, b.h);
            ui.search(Rect::new(12.0, 48.0, SIDE - 24.0, 28.0), "q", &mut self.q, "Search");
            let q = self.q.to_lowercase();
            let shown: Vec<usize> = (0..self.list.len()).filter(|i| q.is_empty() || self.list[*i].text.to_lowercase().contains(&q)).collect();
            let mut open = None;
            ui.rows(Rect::new(8.0, 86.0, SIDE - 16.0, b.h - 90.0), "list", shown.len(), 60.0, |ui, i, r| {
                let n = &self.list[shown[i]];
                let on = self.cur.as_ref() == Some(&n.path);
                let live = on.then(|| self.area.text());
                let text = live.as_deref().unwrap_or(&n.text);
                if on {
                    ui.cv.fill(r.inset_xy(0.0, 1.0), 8.0, if ui.inp.active { Color::hex(0xf2b01e).fade(0.92) } else { th.select_dim });
                }
                let lit = on && ui.inp.active;
                let (c, c2) = if lit { (Color::black(0.86), Color::black(0.58)) } else { (th.text, th.text2) };
                let mut l = text.lines().filter(|l| !l.trim().is_empty());
                let t = l.next().unwrap_or("New Note");
                let at: chrono::DateTime<chrono::Local> = n.at.into();
                let when = if at.date_naive() == chrono::Local::now().date_naive() { at.format("%H:%M") } else { at.format("%-d %b") };
                ui.label(Rect::new(r.x + 11.0, r.y + 9.0, r.w - 22.0, 20.0), t, &TextStyle::new(13.5, c).semibold(), Align::Left);
                ui.label(Rect::new(r.x + 11.0, r.y + 30.0, r.w - 22.0, 18.0), &format!("{when}  {}", l.next().unwrap_or("No more text")), &TextStyle::new(12.0, c2), Align::Left);
                if ui.interact(sienna_kit::ui::hash_id(("n", &n.path)), r).pressed {
                    open = Some(n.path.clone());
                }
            });
            if let Some(p) = open {
                self.open(p);
            }
            if ui.icon_button(Rect::new(SIDE + 10.0, 9.0, 32.0, 28.0), "compose") {
                self.create();
            }
            if ui.icon_toggle(Rect::new(b.w - 44.0, 9.0, 32.0, 28.0), "trash", false, self.cur.is_some()) {
                self.confirm = true;
            }
            if self.cur.is_some() {
                self.area.ui(ui, Rect::new(SIDE + 1.0, 46.0, main.w - 1.0, b.h - 46.0), (28.0, 10.0), "note");
                if std::mem::take(&mut self.area.changed) {
                    self.save_at = Some(ui.inp.time + 0.8);
                }
            } else {
                ui.label(main, "No note selected", &TextStyle::new(20.0, th.text3), Align::Center);
            }
            ui.drag_area(Rect::new(0.0, 0.0, b.w, 46.0));
        });
        if let Some(t) = self.save_at {
            if ui.inp.time >= t {
                self.save();
            } else {
                ui.repaint_in(t - ui.inp.time + 0.01);
            }
        }
        if ask {
            if let Some(y) = crate::sys::ask(ui, "Move this note to the Bin?", "You can put it back from the Bin in Files.", "Delete", true) {
                self.confirm = false;
                if y {
                    self.delete();
                }
            }
        }
    }
}

pub fn run() -> Res {
    let mut n = Notes { list: vec![], cur: None, area: TextArea::new("", TextStyle::new(15.0, Color::BLACK).line_height(1.5)), q: String::new(), save_at: None, confirm: false };
    n.load();
    if let Some(p) = n.list.first().map(|n| n.path.clone()) {
        n.open(p);
    } else {
        n.create();
    }
    let mut o = client::WindowOptions::new("sienna-notes", "Notes", 820, 560);
    o.min = (520, 320);
    o.lights = (20, 23);
    client::run(o, |_| n)
}
