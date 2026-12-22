//! Paint: brush, shapes, fill, undo, and saving as PNG.

use crate::{sys, Res};
use sienna_kit::{client, files, Align, Canvas, Cmd, Color, Cursor, Image, Menu, MenuItem as M, Rect, Sym, TextStyle, Ui};
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq)]
enum Tool {
    Brush,
    Eraser,
    Line,
    Box,
    Oval,
    Fill,
    Pick,
}
const TOOLS: [(Tool, &str, &str); 7] = [(Tool::Brush, "brush", "Brush"), (Tool::Eraser, "xmark", "Eraser"), (Tool::Line, "minus", "Line"), (Tool::Box, "stop", "Box"), (Tool::Oval, "record", "Oval"), (Tool::Fill, "contrast", "Fill"), (Tool::Pick, "search", "Pick colour")];
const COLORS: [u32; 18] = [0x000000, 0x48484a, 0x8e8e93, 0xffffff, 0xff3b30, 0xff9500, 0xffcc00, 0x34c759, 0x00c7be, 0x30b0c7, 0x007aff, 0x5856d6, 0xaf52de, 0xff2d55, 0xa2845e, 0xb5532f, 0x1b4d3e, 0xffd9b3];

struct Paint {
    img: Image,
    undo: Vec<Image>,
    redo: Vec<Image>,
    tool: Tool,
    color: Color,
    size: f32,
    filled: bool,
    from: Option<(f32, f32)>,
    last: (f32, f32),
    before: Option<Image>,
    path: Option<PathBuf>,
    dirty: bool,
    note: Option<(String, f64)>,
    ask: bool,
    leave: bool,
}

