//! Photos: a grid of your pictures, and a viewer with zoom.

use crate::{sys, Res};
use sienna_kit::{client, files, Align, Cmd, Color, Cursor, Image, Menu, MenuItem as M, Rect, Sym, TextStyle, Ui};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver, Sender};

struct Photos {
    all: Vec<PathBuf>,
    thumbs: HashMap<PathBuf, Option<Rc<Image>>>,
    queue: usize,
    tx: Sender<(PathBuf, Option<Image>, bool)>,
    rx: Receiver<(PathBuf, Option<Image>, bool)>,
    waker: client::Waker,
    open: Option<usize>,
    img: Option<(PathBuf, Option<Rc<Image>>)>,
    turn: u8,
    zoom: f32,
    pan: (f32, f32),
    fit: bool,
    confirm: bool,
    title: String,
    show: bool,
    next_at: f64,
    drag0: (f32, f32),
}

fn is_pic(p: &Path) -> bool {
    matches!(p.extension().map(|e| e.to_string_lossy().to_lowercase()).as_deref(), Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico"))
}

fn collect(d: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
        let p = e.path();
        if e.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        if p.is_dir() && depth < 5 {
            collect(&p, depth + 1, out);
        } else if is_pic(&p) {
            out.push(p);
        }
    }
}

fn rotate(i: &Image, q: u8) -> Image {
    let mut o = i.clone();
    for _ in 0..q % 4 {
        let mut n = Image::new(o.h, o.w);
        for y in 0..o.h {
            for x in 0..o.w {
                n.px[x * n.w + (o.h - 1 - y)] = o.px[y * o.w + x];
            }
        }
        o = n;
    }
    o
}

impl Photos {
    fn load(&mut self, p: PathBuf, small: bool) {
        let (tx, w) = (self.tx.clone(), self.waker.clone());
        if small {
            self.queue += 1;
        }
        std::thread::spawn(move || {
            let i = Image::load(&p).map(|i| {
                let max = if small { 320.0 } else { 3000.0 };
                let k = max / i.w.max(i.h) as f32;
                if k < 1.0 { i.resized(((i.w as f32 * k) as usize).max(1), ((i.h as f32 * k) as usize).max(1)) } else { i }
            });
            let _ = tx.send((p, i, small));
            w.wake();
        });
    }
    fn show(&mut self, i: usize) {
        if self.all.is_empty() {
            self.open = None;
            return;
        }
        let i = i.min(self.all.len() - 1);
        self.open = Some(i);
        self.turn = 0;
        self.fit = true;
        self.pan = (0.0, 0.0);
        let p = self.all[i].clone();
        self.img = None;
        self.load(p, false);
    }
    fn step(&mut self, d: i32) {
        if let Some(i) = self.open {
            let n = self.all.len() as i32;
            self.show((i as i32 + d).rem_euclid(n.max(1)) as usize);
        }
    }
    fn act(&mut self, a: &str) {
        let cur = self.open.and_then(|i| self.all.get(i)).cloned();
        match a {
            "next" => self.step(1),
            "prev" => self.step(-1),
            "back" => {
                self.open = None;
                self.show = false;
            }
            "in" => {
                self.fit = false;
                self.zoom = (self.zoom * 1.25).min(16.0);
            }
            "out" => {
                self.fit = false;
                self.zoom = (self.zoom / 1.25).max(0.05);
            }
            "fit" => self.fit = true,
            "real" => {
                self.fit = false;
                self.zoom = 1.0;
                self.pan = (0.0, 0.0);
            }
            "turn" => {
                self.turn = (self.turn + 1) % 4;
                if let Some((_, Some(i))) = &mut self.img {
                    *i = Rc::new(rotate(i, 1));
                }
            }
            "wall" => {
                if let Some(p) = cur {
                    let p = p.to_string_lossy().into_owned();
                    sienna_kit::Settings::change(|s| s.wallpaper = p);
                }
            }
            "delete" => self.confirm = cur.is_some(),
            "slides" => {
                self.show = !self.show;
                if self.open.is_none() {
                    self.show(0);
                }
            }
            _ => {}
        }
    }
}

