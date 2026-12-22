//! Text Editor.

use crate::Res;
use sienna_kit::{client, editor::TextArea, Align, Cmd, Look, Menu, MenuItem as M, Rect, Sym, TextStyle, Ui};
use std::path::{Path, PathBuf};

struct Ed {
    area: TextArea,
    path: Option<PathBuf>,
    dirty: bool,
    size: f32,
    mono: bool,
    wrap: bool,
    ask: Option<Ask>,
    name: String,
    find: Option<String>,
    miss: bool,
    status: Option<(String, f64)>,
    leave: bool,
    title: String,
}
#[derive(PartialEq, Clone, Copy)]
enum Ask {
    SaveAs { then_close: bool },
    Open,
    Close,
}

impl Ed {
    fn load(&mut self, p: &Path) -> Result<(), String> {
        let b = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
        if b.len() > 20_000_000 {
            return Err("That file is too big to edit here (over 20 MB).".into());
        }
        if b.contains(&0) {
            return Err("That isn't a text file.".into());
        }
        self.mono = !matches!(p.extension().and_then(|e| e.to_str()), Some("txt" | "rtf") | None);
        self.area.set_style(self.style());
        self.area.set_text(&String::from_utf8_lossy(&b).replace("\r\n", "\n"));
        self.path = Some(p.to_path_buf());
        self.dirty = false;
        Ok(())
    }
    fn style(&self) -> TextStyle {
        let s = TextStyle::new(self.size, sienna_kit::Color::BLACK).line_height(1.45);
        if self.mono { s.mono() } else { s }
    }
    fn save(&mut self) -> Result<(), String> {
        let p = self.path.clone().ok_or("no name")?;
        std::fs::write(&p, self.area.text()).map_err(|e| format!("{}: {e}", p.display()))?;
        self.dirty = false;
        Ok(())
    }
    fn act(&mut self, a: &str, ui: &mut Ui) {
        let now = ui.inp.time;
        match a {
            "new" => {
                let _ = sienna_kit::apps::spawn_str(&["sienna-apps", "editor"]);
            }
            "open" => {
                self.name = format!("{}/Documents/", sienna_kit::files::home().display());
                self.ask = Some(Ask::Open);
                ui.focus("name");
            }
            "save" if self.path.is_none() => self.act("save-as", ui),
            "save" => {
                let r = self.save();
                self.status = Some((r.err().unwrap_or_else(|| "Saved".into()), now));
            }
            "save-as" => {
                self.name = self.path.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| format!("{}/Documents/Untitled.txt", sienna_kit::files::home().display()));
                self.ask = Some(Ask::SaveAs { then_close: false });
                ui.focus("name");
            }
            "undo" | "edit.undo" => self.area.undo(),
            "redo" | "edit.redo" => self.area.redo(),
            "find" => {
                self.find = Some(self.area.selected().unwrap_or_default());
                ui.focus("find");
            }
            "find-next" => {
                if let Some(f) = self.find.clone() {
                    self.miss = !self.area.find_next(&f);
                }
            }
            "bigger" => self.size = (self.size + 1.0).min(40.0),
            "smaller" => self.size = (self.size - 1.0).max(9.0),
            "mono" => self.mono = !self.mono,
            "wrap" => {
                self.wrap = !self.wrap;
                self.area.set_wrap(self.wrap);
            }
            _ => {}
        }
        self.area.set_style(self.style());
    }
}