impl Paint {
    fn snap(&mut self) {
        self.undo.push(self.img.clone());
        if self.undo.len() > 30 {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.dirty = true;
    }
    fn fill(&mut self, x: usize, y: usize) {
        let (w, h) = (self.img.w, self.img.h);
        let (old, new) = (self.img.px[y * w + x], self.color.pack());
        if old == new {
            return;
        }
        let near = |p: u32| p.to_le_bytes().iter().zip(old.to_le_bytes()).all(|(a, b)| a.abs_diff(b) < 24);
        let mut st = vec![(x, y)];
        let mut seen = vec![false; w * h];
        while let Some((x, y)) = st.pop() {
            if seen[y * w + x] || !near(self.img.px[y * w + x]) {
                continue;
            }
            let (mut a, mut b) = (x, x);
            while a > 0 && !seen[y * w + a - 1] && near(self.img.px[y * w + a - 1]) {
                a -= 1;
            }
            while b + 1 < w && !seen[y * w + b + 1] && near(self.img.px[y * w + b + 1]) {
                b += 1;
            }
            for i in a..=b {
                seen[y * w + i] = true;
                self.img.px[y * w + i] = new;
                if y > 0 {
                    st.push((i, y - 1));
                }
                if y + 1 < h {
                    st.push((i, y + 1));
                }
            }
        }
    }
    fn save(&mut self, now: f64) {
        let p = self.path.clone().unwrap_or_else(|| files::free_name(&files::home().join("Pictures"), "Painting.png"));
        let _ = std::fs::create_dir_all(p.parent().unwrap());
        match self.img.save_png(&p) {
            Ok(()) => {
                self.note = Some((format!("Saved as {}", p.file_name().unwrap_or_default().to_string_lossy()), now));
                self.path = Some(p);
                self.dirty = false;
            }
            Err(e) => self.note = Some((format!("Couldn't save: {e}"), now)),
        }
    }
    fn act(&mut self, a: &str, now: f64) {
        match a {
            "new" => {
                self.snap();
                self.img.px.fill(u32::MAX);
            }
            "save" => self.save(now),
            "undo" | "edit.undo" => {
                if let Some(i) = self.undo.pop() {
                    self.redo.push(std::mem::replace(&mut self.img, i));
                }
            }
            "redo" | "edit.redo" => {
                if let Some(i) = self.redo.pop() {
                    self.undo.push(std::mem::replace(&mut self.img, i));
                }
            }
            "filled" => self.filled = !self.filled,
            _ => {}
        }
    }
}

impl client::App for Paint {
    fn drops(&self) -> client::Drops {
        client::Drops::Open("paint")
    }
    fn menus(&self) -> Vec<Menu> {
        vec![Menu::new("File", vec![M::key("save", "Save", "Ctrl+S"), M::sep(), M::new("new", "Clear Picture")]), Menu::new("Edit", vec![M::key("undo", "Undo", "Ctrl+Z").enable(!self.undo.is_empty()), M::key("redo", "Redo", "Ctrl+Shift+Z").enable(!self.redo.is_empty()), M::sep(), M::new("filled", "Fill Shapes").check(self.filled)])]
    }
    fn closing(&mut self) -> bool {
        if self.dirty && !self.leave {
            self.ask = true;
            return false;
        }
        true
    }
    fn ui(&mut self, ui: &mut Ui) {
        let now = ui.inp.time;
        for a in ui.take_menu() {
            self.act(&a, now);
        }
        let b = ui.bounds();
        let th = ui.th;
        let ask = self.ask;
        ui.enable(!ask, |ui| {
            ui.cv.rect(b, if th.dark { Color::hex(0x1a1a1c) } else { Color::hex(0xdcdce0) });
            let bar = Rect::new(0.0, 0.0, b.w, 48.0);
            sys::toolbar(ui, bar);
            for (i, (t, s, _)) in TOOLS.iter().enumerate() {
                if ui.icon_toggle(Rect::new(92.0 + i as f32 * 36.0, 10.0, 32.0, 28.0), s, self.tool == *t, true) {
                    self.tool = *t;
                }
            }
            let x = 92.0 + TOOLS.len() as f32 * 36.0 + 14.0;
            ui.slider(Rect::new(x, 12.0, 110.0, 24.0), "size", &mut self.size, 1.0, 60.0);
            ui.label(Rect::new(x + 118.0, 0.0, 40.0, 48.0), &format!("{:.0} px", self.size), &TextStyle::new(11.5, th.text2), Align::Left);
            for (i, (s, a, on)) in [("undo", "undo", !self.undo.is_empty()), ("redo", "redo", !self.redo.is_empty()), ("download", "save", true)].iter().enumerate() {
                if ui.icon_toggle(Rect::new(b.w - 118.0 + i as f32 * 36.0, 10.0, 32.0, 28.0), s, false, *on) {
                    self.act(a, now);
                }
            }
            ui.drag_area(bar);
            // Colours down the left side
            let pal = Rect::new(0.0, 48.0, 62.0, b.h - 48.0);
            ui.cv.rect(pal, th.toolbar);
            ui.vline(62.0, 48.0, pal.h);
            ui.cv.fill(Rect::new(13.0, 58.0, 36.0, 36.0), 9.0, self.color);
            ui.cv.stroke(Rect::new(13.0, 58.0, 36.0, 36.0), 9.0, 1.0, th.text3);
            for (i, c) in COLORS.iter().enumerate() {
                let (cx, cy) = (19.0 + (i % 2) as f32 * 24.0, 118.0 + (i / 2) as f32 * 25.0);
                let c = Color::hex(*c);
                ui.cv.circle(cx, cy, 9.5, c);
                ui.cv.stroke(Rect::new(cx - 9.5, cy - 9.5, 19.0, 19.0), 9.5, 0.7, th.text3);
                if c == self.color {
                    ui.cv.stroke(Rect::new(cx - 12.0, cy - 12.0, 24.0, 24.0), 12.0, 2.0, th.accent);
                }
                if ui.interact(sienna_kit::ui::hash_id(("c", i)), Rect::new(cx - 12.0, cy - 12.0, 24.0, 24.0)).pressed {
                    self.color = c;
                    if self.tool == Tool::Eraser {
                        self.tool = Tool::Brush;
                    }
                }
            }
            // The picture
            let area = Rect::new(62.0, 48.0, b.w - 62.0, b.h - 48.0);
            let k = ((area.w - 40.0) / self.img.w as f32).min((area.h - 40.0) / self.img.h as f32).min(1.0);
            let page = area.centered(self.img.w as f32 * k, self.img.h as f32 * k);
            let page = Rect::new(page.x.round(), page.y.round(), page.w, page.h);
            let resp = ui.interact(sienna_kit::ui::hash_id("page"), area);
            let m = ui.mouse();
            let p = ((m.0 - page.x) / k, (m.1 - page.y) / k);
            let inside = p.0 >= 0.0 && p.1 >= 0.0 && p.0 < self.img.w as f32 && p.1 < self.img.h as f32;
            if ui.hovering(area) {
                ui.mem.cursor = Cursor::Cross;
            }
            let ink = if self.tool == Tool::Eraser { Color::WHITE } else { self.color };
            let (size, filled, tool) = (self.size, self.filled, self.tool);
            if resp.pressed && inside {
                match tool {
                    Tool::Pick => {
                        let [b, g, r, _] = self.img.px[p.1 as usize * self.img.w + p.0 as usize].to_le_bytes();
                        self.color = Color::hex((r as u32) << 16 | (g as u32) << 8 | b as u32);
                        self.tool = Tool::Brush;
                    }
                    Tool::Fill => {
                        self.snap();
                        self.fill(p.0 as usize, p.1 as usize);
                    }
                    _ => {
                        self.snap();
                        self.from = Some(p);
                        self.last = p;
                        if matches!(tool, Tool::Line | Tool::Box | Tool::Oval) {
                            self.before = Some(self.img.clone());
                        } else {
                            Canvas::on_image(&mut self.img, 1.0).circle(p.0, p.1, size / 2.0, ink);
                        }
                    }
                }
            }
            if let (Some(f), true) = (self.from, resp.held) {
                let square = ui.inp.mods.shift;
                match tool {
                    Tool::Brush | Tool::Eraser => {
                        let l = self.last;
                        Canvas::on_image(&mut self.img, 1.0).line(l.0, l.1, p.0, p.1, size, ink);
                        self.last = p;
                    }
                    _ => {
                        if let Some(o) = &self.before {
                            self.img = o.clone();
                        }
                        let mut cv = Canvas::on_image(&mut self.img, 1.0);
                        let (mut w, mut h) = ((p.0 - f.0).abs(), (p.1 - f.1).abs());
                        if square {
                            w = w.max(h);
                            h = w;
                        }
                        let r = Rect::new(if p.0 < f.0 { f.0 - w } else { f.0 }, if p.1 < f.1 { f.1 - h } else { f.1 }, w, h);
                        match tool {
                            Tool::Line => cv.line(f.0, f.1, p.0, p.1, size, ink),
                            Tool::Box if filled => cv.fill(r, 0.0, ink),
                            Tool::Box => cv.stroke(r, 0.0, size, ink),
                            _ => {
                                if let Some(o) = tiny_oval(r) {
                                    if filled { cv.fill_path(&o, ink) } else { cv.stroke_path(&o, size, ink) }
                                }
                            }
                        }
                    }
                }
            } else if !resp.held {
                self.from = None;
                self.before = None;
            }
            ui.cv.shadow(page.offset(0.0, 3.0), 2.0, 18.0, Color::black(0.30));
            ui.cv.image(&self.img, page, 0.0, 1.0);
            if inside && ui.hovering(area) && matches!(tool, Tool::Brush | Tool::Eraser) {
                let r = (size * k / 2.0).max(1.5);
                ui.cv.stroke(Rect::new(m.0 - r, m.1 - r, r * 2.0, r * 2.0), r, 1.0, Color::rgba(0.5, 0.5, 0.5, 0.9));
            }
            if ui.key_sym(Sym::Escape) {
                self.tool = Tool::Brush;
            }
            if let Some((n, at)) = &self.note {
                if now - at < 3.0 {
                    let r = Rect::new(area.cx() - 140.0, b.h - 46.0, 280.0, 30.0);
                    ui.cv.fill(r, 15.0, Color::black(0.72));
                    ui.label(r, n, &TextStyle::new(13.0, Color::WHITE).medium(), Align::Center);
                    ui.repaint_in(3.0);
                }
            }
        });
        if ask {
            if let Some(y) = sys::ask(ui, "Close without saving?", "Your picture has changes that aren't saved. They'll be lost if you close it now.", "Close", true) {
                self.ask = false;
                if y {
                    self.leave = true;
                    ui.cmd(Cmd::Close);
                }
            }
        }
    }
}

fn tiny_oval(r: Rect) -> Option<tiny_skia::Path> {
    tiny_skia::PathBuilder::from_oval(tiny_skia::Rect::from_xywh(r.x, r.y, r.w.max(0.5), r.h.max(0.5))?)
}

pub fn run(args: Vec<String>) -> Res {
    let path = args.first().map(PathBuf::from).filter(|p| p.exists());
    let img = path.as_ref().and_then(|p| Image::load(p)).unwrap_or_else(|| {
        let mut i = Image::new(960, 600);
        i.px.fill(u32::MAX);
        i
    });
    let mut o = client::WindowOptions::new("sienna-paint", "Paint", 980, 660);
    o.min = (660, 420);
    o.lights = (20, 24);
    client::run(o, |_| Paint { img, undo: vec![], redo: vec![], tool: Tool::Brush, color: Color::hex(0x007aff), size: 8.0, filled: false, from: None, last: (0.0, 0.0), before: None, path, dirty: false, note: None, ask: false, leave: false })
}