impl client::App for Photos {
    fn drops(&self) -> client::Drops {
        client::Drops::Open("photos")
    }
    fn menus(&self) -> Vec<Menu> {
        let on = self.open.is_some();
        vec![
            Menu::new("Image", vec![M::key("turn", "Rotate", "Ctrl+R").enable(on), M::new("wall", "Set as Wallpaper").enable(on), M::sep(), M::key("delete", "Move to Bin", "Delete").enable(on)]),
            Menu::new("View", vec![M::key("in", "Zoom In", "Ctrl++").enable(on), M::key("out", "Zoom Out", "Ctrl+-").enable(on), M::key("real", "Actual Size", "Ctrl+1").enable(on), M::key("fit", "Zoom to Fit", "Ctrl+0").enable(on), M::sep(), M::new("slides", "Slideshow").check(self.show)]),
        ]
    }
    fn ui(&mut self, ui: &mut Ui) {
        while let Ok((p, i, small)) = self.rx.try_recv() {
            if small {
                self.queue -= 1;
                self.thumbs.insert(p, i.map(Rc::new));
            } else {
                let i = i.map(|i| Rc::new(if self.turn > 0 { rotate(&i, self.turn) } else { i }));
                self.img = Some((p, i));
            }
        }
        for a in ui.take_menu() {
            self.act(&a);
        }
        let b = ui.bounds();
        let th = ui.th;
        let t = match self.open.and_then(|i| self.all.get(i)) {
            Some(p) => p.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            None => "Photos".into(),
        };
        if t != self.title {
            self.title = t.clone();
            ui.cmd(Cmd::Title(t.clone()));
        }
        let ask = self.confirm;
        ui.enable(!ask, |ui| {
            let bar = Rect::new(0.0, 0.0, b.w, 48.0);
            if let Some(i) = self.open {
                let body = Rect::new(0.0, 48.0, b.w, b.h - 48.0);
                ui.cv.rect(b, if th.dark { Color::hex(0x141416) } else { Color::hex(0xe9e9ec) });
                for (s, a) in [(Sym::Right, "next"), (Sym::Left, "prev"), (Sym::Escape, "back"), (Sym::Char(' '), "next"), (Sym::Char('+'), "in"), (Sym::Char('='), "in"), (Sym::Char('-'), "out")] {
                    if ui.key_sym(s) {
                        self.act(a);
                    }
                }
                let img = self.img.as_ref().filter(|x| self.all.get(i) == Some(&x.0)).and_then(|x| x.1.clone());
                match (&img, &self.img) {
                    (Some(im), _) => {
                        let fit = ((body.w - 24.0) / im.w as f32).min((body.h - 24.0) / im.h as f32).min(1.0);
                        if self.fit {
                            self.zoom = fit;
                            self.pan = (0.0, 0.0);
                        }
                        let wheel = if ui.hovering(body) { ui.inp.scroll.1 } else { 0.0 };
                        if wheel != 0.0 {
                            let old = self.zoom;
                            self.fit = false;
                            self.zoom = (self.zoom * (1.0 - wheel / 400.0).clamp(0.6, 1.6)).clamp(fit.min(0.05), 16.0);
                            // Zoom around the pointer.
                            let m = ui.mouse();
                            let (dx, dy) = (m.0 - body.cx() - self.pan.0, m.1 - body.cy() - self.pan.1);
                            let k = self.zoom / old - 1.0;
                            self.pan.0 -= dx * k;
                            self.pan.1 -= dy * k;
                        }
                        let (w, h) = (im.w as f32 * self.zoom, im.h as f32 * self.zoom);
                        let resp = ui.interact(sienna_kit::ui::hash_id("pic"), body);
                        if resp.pressed {
                            self.drag0 = self.pan;
                            if resp.double {
                                if self.fit { self.act("real") } else { self.act("fit") }
                            }
                        }
                        if resp.held && !self.fit {
                            self.pan = (self.drag0.0 + resp.drag.0, self.drag0.1 + resp.drag.1);
                            ui.mem.cursor = Cursor::Grab;
                        }
                        let (mx, my) = (((w - body.w) / 2.0).max(0.0) + 40.0, ((h - body.h) / 2.0).max(0.0) + 40.0);
                        self.pan = (self.pan.0.clamp(-mx, mx), self.pan.1.clamp(-my, my));
                        let r = Rect::new((body.cx() - w / 2.0 + self.pan.0).round(), (body.cy() - h / 2.0 + self.pan.1).round(), w, h);
                        ui.clip(body, |ui| {
                            ui.cv.shadow(r.offset(0.0, 3.0), 2.0, 18.0, Color::black(0.28));
                            if self.zoom < 0.6 {
                                // Shrinking a lot looks better through a proper resize.
                                let s = ui.cv.scale;
                                let key = PathBuf::from(format!("@{}-{}x{}-{}", self.all[i].display(), (w * s) as u32, (h * s) as u32, self.turn));
                                let small = self.thumbs.entry(key).or_insert_with(|| Some(Rc::new(im.resized(((w * s) as usize).max(1), ((h * s) as usize).max(1))))).clone().unwrap();
                                ui.cv.image(&small, r, 0.0, 1.0);
                            } else {
                                ui.cv.image(im, r, 0.0, 1.0);
                            }
                        });
                        if self.show {
                            if self.next_at < ui.inp.time {
                                if self.next_at > 0.0 {
                                    self.step(1);
                                }
                                self.next_at = ui.inp.time + 3.5;
                            }
                            ui.repaint_in(0.2);
                        } else {
                            self.next_at = 0.0;
                        }
                    }
                    (None, Some((p, None))) if self.all.get(i) == Some(p) => ui.label(body, "This picture can't be shown", &TextStyle::new(17.0, th.text2), Align::Center),
                    _ => ui.spinner(body.centered(32.0, 32.0)),
                }
                sys::toolbar(ui, bar);
                if ui.icon_button(Rect::new(88.0, 10.0, 30.0, 28.0), "grid") {
                    self.act("back");
                }
                if ui.icon_button(Rect::new(126.0, 10.0, 28.0, 28.0), "chevron-left") {
                    self.act("prev");
                }
                if ui.icon_button(Rect::new(156.0, 10.0, 28.0, 28.0), "chevron-right") {
                    self.act("next");
                }
                ui.label(Rect::new(200.0, 0.0, b.w - 400.0, 48.0), &t, &TextStyle::new(13.5, th.text).semibold(), Align::Center);
                for (n, (s, a)) in [("trash", "delete"), ("restart", "turn"), ("plus", "in"), ("minus", "out"), (if self.show { "pause" } else { "play" }, "slides")].iter().enumerate() {
                    if ui.icon_button(Rect::new(b.w - 42.0 - n as f32 * 34.0, 10.0, 30.0, 28.0), s) {
                        self.act(a);
                    }
                }
            } else {
                ui.cv.rect(b, th.content);
                let n = self.all.len();
                let a = Rect::new(0.0, 48.0, b.w, b.h - 48.0);
                let cols = ((a.w / 170.0) as usize).max(2);
                let c = (a.w - 8.0) / cols as f32;
                let mut pick = None;
                let mut want = vec![];
                ui.scroll(a, "grid", n.div_ceil(cols) as f32 * c + 12.0, |ui, v| {
                    let first = (v.y / c).floor().max(0.0) as usize * cols;
                    for i in first..(((v.bottom() / c).ceil() as usize) * cols).min(n) {
                        let r = Rect::new(4.0 + (i % cols) as f32 * c, 6.0 + (i / cols) as f32 * c, c, c).inset(3.0);
                        ui.cv.fill(r, 6.0, th.hover);
                        match self.thumbs.get(&self.all[i]) {
                            Some(Some(t)) => {
                                // Fill the square, cropping the longer side.
                                let k = (r.w / t.w as f32).max(r.h / t.h as f32);
                                ui.clip(r, |ui| ui.cv.image(t, r.centered(t.w as f32 * k, t.h as f32 * k), 0.0, 1.0));
                            }
                            Some(None) => ui.cv.symbol("photo", r.centered(30.0, 30.0), th.text3, 1.0),
                            None => want.push(self.all[i].clone()),
                        }
                        let resp = ui.interact(sienna_kit::ui::hash_id(("t", i)), r);
                        if resp.hovered {
                            ui.cv.stroke(r, 6.0, 2.5, th.accent);
                        }
                        if resp.clicked {
                            pick = Some(i);
                        }
                    }
                });
                for p in want {
                    if self.queue >= 6 {
                        break;
                    }
                    self.thumbs.insert(p.clone(), None);
                    self.load(p, true);
                }
                if n == 0 {
                    ui.cv.symbol("photo", Rect::new(b.cx() - 30.0, b.cy() - 60.0, 60.0, 60.0), th.text3, 0.8);
                    ui.label(Rect::new(0.0, b.cy() + 10.0, b.w, 26.0), "No pictures yet", &TextStyle::new(18.0, th.text2).semibold(), Align::Center);
                    ui.label(Rect::new(0.0, b.cy() + 38.0, b.w, 22.0), "Pictures you save in the Pictures folder show up here.", &TextStyle::new(13.0, th.text2), Align::Center);
                }
                sys::toolbar(ui, bar);
                ui.label(bar, "Photos", &TextStyle::new(14.5, th.text).semibold(), Align::Center);
                ui.label(bar.inset_xy(16.0, 0.0), &format!("{n} picture{}", if n == 1 { "" } else { "s" }), &TextStyle::new(12.0, th.text2), Align::Right);
                if let Some(i) = pick {
                    self.show(i);
                }
            }
            ui.drag_area(bar);
        });
        if ask {
            if let Some(y) = sys::ask(ui, "Move this picture to the Bin?", "You can put it back from the Bin in Files.", "Move to Bin", true) {
                self.confirm = false;
                if let (true, Some(i)) = (y, self.open) {
                    let p = self.all.remove(i);
                    let _ = files::trash(&p);
                    self.show(i);
                }
            }
        }
    }
}