impl client::App for Ed {
    fn drops(&self) -> client::Drops {
        client::Drops::Open("editor")
    }
    fn menus(&self) -> Vec<Menu> {
        let mut e = Menu::edit();
        e.items.extend([M::sep(), M::key("find", "Find…", "Ctrl+F"), M::key("find-next", "Find Next", "Ctrl+G")]);
        vec![
            Menu::new("File", vec![M::key("new", "New", "Ctrl+N"), M::key("open", "Open…", "Ctrl+O"), M::sep(), M::key("save", "Save", "Ctrl+S"), M::key("save-as", "Save As…", "Ctrl+Shift+S")]),
            e,
            Menu::new("View", vec![M::key("bigger", "Bigger Text", "Ctrl++"), M::key("smaller", "Smaller Text", "Ctrl+-"), M::sep(), M::new("mono", "Fixed-Width Font").check(self.mono), M::new("wrap", "Wrap Lines").check(self.wrap)]),
        ]
    }
    fn closing(&mut self) -> bool {
        if self.dirty && !self.leave {
            self.ask = Some(Ask::Close);
            return false;
        }
        true
    }
    fn ui(&mut self, ui: &mut Ui) {
        for a in ui.take_menu() {
            self.act(&a, ui);
        }
        let b = ui.bounds();
        let th = ui.th;
        let bar = Rect::new(0.0, 0.0, b.w, 44.0);
        let foot = Rect::new(0.0, b.h - 24.0, b.w, 24.0);
        let name = self.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Untitled".into());
        let t = if self.dirty { format!("{name} — Edited") } else { name.clone() };
        if t != self.title {
            self.title = t.clone();
            ui.cmd(Cmd::Title(t.clone()));
        }
        let open = self.ask.is_some();
        ui.enable(!open, |ui| {
            ui.cv.rect(b, th.content);
            crate::sys::toolbar(ui, bar);
            ui.label(Rect::new(140.0, 0.0, b.w - 280.0, 44.0), &t, &TextStyle::new(13.5, th.text).semibold(), Align::Center);
            for (i, (s, a)) in [("folder", "open"), ("download", "save"), ("search", "find")].iter().enumerate() {
                if ui.icon_button(Rect::new(b.w - 112.0 + i as f32 * 34.0, 8.0, 32.0, 28.0), s) {
                    self.act(a, ui);
                }
            }
            ui.drag_area(bar);
            let mut top = 44.0;
            if self.find.is_some() {
                let r = Rect::new(0.0, 44.0, b.w, 40.0);
                ui.cv.rect(r, th.toolbar);
                ui.hline(0.0, r.bottom(), b.w);
                let mut f = self.find.clone().unwrap();
                let q = ui.search(Rect::new(12.0, 50.0, (b.w - 200.0).min(360.0), 28.0), "find", &mut f, "Find");
                self.find = Some(f);
                if q.submitted || ui.button(Rect::new(b.w - 160.0, 51.0, 70.0, 26.0), "Next") {
                    self.act("find-next", ui);
                }
                if ui.button(Rect::new(b.w - 82.0, 51.0, 70.0, 26.0), "Done") || q.cancelled {
                    self.find = None;
                    self.area.focus();
                }
                if self.miss {
                    ui.label(Rect::new(380.0f32.min(b.w - 260.0), 44.0, 90.0, 40.0), "Not found", &TextStyle::new(12.0, th.red), Align::Left);
                }
                top += 40.0;
            }
            self.area.ui(ui, Rect::new(0.0, top, b.w, b.h - top - 24.0), (22.0, 16.0), "text");
            if std::mem::take(&mut self.area.changed) {
                self.dirty = true;
            }
            ui.cv.rect(foot, th.toolbar);
            ui.hline(0.0, foot.y, b.w);
            let (l, c) = self.area.position();
            ui.label(foot.inset_xy(12.0, 0.0), &format!("Line {l}, column {c}"), &TextStyle::new(11.5, th.text2), Align::Left);
            if let Some((s, at)) = &self.status {
                if ui.inp.time - at < 3.0 {
                    ui.label(foot.inset_xy(12.0, 0.0), s, &TextStyle::new(11.5, th.text2), Align::Right);
                    ui.repaint_in(3.0);
                }
            }
        });
        match self.ask {
            Some(Ask::Close) => {
                ui.cv.rect(b, sienna_kit::Color::black(0.22));
                let r = b.centered(400.0, 140.0);
                crate::sys::sheet(ui, r);
                ui.label(Rect::new(r.x + 20.0, r.y + 16.0, r.w - 40.0, 24.0), &format!("Save changes to \"{name}\"?"), &TextStyle::new(14.5, th.text).semibold(), Align::Left);
                ui.label(Rect::new(r.x + 20.0, r.y + 42.0, r.w - 40.0, 20.0), "Your changes will be lost if you don't save them.", &TextStyle::new(12.5, th.text2), Align::Left);
                let y = r.bottom() - 44.0;
                if ui.button_look(Rect::new(r.x + 20.0, y, 100.0, 28.0), "Don't Save", Look::Danger, true) {
                    self.leave = true;
                    ui.cmd(Cmd::Close);
                }
                if ui.button(Rect::new(r.right() - 196.0, y, 84.0, 28.0), "Cancel") || ui.key_sym(Sym::Escape) {
                    self.ask = None;
                }
                if ui.primary(Rect::new(r.right() - 104.0, y, 84.0, 28.0), "Save") || ui.key_sym(Sym::Enter) {
                    if self.path.is_some() {
                        match self.save() {
                            Ok(()) => ui.cmd(Cmd::Close),
                            Err(e) => self.status = Some((e, ui.inp.time)),
                        }
                        self.ask = None;
                    } else {
                        self.act("save-as", ui);
                        self.ask = Some(Ask::SaveAs { then_close: true });
                    }
                }
            }
            Some(a) => {
                ui.cv.rect(b, sienna_kit::Color::black(0.22));
                let r = b.centered(460.0, 140.0);
                crate::sys::sheet(ui, r);
                let opening = a == Ask::Open;
                ui.label(Rect::new(r.x + 20.0, r.y + 14.0, r.w - 40.0, 24.0), if opening { "Open a file" } else { "Save as" }, &TextStyle::new(14.5, th.text).semibold(), Align::Left);
                let f = ui.field(Rect::new(r.x + 20.0, r.y + 46.0, r.w - 40.0, 30.0), "name", &mut self.name, "/home/…");
                let y = r.bottom() - 44.0;
                if ui.button(Rect::new(r.right() - 196.0, y, 84.0, 28.0), "Cancel") || f.cancelled || ui.key_sym(Sym::Escape) {
                    self.ask = None;
                    self.area.focus();
                }
                if ui.primary(Rect::new(r.right() - 104.0, y, 84.0, 28.0), if opening { "Open" } else { "Save" }) || f.submitted {
                    let home = sienna_kit::files::home().display().to_string();
                    let p = PathBuf::from(self.name.trim().replacen('~', &home, 1));
                    let r = if opening {
                        if self.dirty || self.path.is_some() {
                            sienna_kit::apps::spawn_str(&["sienna-apps", "editor", &p.to_string_lossy()]).map_err(|e| e.to_string())
                        } else {
                            self.load(&p)
                        }
                    } else {
                        self.path = Some(p);
                        self.save()
                    };
                    match r {
                        Ok(()) => {
                            if a == (Ask::SaveAs { then_close: true }) {
                                ui.cmd(Cmd::Close);
                            }
                            self.status = Some((if opening { "Opened" } else { "Saved" }.into(), ui.inp.time));
                        }
                        Err(e) => self.status = Some((e, ui.inp.time)),
                    }
                    self.ask = None;
                    self.area.focus();
                }
            }
            None => {}
        }
    }
}

pub fn run(args: Vec<String>) -> Res {
    let mut e = Ed {
        area: TextArea::new("", TextStyle::new(14.0, sienna_kit::Color::BLACK).line_height(1.45)),
        path: None,
        dirty: false,
        size: 14.0,
        mono: false,
        wrap: true,
        ask: None,
        name: String::new(),
        find: None,
        miss: false,
        status: None,
        leave: false,
        title: String::new(),
    };
    if let Some(p) = args.first() {
        let p = PathBuf::from(p);
        if p.exists() {
            if let Err(m) = e.load(&p) {
                crate::sys::notify("Can't open that", &m, "sienna-editor");
                return Err(m.into());
            }
        } else {
            e.path = Some(p);
        }
    }
    let mut o = client::WindowOptions::new("sienna-editor", "Untitled", 720, 560);
    o.min = (420, 260);
    o.lights = (20, 22);
    client::run(o, |_| e)
}
