//! Widgets. An app redraws its whole window from its state each time something
//! happens, and every widget call both draws and reports what the user did.

use crate::gfx::{Align, Canvas, Color, Image, Paint, Rect};
use crate::menu::MenuItem;
use crate::text::{self, TextStyle};
use crate::theme::Theme;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};

pub type Id = u64;

pub fn hash_id(s: impl Hash) -> Id {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

// ------------------------------------------------------------------- input

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub logo: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sym {
    Char(char),
    Enter,
    Escape,
    Backspace,
    Delete,
    Insert,
    Tab,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    F(u8),
    Other,
}

#[derive(Clone, Debug)]
pub struct Key {
    pub sym: Sym,
    pub text: Option<String>,
    pub mods: Mods,
}

impl Key {
    pub fn ctrl(&self, c: char) -> bool {
        (self.mods.ctrl || self.mods.logo) && !self.mods.alt && matches!(self.sym, Sym::Char(k) if k.eq_ignore_ascii_case(&c))
    }
}

#[derive(Clone, Debug, Default)]
pub struct Input {
    pub mouse: (f32, f32),
    /// Left, right, middle.
    pub down: [bool; 3],
    pub pressed: [bool; 3],
    pub released: [bool; 3],
    pub clicks: u32,
    pub scroll: (f32, f32),
    pub keys: Vec<Key>,
    pub mods: Mods,
    pub time: f64,
    pub active: bool,
    pub menu: Vec<String>,
    pub paste: Option<String>,
    /// Files let go over the window. The mouse is where that happened.
    pub dropped: Vec<String>,
    /// They should be copied, not moved.
    pub drop_copy: bool,
    /// Files are being dragged over the window at this moment.
    pub dragging: bool,
    /// Files that were picked up in this window and are still on their way.
    pub carrying: Vec<std::path::PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Cursor {
    #[default]
    Arrow,
    Text,
    Hand,
    ResizeH,
    ResizeV,
    Cross,
    Grab,
    Wait,
}

/// Things a widget asks the window to do.
#[derive(Clone, Debug)]
pub enum Cmd {
    MoveWindow,
    Zoom,
    Minimize,
    Close,
    Fullscreen,
    Copy(String),
    Paste,
    Menu { owner: Id, x: f32, y: f32, min_w: f32, items: Vec<MenuItem> },
    Title(String),
    /// Starts dragging files. `hold` is where the pointer is on the picture.
    Drag { files: Vec<std::path::PathBuf>, picture: Image, hold: (f32, f32) },
    Notify { title: String, body: String, icon: String },
}

#[derive(Default)]
struct Scroll {
    y: f32,
    target: f32,
    seen: f64,
    grab: Option<f32>,
    content: f32,
}

#[derive(Default, Clone)]
struct Edit {
    caret: usize,
    anchor: usize,
    view: f32,
    blink: f64,
    undo: Vec<(String, usize)>,
}

#[derive(Default)]
pub struct Memory {
    pub active: Option<Id>,
    pub focus: Option<Id>,
    pub cursor: Cursor,
    pub cmds: Vec<Cmd>,
    /// Which widget's menu was used, and the chosen item.
    pub menu_result: Option<(Id, String)>,
    pub menu_open: Option<Id>,
    pub repaint_in: Option<f64>,
    /// Text the user copied, most recent last known.
    pub drag_from: (f32, f32),
    scroll: HashMap<Id, Scroll>,
    edit: HashMap<Id, Edit>,
    anim: HashMap<Id, (f32, f64)>,
    /// Height of the last page laid out, for pages that measure themselves.
    page_h: f32,
    tab_order: Vec<Id>,
    tab_step: i32,
    prev_tabs: Vec<Id>,
}

impl Memory {
    pub fn begin(&mut self) {
        self.cursor = Cursor::Arrow;
        self.repaint_in = None;
        self.prev_tabs = std::mem::take(&mut self.tab_order);
    }
    pub fn end(&mut self, inp: &Input) {
        if !inp.down[0] && !inp.pressed[0] {
            self.active = None;
        }
        if self.tab_step != 0 && !self.tab_order.is_empty() {
            let n = self.tab_order.len() as i32;
            let cur = self.focus.and_then(|f| self.tab_order.iter().position(|t| *t == f));
            let next = match cur {
                Some(i) => (i as i32 + self.tab_step).rem_euclid(n),
                None => 0,
            };
            self.focus = Some(self.tab_order[next as usize]);
            self.select_all_next();
            self.repaint(0.0);
        }
        self.tab_step = 0;
    }
    fn select_all_next(&mut self) {
        if let Some(f) = self.focus {
            let e = self.edit.entry(f).or_default();
            e.anchor = 0;
            e.caret = usize::MAX;
        }
    }
    pub fn repaint(&mut self, secs: f64) {
        self.repaint_in = Some(self.repaint_in.map_or(secs, |r| r.min(secs)));
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Resp {
    pub hovered: bool,
    pub held: bool,
    pub pressed: bool,
    pub clicked: bool,
    pub double: bool,
    pub right: bool,
    pub drag: (f32, f32),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Normal,
    Primary,
    Danger,
    Plain,
}

#[derive(Clone, Copy, Default)]
pub struct FieldResp {
    pub changed: bool,
    pub submitted: bool,
    pub cancelled: bool,
    pub focused: bool,
}

pub struct Ui<'a, 'b> {
    pub cv: &'a mut Canvas<'b>,
    pub inp: &'a mut Input,
    pub mem: &'a mut Memory,
    pub th: Theme,
    pub size: (f32, f32),
    pub enabled: bool,
    off: (f32, f32),
}

impl<'a, 'b> Ui<'a, 'b> {
    pub fn new(cv: &'a mut Canvas<'b>, inp: &'a mut Input, mem: &'a mut Memory, th: Theme, size: (f32, f32)) -> Self {
        Self { cv, inp, mem, th, size, enabled: true, off: (0.0, 0.0) }
    }

    // -- basics
    pub fn bounds(&self) -> Rect {
        Rect::new(0.0, 0.0, self.size.0, self.size.1)
    }
    pub fn style(&self, size: f32) -> TextStyle {
        TextStyle::new(size, self.th.text)
    }
    pub fn style2(&self, size: f32) -> TextStyle {
        TextStyle::new(size, self.th.text2)
    }
    pub fn mouse(&self) -> (f32, f32) {
        (self.inp.mouse.0 - self.off.0, self.inp.mouse.1 - self.off.1)
    }
    pub fn hovering(&self, r: Rect) -> bool {
        let m = self.mouse();
        self.enabled && r.contains(m.0, m.1) && self.cv.clip_bounds().contains(m.0, m.1)
    }
    pub fn cmd(&mut self, c: Cmd) {
        self.mem.cmds.push(c);
    }
    pub fn repaint(&mut self) {
        self.mem.repaint(0.0);
    }
    pub fn repaint_in(&mut self, s: f64) {
        self.mem.repaint(s);
    }
    pub fn take_menu(&mut self) -> Vec<String> {
        std::mem::take(&mut self.inp.menu)
    }
    /// Takes a key press if it matches, so nothing else handles it.
    pub fn key(&mut self, f: impl Fn(&Key) -> bool) -> Option<Key> {
        if !self.enabled {
            return None;
        }
        let i = self.inp.keys.iter().position(f)?;
        Some(self.inp.keys.remove(i))
    }
    pub fn key_sym(&mut self, s: Sym) -> bool {
        self.key(|k| k.sym == s && !k.mods.ctrl && !k.mods.alt && !k.mods.logo).is_some()
    }

    pub fn clip<R>(&mut self, r: Rect, f: impl FnOnce(&mut Self) -> R) -> R {
        self.cv.save();
        self.cv.clip_rect(r);
        let v = f(self);
        self.cv.restore();
        v
    }
    pub fn at<R>(&mut self, dx: f32, dy: f32, f: impl FnOnce(&mut Self) -> R) -> R {
        self.cv.save();
        self.cv.translate(dx, dy);
        self.off.0 += dx;
        self.off.1 += dy;
        let v = f(self);
        self.off.0 -= dx;
        self.off.1 -= dy;
        self.cv.restore();
        v
    }
    /// Draws without reacting to the mouse or keyboard, e.g. behind a dialog.
    pub fn enable<R>(&mut self, on: bool, f: impl FnOnce(&mut Self) -> R) -> R {
        let was = self.enabled;
        self.enabled = was && on;
        let v = f(self);
        self.enabled = was;
        v
    }

    /// Follows a target value smoothly over time.
    pub fn animate(&mut self, id: Id, target: f32, speed: f32) -> f32 {
        let now = self.inp.time;
        let e = self.mem.anim.entry(id).or_insert((target, now));
        let dt = ((now - e.1) as f32).clamp(0.0, 0.05);
        e.1 = now;
        if (e.0 - target).abs() < 0.004 {
            e.0 = target;
            return target;
        }
        e.0 += (target - e.0) * (1.0 - (-dt.max(0.001) * speed).exp());
        let v = e.0;
        self.mem.repaint(0.0);
        v
    }

    pub fn interact(&mut self, id: Id, r: Rect) -> Resp {
        let mut out = Resp::default();
        let over = self.hovering(r);
        let free = self.mem.active.is_none() || self.mem.active == Some(id);
        out.hovered = over && free;
        if over && self.mem.active.is_none() {
            if self.inp.pressed[0] {
                self.mem.active = Some(id);
                self.mem.drag_from = self.inp.mouse;
                out.pressed = true;
                out.double = self.inp.clicks == 2;
            }
            out.right = self.inp.pressed[1];
        }
        if self.mem.active == Some(id) {
            out.held = self.inp.down[0];
            out.drag = (self.inp.mouse.0 - self.mem.drag_from.0, self.inp.mouse.1 - self.mem.drag_from.1);
            if self.inp.released[0] {
                out.clicked = over;
            }
        }
        out
    }

    /// Lets the user move the window by dragging here. Call it after the
    /// widgets on top of the area, so they get the click first.
    pub fn drag_area(&mut self, r: Rect) {
        if self.enabled && self.inp.pressed[0] && self.mem.active.is_none() && self.hovering(r) {
            self.mem.active = Some(hash_id("window-drag"));
            if self.inp.clicks == 2 {
                self.cmd(Cmd::Zoom);
            } else {
                self.cmd(Cmd::MoveWindow);
            }
        }
    }

    // -- simple drawing helpers
    pub fn label(&mut self, r: Rect, s: &str, st: &TextStyle, a: Align) {
        self.cv.text(r, s, st, a);
    }
    pub fn hline(&mut self, x: f32, y: f32, w: f32) {
        let h = self.cv.hairline();
        let y = self.cv.snap(y);
        let c = self.th.line;
        self.cv.rect(Rect::new(x, y, w, h), c);
    }
    pub fn vline(&mut self, x: f32, y: f32, h: f32) {
        let w = self.cv.hairline();
        let x = self.cv.snap(x);
        let c = self.th.line;
        self.cv.rect(Rect::new(x, y, w, h), c);
    }

    // -- buttons
    pub fn button(&mut self, r: Rect, s: &str) -> bool {
        self.button_look(r, s, Look::Normal, true)
    }
    pub fn primary(&mut self, r: Rect, s: &str) -> bool {
        self.button_look(r, s, Look::Primary, true)
    }
    pub fn button_look(&mut self, r: Rect, s: &str, look: Look, on: bool) -> bool {
        let id = hash_id(("button", s, r.x as i32, r.y as i32));
        let resp = self.enable(on, |ui| ui.interact(id, r));
        let th = self.th;
        let rad = (r.h * 0.28).clamp(5.0, 9.0);
        let k = if on { 1.0 } else { 0.42 };
        let pressed = resp.held && resp.hovered;
        self.cv.save();
        self.cv.fade(k);
        let mut col = th.text;
        match look {
            Look::Primary | Look::Danger => {
                let base = if look == Look::Danger { th.red } else { th.accent };
                let base = if self.inp.active { base } else { th.control.mix(th.text2, 0.25).alpha(1.0) };
                let top = base.mix(Color::WHITE, if pressed { 0.0 } else { 0.10 });
                let bot = if pressed { base.mix(Color::BLACK, 0.12) } else { base };
                if !th.dark {
                    self.cv.shadow(r.offset(0.0, 0.8), rad, 2.0, Color::black(0.20));
                }
                self.cv.fill(r, rad, Paint::vertical(top, bot));
                self.cv.stroke(r, rad, 0.8, Color::white(0.14));
                col = Color::WHITE;
            }
            Look::Normal => {
                if !th.dark {
                    self.cv.shadow(r.offset(0.0, 0.6), rad, 2.0, Color::black(0.16));
                }
                self.cv.fill(r, rad, th.control);
                if pressed {
                    self.cv.fill(r, rad, th.press);
                } else if resp.hovered {
                    self.cv.fill(r, rad, th.hover.fade(0.5));
                }
                self.cv.stroke(r, rad, self.cv.hairline(), th.control_edge);
            }
            Look::Plain => {
                if pressed {
                    self.cv.fill(r, rad, th.press);
                } else if resp.hovered {
                    self.cv.fill(r, rad, th.hover);
                }
                col = th.accent;
            }
        }
        self.cv.text(r.inset_xy(6.0, 0.0), s, &TextStyle::new(13.0, col).medium(), Align::Center);
        self.cv.restore();
        resp.clicked && on
    }

    /// Toolbar button with a symbol.
    pub fn icon_button(&mut self, r: Rect, sym: &str) -> bool {
        self.icon_toggle(r, sym, false, true)
    }
    pub fn icon_toggle(&mut self, r: Rect, sym: &str, selected: bool, on: bool) -> bool {
        let id = hash_id(("icon", sym, r.x as i32, r.y as i32));
        let resp = self.enable(on, |ui| ui.interact(id, r));
        let th = self.th;
        if on && resp.held && resp.hovered {
            self.cv.fill(r, 7.0, th.press);
        } else if on && resp.hovered || selected {
            self.cv.fill(r, 7.0, if selected { th.press } else { th.hover });
        }
        let s = r.h.min(r.w).min(28.0) * 0.64;
        let col = if !on { th.text3 } else if self.inp.active { th.text.fade(0.82) } else { th.text2 };
        self.cv.symbol(sym, r.centered(s, s), col, 1.0);
        resp.clicked
    }

    pub fn toggle(&mut self, r: Rect, key: impl Hash, v: &mut bool) -> bool {
        let r = Rect::new(r.right() - 38.0, r.cy() - 11.0, 38.0, 22.0);
        let id = hash_id(("toggle", hash_id(key)));
        let resp = self.interact(id, r);
        if resp.clicked {
            *v = !*v;
        }
        let t = self.animate(id, if *v { 1.0 } else { 0.0 }, 18.0);
        let th = self.th;
        let off = if th.dark { Color::white(0.20) } else { Color::black(0.13) };
        self.cv.fill(r, 11.0, off.mix(th.accent, t));
        let x = r.x + 11.0 + t * (r.w - 22.0);
        self.cv.shadow(Rect::new(x - 9.0, r.y + 2.8, 18.0, 18.0), 9.0, 3.0, Color::black(0.28));
        self.cv.circle(x, r.cy(), 9.0, Color::WHITE);
        resp.clicked
    }

    pub fn checkbox(&mut self, r: Rect, s: &str, v: &mut bool) -> bool {
        let id = hash_id(("check", s, r.x as i32, r.y as i32));
        let resp = self.interact(id, r);
        if resp.clicked {
            *v = !*v;
        }
        let b = Rect::new(r.x, r.cy() - 7.0, 14.0, 14.0);
        let th = self.th;
        if *v {
            self.cv.fill(b, 3.6, th.accent);
            self.cv.symbol("check", b.inset(1.4), Color::WHITE, 1.6);
        } else {
            self.cv.fill(b, 3.6, th.field);
            self.cv.stroke(b, 3.6, 1.0, th.text3);
        }
        let st = self.style(13.0);
        self.cv.text(Rect::new(r.x + 21.0, r.y, r.w - 21.0, r.h), s, &st, Align::Left);
        resp.clicked
    }

    pub fn slider(&mut self, r: Rect, key: impl Hash, v: &mut f32, lo: f32, hi: f32) -> bool {
        let id = hash_id(("slider", hash_id(key)));
        let resp = self.interact(id, r.inset_xy(-4.0, 0.0));
        let mut changed = false;
        let knob = 9.0;
        if resp.held {
            let t = ((self.mouse().0 - r.x - knob) / (r.w - 2.0 * knob).max(1.0)).clamp(0.0, 1.0);
            let nv = lo + t * (hi - lo);
            changed = (nv - *v).abs() > 1e-4;
            *v = nv;
        } else if resp.hovered && self.inp.scroll.1 != 0.0 {
            let nv = (*v - self.inp.scroll.1 / 400.0 * (hi - lo)).clamp(lo, hi);
            changed = nv != *v;
            *v = nv;
        }
        let t = ((*v - lo) / (hi - lo)).clamp(0.0, 1.0);
        let th = self.th;
        let x = r.x + knob + t * (r.w - 2.0 * knob);
        let track = Rect::new(r.x, r.cy() - 2.0, r.w, 4.0);
        self.cv.fill(track, 2.0, if th.dark { Color::white(0.16) } else { Color::black(0.10) });
        self.cv.fill(Rect::new(r.x, track.y, x - r.x, 4.0), 2.0, th.accent);
        self.cv.shadow(Rect::new(x - knob, r.cy() - knob + 0.8, knob * 2.0, knob * 2.0), knob, 3.0, Color::black(0.30));
        self.cv.circle(x, r.cy(), knob, if resp.held { Color::hex(0xf0f0f2) } else { Color::WHITE });
        if !th.dark {
            self.cv.stroke(Rect::new(x - knob, r.cy() - knob, knob * 2.0, knob * 2.0), knob, 0.5, Color::black(0.12));
        }
        changed
    }

    /// A row of choices. Entries that start with '@' are symbols.
    pub fn segmented(&mut self, r: Rect, key: impl Hash, items: &[&str], sel: &mut usize) -> bool {
        let id = hash_id(("seg", hash_id(key)));
        let th = self.th;
        self.cv.fill(r, 7.0, if th.dark { Color::white(0.09) } else { Color::black(0.065) });
        let w = r.w / items.len().max(1) as f32;
        let x = self.animate(id, *sel as f32, 22.0);
        let pill = Rect::new(r.x + x * w, r.y, w, r.h).inset(1.5);
        if !th.dark {
            self.cv.shadow(pill.offset(0.0, 0.7), 5.8, 2.4, Color::black(0.22));
        }
        self.cv.fill(pill, 5.8, if th.dark { Color::white(0.24) } else { Color::WHITE });
        let mut changed = false;
        for (i, s) in items.iter().enumerate() {
            let c = Rect::new(r.x + i as f32 * w, r.y, w, r.h);
            if self.interact(hash_id((id, i)), c).pressed && *sel != i {
                *sel = i;
                changed = true;
            }
            if let Some(sym) = s.strip_prefix('@') {
                let k = (r.h * 0.62).min(17.0);
                self.cv.symbol(sym, c.centered(k, k), th.text.fade(0.8), 1.0);
            } else {
                let st = TextStyle::new(12.5, th.text).weight(if i == *sel { 550 } else { 400 });
                self.cv.text(c.inset_xy(4.0, 0.0), s, &st, Align::Center);
            }
        }
        changed
    }

    /// Drop-down list. Returns the index the user picked.
    pub fn popup(&mut self, r: Rect, key: impl Hash, cur: &str, items: &[&str]) -> Option<usize> {
        let id = hash_id(("popup", hash_id(key)));
        let resp = self.interact(id, r);
        let th = self.th;
        if !th.dark {
            self.cv.shadow(r.offset(0.0, 0.6), 6.0, 2.0, Color::black(0.16));
        }
        self.cv.fill(r, 6.0, th.control);
        if resp.hovered || self.mem.menu_open == Some(id) {
            self.cv.fill(r, 6.0, th.hover.fade(0.6));
        }
        self.cv.stroke(r, 6.0, self.cv.hairline(), th.control_edge);
        let st = self.style(13.0);
        self.cv.text(Rect::new(r.x + 9.0, r.y, r.w - 30.0, r.h), cur, &st, Align::Left);
        self.cv.symbol("updown", Rect::new(r.right() - 20.0, r.cy() - 7.0, 14.0, 14.0), th.text2, 1.3);
        if resp.pressed {
            let list = items
                .iter()
                .enumerate()
                .map(|(i, s)| MenuItem { id: i.to_string(), label: s.to_string(), checked: *s == cur, ..Default::default() })
                .collect();
            self.open_menu(id, r.x, r.bottom() + 4.0, r.w, list);
        }
        self.menu_choice(id).and_then(|s| s.parse().ok())
    }

    pub fn open_menu(&mut self, owner: Id, x: f32, y: f32, min_w: f32, items: Vec<MenuItem>) {
        self.mem.menu_open = Some(owner);
        self.mem.active = None;
        let (ox, oy) = self.off;
        self.cmd(Cmd::Menu { owner, x: x + ox, y: y + oy, min_w, items });
    }
    /// The item chosen from a menu this widget opened earlier.
    pub fn menu_choice(&mut self, owner: Id) -> Option<String> {
        if self.mem.menu_result.as_ref().is_some_and(|r| r.0 == owner) {
            return self.mem.menu_result.take().map(|r| r.1);
        }
        None
    }
    pub fn context_menu(&mut self, owner: Id, items: Vec<MenuItem>) {
        let m = self.mouse();
        self.open_menu(owner, m.0, m.1, 0.0, items);
    }

    // -- progress
    pub fn progress(&mut self, r: Rect, t: f32) {
        let th = self.th;
        self.cv.fill(r, r.h / 2.0, if th.dark { Color::white(0.14) } else { Color::black(0.09) });
        let w = (r.w * t.clamp(0.0, 1.0)).max(r.h);
        if t > 0.0 {
            self.cv.fill(Rect::new(r.x, r.y, w, r.h), r.h / 2.0, th.accent);
        }
    }
    pub fn spinner(&mut self, r: Rect) {
        let k = r.w.min(r.h) / 2.0;
        let t = (self.inp.time * 1.1).fract() as f32;
        for i in 0..8 {
            let a = i as f32 / 8.0;
            let (s, c) = (a * std::f32::consts::TAU).sin_cos();
            let f = ((a - t).rem_euclid(1.0)).powf(1.4) * 0.75 + 0.12;
            let col = self.th.text.fade(f);
            self.cv.line(r.cx() + s * k * 0.48, r.cy() - c * k * 0.48, r.cx() + s * k * 0.88, r.cy() - c * k * 0.88, k * 0.2, col);
        }
        self.mem.repaint(0.06);
    }

    // -- scrolling
    /// Scrollable area. The closure draws content whose top is at y = 0 and
    /// gets the visible part, so long lists can skip what's off screen.
    pub fn scroll<R>(&mut self, r: Rect, key: impl Hash, content: f32, f: impl FnOnce(&mut Self, Rect) -> R) -> R {
        let id = hash_id(("scroll", hash_id(key)));
        let now = self.inp.time;
        let max = (content - r.h).max(0.0);
        let hover = self.hovering(r);
        let bar_zone = Rect::new(r.right() - 12.0, r.y, 12.0, r.h);
        let bar_hover = self.hovering(bar_zone) && max > 0.0;
        let bar_id = hash_id((id, "bar"));
        let bar = if max > 0.0 { self.interact(bar_id, bar_zone) } else { Resp::default() };
        let mouse_y = self.mouse().1;
        let wheel = if hover { self.inp.scroll.1 } else { 0.0 };
        let s = self.mem.scroll.entry(id).or_default();
        s.content = content;
        if wheel != 0.0 && max > 0.0 {
            s.target = (s.target + wheel).clamp(0.0, max);
            s.seen = now;
            self.inp.scroll.1 = 0.0;
        }
        let thumb_h = (r.h * r.h / content.max(1.0)).clamp(28.0, r.h.max(28.0));
        if bar.pressed {
            let ty = r.y + s.y / max.max(1.0) * (r.h - thumb_h);
            let inside = mouse_y >= ty && mouse_y <= ty + thumb_h;
            s.grab = Some(if inside { mouse_y - ty } else { thumb_h / 2.0 });
        }
        if bar.held {
            if let Some(g) = s.grab {
                s.target = ((mouse_y - g - r.y) / (r.h - thumb_h).max(1.0) * max).clamp(0.0, max);
                s.y = s.target;
                s.seen = now;
            }
        } else {
            s.grab = None;
        }
        s.target = s.target.clamp(0.0, max);
        let gap = s.target - s.y;
        let mut moving = false;
        if gap.abs() > 0.4 {
            s.y += gap * 0.38;
            s.seen = now;
            moving = true;
        } else {
            s.y = s.target;
        }
        let (y, seen) = (s.y, s.seen);
        let snapped = self.cv.snap(y);
        if moving {
            self.mem.repaint(0.0);
        }
        let out = self.clip(r, |ui| {
            ui.at(r.x, r.y - snapped, |ui| f(ui, Rect::new(0.0, snapped, r.w, r.h)))
        });
        if max > 0.0 {
            let idle = now - seen;
            let wide = bar_hover || bar.held;
            let a = if wide || idle < 0.9 { 1.0 } else { (1.0 - (idle - 0.9) as f32 / 0.35).clamp(0.0, 1.0) };
            if a > 0.0 {
                if !wide {
                    self.mem.repaint(if idle < 0.9 { 0.9 - idle } else { 0.0 });
                }
                let w = if wide { 8.0 } else { 6.0 };
                let ty = r.y + y / max * (r.h - thumb_h - 4.0) + 2.0;
                let c = if self.th.dark { Color::white(0.42) } else { Color::black(0.36) };
                self.cv.fill(Rect::new(r.right() - w - 3.0, ty, w, thumb_h), w / 2.0, c.fade(a));
            }
        }
        out
    }
    /// How far a scrolling area has moved.
    pub fn scroll_pos(&self, key: impl Hash) -> f32 {
        self.mem.scroll.get(&hash_id(("scroll", hash_id(key)))).map_or(0.0, |s| s.y)
    }
    pub fn scroll_to(&mut self, key: impl Hash, y: f32) {
        let s = self.mem.scroll.entry(hash_id(("scroll", hash_id(key)))).or_default();
        s.target = y.max(0.0);
        self.mem.repaint(0.0);
    }
    pub fn scroll_jump(&mut self, key: impl Hash, y: f32) {
        let s = self.mem.scroll.entry(hash_id(("scroll", hash_id(key)))).or_default();
        s.target = y.max(0.0);
        s.y = s.target;
    }
    /// Moves just far enough to show y..y+h.
    pub fn scroll_into_view(&mut self, key: impl Hash, view_h: f32, y: f32, h: f32) {
        let s = self.mem.scroll.entry(hash_id(("scroll", hash_id(key)))).or_default();
        if y < s.target {
            s.target = y;
        } else if y + h > s.target + view_h {
            s.target = y + h - view_h;
        }
        self.mem.repaint(0.0);
    }

    /// Scrolls along while something is dragged near the top or bottom.
    pub fn scroll_edges(&mut self, key: impl Hash, r: Rect) {
        let y = self.mouse().1;
        if !self.hovering(r) {
            return;
        }
        let d = if y < r.y + 26.0 { y - r.y - 26.0 } else if y > r.bottom() - 26.0 { y - r.bottom() + 26.0 } else { return };
        let s = self.mem.scroll.entry(hash_id(("scroll", hash_id(key)))).or_default();
        s.target = (s.target + d * 0.6).max(0.0);
        self.mem.repaint(0.016);
    }

    /// Long list of equal rows; only the ones on screen are drawn.
    pub fn rows(&mut self, r: Rect, key: impl Hash, n: usize, row_h: f32, mut f: impl FnMut(&mut Self, usize, Rect)) {
        self.scroll(r, key, n as f32 * row_h, |ui, v| {
            let first = (v.y / row_h).floor().max(0.0) as usize;
            let last = (((v.bottom()) / row_h).ceil() as usize).min(n);
            for i in first..last {
                f(ui, i, Rect::new(0.0, i as f32 * row_h, v.w, row_h));
            }
        });
    }

    // -- text fields
    pub fn focus(&mut self, key: impl Hash) {
        self.mem.focus = Some(hash_id(("field", hash_id(key))));
        self.mem.select_all_next();
    }
    pub fn is_focused(&self, key: impl Hash) -> bool {
        self.mem.focus == Some(hash_id(("field", hash_id(key))))
    }
    pub fn unfocus(&mut self) {
        self.mem.focus = None;
    }

    pub fn search(&mut self, r: Rect, key: impl Hash, v: &mut String, hint: &str) -> FieldResp {
        let th = self.th;
        self.cv.fill(r, r.h * 0.28, if th.dark { Color::white(0.08) } else { Color::black(0.055) });
        self.cv.symbol("search", Rect::new(r.x + 7.0, r.cy() - 7.0, 14.0, 14.0), th.text2, 1.2);
        let mut inner = Rect::new(r.x + 24.0, r.y, r.w - 28.0, r.h);
        if !v.is_empty() {
            let x = inner.cut_right(18.0).centered(14.0, 14.0);
            if self.interact(hash_id(("clear", r.x as i32, r.y as i32)), x).pressed {
                v.clear();
                return FieldResp { changed: true, ..Default::default() };
            }
            self.cv.circle(x.cx(), x.cy(), 7.0, th.text3);
            self.cv.symbol("xmark", x.inset(2.8), if th.dark { Color::BLACK } else { Color::WHITE }, 2.0);
        }
        let resp = self.field_core(inner, key, v, hint, false, false, 13.0);
        if resp.focused {
            self.cv.stroke(r.inset(-1.5), r.h * 0.28 + 1.5, 3.0, th.accent.fade(0.45));
        }
        resp
    }

    pub fn field(&mut self, r: Rect, key: impl Hash, v: &mut String, hint: &str) -> FieldResp {
        self.field_box(r, key, v, hint, false)
    }
    pub fn password(&mut self, r: Rect, key: impl Hash, v: &mut String, hint: &str) -> FieldResp {
        self.field_box(r, key, v, hint, true)
    }
    fn field_box(&mut self, r: Rect, key: impl Hash, v: &mut String, hint: &str, secret: bool) -> FieldResp {
        let th = self.th;
        self.cv.fill(r, 5.5, th.field);
        self.cv.stroke(r, 5.5, 1.0, if th.dark { Color::white(0.14) } else { Color::black(0.15) });
        let resp = self.field_core(r.inset_xy(7.0, 0.0), key, v, hint, secret, false, 13.0);
        if resp.focused {
            self.cv.stroke(r.inset(-2.0), 7.0, 3.2, th.accent.fade(0.50));
        }
        resp
    }

    #[allow(clippy::too_many_arguments)]
    pub fn field_core(&mut self, r: Rect, key: impl Hash, v: &mut String, hint: &str, secret: bool, center: bool, size: f32) -> FieldResp {
        let id = hash_id(("field", hash_id(key)));
        self.mem.tab_order.push(id);
        let mut out = FieldResp::default();
        let resp = self.interact(id, r);
        if resp.hovered {
            self.mem.cursor = Cursor::Text;
        }
        let st = TextStyle::new(size, self.th.text);
        let shown = |v: &str| if secret { "•".repeat(v.chars().count()) } else { v.to_string() };
        // Byte offsets differ between the real text and the dots of a password.
        let to_shown = |v: &str, i: usize| if secret { v[..i.min(v.len())].chars().count() * '•'.len_utf8() } else { i };
        let from_shown = |v: &str, i: usize| {
            if secret {
                v.char_indices().nth(i / '•'.len_utf8()).map_or(v.len(), |c| c.0)
            } else {
                i
            }
        };
        let now = self.inp.time;
        let mut e = self.mem.edit.get(&id).cloned().unwrap_or_default();
        let clampi = |v: &str, i: usize| {
            let mut i = i.min(v.len());
            while !v.is_char_boundary(i) {
                i -= 1;
            }
            i
        };
        e.caret = clampi(v, e.caret);
        e.anchor = clampi(v, e.anchor);

        let hit = |v: &str, view: f32, mx: f32| -> usize {
            let s = shown(v);
            let l0 = if center { (r.w - text::width(&s, &st)) / 2.0 } else { 0.0 };
            let x = mx - r.x + view - l0.max(0.0);
            let stops = text::caret_stops(&s, &st);
            let best = stops.iter().min_by(|a, b| (a.1 - x).abs().total_cmp(&(b.1 - x).abs())).map_or(0, |s| s.0);
            from_shown(v, best)
        };
        let mx = self.mouse().0;
        if resp.pressed {
            self.mem.focus = Some(id);
            let i = hit(v, e.view, mx);
            e.caret = i;
            if !self.inp.mods.shift {
                e.anchor = i;
            }
            e.blink = now;
            if self.inp.clicks == 2 {
                e.anchor = word_left(v, e.caret);
                e.caret = word_right(v, e.anchor);
            } else if self.inp.clicks >= 3 {
                e.anchor = 0;
                e.caret = v.len();
            }
        } else if resp.held && self.inp.clicks <= 1 {
            e.caret = hit(v, e.view, mx);
        }
        let outside = self.inp.pressed[0] && !self.hovering(r);
        if outside && self.mem.focus == Some(id) && self.enabled {
            self.mem.focus = None;
        }
        out.focused = self.mem.focus == Some(id) && self.enabled;

        if out.focused {
            let before = v.clone();
            let paste = self.inp.paste.take();
            if let Some(p) = paste {
                let p: String = p.chars().filter(|c| !c.is_control()).collect();
                replace(v, &mut e, &p);
            }
            let keys = std::mem::take(&mut self.inp.keys);
            let mut left = vec![];
            for k in keys {
                e.blink = now;
                let (sh, ctl) = (k.mods.shift, k.mods.ctrl || k.mods.logo);
                let go = |e: &mut Edit, to: usize| {
                    e.caret = to;
                    if !sh {
                        e.anchor = to;
                    }
                };
                match k.sym {
                    Sym::Left if e.caret != e.anchor && !sh => {
                        let m = e.caret.min(e.anchor);
                        go(&mut e, m)
                    }
                    Sym::Right if e.caret != e.anchor && !sh => {
                        let m = e.caret.max(e.anchor);
                        go(&mut e, m)
                    }
                    Sym::Left => {
                        let to = if ctl { word_left(v, e.caret) } else { prev(v, e.caret) };
                        go(&mut e, to)
                    }
                    Sym::Right => {
                        let to = if ctl { word_right(v, e.caret) } else { next(v, e.caret) };
                        go(&mut e, to)
                    }
                    Sym::Home => go(&mut e, 0),
                    Sym::End => go(&mut e, v.len()),
                    Sym::Backspace => {
                        if e.caret == e.anchor {
                            e.anchor = if ctl { word_left(v, e.caret) } else { prev(v, e.caret) };
                        }
                        replace(v, &mut e, "");
                    }
                    Sym::Delete => {
                        if e.caret == e.anchor {
                            e.anchor = if ctl { word_right(v, e.caret) } else { next(v, e.caret) };
                        }
                        replace(v, &mut e, "");
                    }
                    Sym::Enter => out.submitted = true,
                    Sym::Escape => {
                        out.cancelled = true;
                        left.push(k);
                    }
                    Sym::Tab => self.mem.tab_step = if sh { -1 } else { 1 },
                    Sym::Char(c) if ctl => {
                        let (a, b) = (e.caret.min(e.anchor), e.caret.max(e.anchor));
                        match c.to_ascii_lowercase() {
                            'a' => {
                                e.anchor = 0;
                                e.caret = v.len();
                            }
                            'c' | 'x' if a != b && !secret => {
                                self.mem.cmds.push(Cmd::Copy(v[a..b].to_string()));
                                if c.eq_ignore_ascii_case(&'x') {
                                    replace(v, &mut e, "");
                                }
                            }
                            'v' => self.mem.cmds.push(Cmd::Paste),
                            'z' => {
                                if let Some((s, c)) = e.undo.pop() {
                                    *v = s;
                                    e.caret = clampi(v, c);
                                    e.anchor = e.caret;
                                    out.changed = true;
                                }
                            }
                            _ => left.push(k),
                        }
                    }
                    _ => match &k.text {
                        Some(t) if !k.mods.alt && !t.chars().any(|c| c.is_control()) => replace(v, &mut e, t),
                        _ => left.push(k),
                    },
                }
            }
            self.inp.keys = left;
            if *v != before {
                if !out.changed {
                    e.undo.push((before, e.caret));
                    if e.undo.len() > 100 {
                        e.undo.remove(0);
                    }
                }
                out.changed = true;
            }
        }

        // Drawing, scrolled sideways so the caret stays visible.
        let s = shown(v);
        let w = text::width(&s, &st);
        let caret_x = caret_x(&s, &st, to_shown(v, e.caret));
        if out.focused {
            if caret_x - e.view > r.w - 2.0 {
                e.view = caret_x - r.w + 2.0;
            }
            if caret_x < e.view {
                e.view = caret_x;
            }
        } else {
            e.view = 0.0;
        }
        e.view = e.view.clamp(0.0, (w - r.w + 2.0).max(0.0));
        let x0 = if center && w < r.w { r.x + (r.w - w) / 2.0 } else { r.x - e.view };
        let lh = (size * 1.35).round();
        let line = Rect::new(r.x, r.cy() - lh / 2.0, r.w, lh);
        let (view, focused) = (e.view, out.focused);
        let _ = view;
        self.clip(r.inset_xy(-1.0, 0.0), |ui| {
            if s.is_empty() && !hint.is_empty() {
                let c = ui.th.text3;
                let al = if center { Align::Center } else { Align::Left };
                ui.cv.text(r, hint, &st.color(c), al);
            }
            if focused && e.caret != e.anchor {
                let a = caret_x_at(&s, &st, to_shown(v, e.caret.min(e.anchor)));
                let b = caret_x_at(&s, &st, to_shown(v, e.caret.max(e.anchor)));
                let c = ui.th.accent.fade(0.32);
                ui.cv.rect(Rect::new(x0 + a, line.y, b - a, line.h), c);
            }
            if !s.is_empty() {
                ui.cv.text(Rect::new(x0, r.y, w + 2.0, r.h), &s, &st, Align::Left);
            }
            if focused && ui.inp.active {
                let phase = (now - e.blink) % 1.06;
                if phase < 0.53 {
                    let c = ui.th.accent;
                    ui.cv.fill(Rect::new(x0 + caret_x - 0.75, line.y, 1.6, line.h), 0.8, c);
                }
                ui.mem.repaint(if phase < 0.53 { 0.531 - phase } else { 1.061 - phase });
            }
        });
        self.mem.edit.insert(id, e);
        out
    }

    pub fn mem_height(&self) -> f32 {
        self.mem.page_h
    }
    pub fn set_mem_height(&mut self, h: f32) {
        if (self.mem.page_h - h).abs() > 0.5 {
            self.mem.page_h = h;
            self.mem.repaint(0.0);
        }
    }

    // -- grouped settings rows
    /// Rounded card that holds rows separated by lines, like in System Settings.
    pub fn group(&mut self, r: Rect) {
        let th = self.th;
        self.cv.fill(r, 9.0, th.group);
        self.cv.stroke(r, 9.0, self.cv.hairline(), if th.dark { Color::white(0.07) } else { Color::black(0.07) });
    }
}

fn caret_x(s: &str, st: &TextStyle, i: usize) -> f32 {
    caret_x_at(s, st, i)
}
fn caret_x_at(s: &str, st: &TextStyle, i: usize) -> f32 {
    text::caret_stops(s, st).iter().rev().find(|c| c.0 <= i).map_or(0.0, |c| c.1)
}

fn replace(v: &mut String, e: &mut Edit, s: &str) {
    let (a, b) = (e.caret.min(e.anchor), e.caret.max(e.anchor));
    v.replace_range(a..b, s);
    e.caret = a + s.len();
    e.anchor = e.caret;
}
fn prev(v: &str, i: usize) -> usize {
    v[..i].char_indices().next_back().map_or(0, |c| c.0)
}
fn next(v: &str, i: usize) -> usize {
    v[i..].chars().next().map_or(i, |c| i + c.len_utf8())
}
fn word_left(v: &str, i: usize) -> usize {
    let mut it = v[..i].char_indices().rev().peekable();
    let mut at = i;
    while let Some((p, c)) = it.peek().copied() {
        if c.is_alphanumeric() {
            break;
        }
        at = p;
        it.next();
    }
    for (p, c) in it {
        if !c.is_alphanumeric() {
            break;
        }
        at = p;
    }
    at
}
fn word_right(v: &str, i: usize) -> usize {
    let mut at = i;
    let mut seen = false;
    for c in v[i..].chars() {
        if c.is_alphanumeric() {
            seen = true;
        } else if seen {
            break;
        }
        at += c.len_utf8();
    }
    at
}