pub fn run(args: Vec<String>) -> Res {
    let mut all = vec![];
    let mut open = None;
    match args.first().map(PathBuf::from) {
        Some(p) if p.is_file() => {
            // Opened from Files: browse the pictures next to it.
            for e in std::fs::read_dir(p.parent().unwrap_or(Path::new("/"))).into_iter().flatten().flatten() {
                if is_pic(&e.path()) {
                    all.push(e.path());
                }
            }
            all.sort();
            if !all.contains(&p) {
                all.insert(0, p.clone());
            }
            open = all.iter().position(|x| *x == p);
        }
        _ => {
            collect(&files::home().join("Pictures"), 0, &mut all);
            all.sort_by_key(|p| std::cmp::Reverse(std::fs::metadata(p).and_then(|m| m.modified()).ok()));
        }
    }
    let mut o = client::WindowOptions::new("sienna-photos", "Photos", 900, 620);
    o.min = (520, 360);
    o.lights = (20, 24);
    client::run(o, |waker| {
        let (tx, rx) = channel();
        let mut p = Photos { all, thumbs: HashMap::new(), queue: 0, tx, rx, waker, open: None, img: None, turn: 0, zoom: 1.0, pan: (0.0, 0.0), fit: true, confirm: false, title: String::new(), show: false, next_at: 0.0, drag0: (0.0, 0.0) };
        if let Some(i) = open {
            p.show(i);
        }
        p
    })
}
