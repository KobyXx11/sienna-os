//! Everything the desktop draws around app windows: menu bar, dock, menus,
//! search, Launchpad, Control Center, notifications and the lock screen.

pub mod bar;
pub mod control;
pub mod desk;
pub mod dialog;
pub mod dock;
pub mod drag;
pub mod lock;
pub mod menus;
pub mod mission;
pub mod notes;
pub mod pad;
pub mod running;
pub mod search;

use crate::input::{Shortcut, LEFT, RIGHT};
use crate::protocol::server::sienna_window_v1::SiennaWindowV1;
use crate::render::{Elem, Gfx, Layer};
use crate::state::Sienna;
use sienna_kit::{Canvas, Color, Input, Key, Memory, MenuItem, Rect, Settings, Theme, Ui};
use smithay::backend::renderer::element::Id;
use std::time::{Duration, Instant};

pub const BAR_H: f32 = 28.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum PanelId {
    Desktop,
    Bar,
    Dock,
    Menu(usize),
    Search,
    Pad,
    Control,
    Running,
    Center,
    Banner(u32),
    Switcher,
    Dialog,
    Mission,
    Lock,
}

/// Things panels ask the desktop to do.
pub enum Act {
    Launch(String),
    Activate(String),
    Open(String),
    Focus(u64),
    Restore(u64),
    Close(u64),
    Menu { owner: MenuOwner, x: f32, y: f32, min_w: f32, items: Vec<MenuItem> },
    Set(Box<dyn FnOnce(&mut Settings)>),
    Power(&'static str),
    Lock,
    Unlock,
    Shot(bool),
    Search,
    Pad,
    ClosePanels,
    Dismiss(u32),
    ClearNotes,
    Run(Vec<String>),
    Settings(&'static str),
    /// Asks whether to delete an app.
    Delete(String),
    Quit(String),
    /// Stops an app that doesn't answer.
    Force(String),
    /// An app's icon was dropped somewhere on the screen.
    DropApp { app: String, x: f32, y: f32 },
}

#[derive(Clone, Debug)]
pub enum MenuOwner {
    Bar(usize),
    Client(SiennaWindowV1),
    Window(u64),
    Dock(String),
    Pad(String),
    DockWindow(u64),
    Trash,
    Desktop,
    DesktopFile(String),
}

/// A piece of desktop UI: a picture plus the state of its widgets.
pub struct Panel {
    pub rect: Rect,
    pub layer: Layer,
    pub mem: Memory,
    pub inp: Input,
    pub dirty: bool,
    pub wake: Option<Instant>,
    pub born: Instant,
    glass: Id,
    shadow: Id,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            rect: Rect::default(),
            layer: Layer::default(),
            mem: Memory::default(),
            inp: Input { mouse: (-1.0, -1.0), active: true, ..Default::default() },
            dirty: true,
            wake: None,
            born: Instant::now(),
            glass: Id::new(),
            shadow: Id::new(),
        }
    }
}

impl Panel {
    pub fn at(rect: Rect) -> Self {
        Self { rect, ..Default::default() }
    }
    pub fn age(&self) -> f32 {
        self.born.elapsed().as_secs_f32()
    }
    pub fn due(&mut self) -> bool {
        if self.wake.is_some_and(|w| w <= Instant::now()) {
            self.wake = None;
            self.dirty = true;
        }
        self.dirty
    }
    pub fn motion(&mut self, x: f32, y: f32) {
        self.inp.mouse = (x - self.rect.x, y - self.rect.y);
        self.dirty = true;
    }
    pub fn leave(&mut self) {
        if self.inp.mouse != (-1.0, -1.0) {
            self.inp.mouse = (-1.0, -1.0);
            self.dirty = true;
        }
    }
    pub fn button(&mut self, b: u32, down: bool, clicks: u32) {
        let i = match b {
            LEFT => 0,
            RIGHT => 1,
            _ => 2,
        };
        self.inp.down[i] = down;
        if down {
            self.inp.pressed[i] = true;
            self.inp.clicks = clicks;
        } else {
            self.inp.released[i] = true;
        }
        self.dirty = true;
    }
    pub fn scroll(&mut self, h: f32, v: f32) {
        self.inp.scroll.0 += h;
        self.inp.scroll.1 += v;
        self.dirty = true;
    }
    pub fn key(&mut self, k: Key) {
        self.inp.keys.push(k);
        self.dirty = true;
    }

    /// Draws the panel and lets its widgets react to input.
    pub fn paint<R>(&mut self, th: Theme, scale: f64, time: f64, f: impl FnOnce(&mut Ui) -> R) -> R {
        self.dirty = false;
        self.inp.time = time;
        let edges = self.inp.pressed.iter().chain(&self.inp.released).any(|b| *b) || !self.inp.keys.is_empty();
        let (w, h) = (self.rect.w, self.rect.h);
        let (inp, mem) = (&mut self.inp, &mut self.mem);
        mem.begin();
        let mut out = None;
        self.layer.paint(w, h, scale, |cv| {
            let mut ui = Ui::new(cv, inp, mem, th, (w, h));
            out = Some(f(&mut ui));
        });
        self.mem.end(&self.inp);
        self.mem.cmds.clear();
        self.inp.pressed = [false; 3];
        self.inp.released = [false; 3];
        self.inp.scroll = (0.0, 0.0);
        self.inp.keys.clear();
        if edges {
            self.dirty = true;
        }
        if let Some(t) = self.mem.repaint_in {
            if t <= 0.0 {
                self.dirty = true;
            } else {
                self.wake = Some(Instant::now() + Duration::from_secs_f64(t));
            }
        }
        out.unwrap()
    }

    /// Adds the panel to the frame: picture, frosted glass and shadow.
    #[allow(clippy::too_many_arguments)]
    pub fn push(&mut self, gfx: &mut Gfx, scale: f64, look: PanelLook, out: &mut Vec<Elem>) {
        let rect = look.rect.unwrap_or(self.rect).offset(0.0, look.dy);
        let a = look.alpha;
        if a <= 0.0 {
            return;
        }
        if look.zoom == 1.0 {
            if let Some(e) = self.layer.element(self.rect.x, self.rect.y + look.dy, scale, a) {
                out.push(Elem::Tex(e));
            }
        } else {
            let z = look.zoom;
            let full = self.rect.offset(0.0, look.dy);
            let zr = Rect::new(full.cx() - full.w * z / 2.0, full.cy() - full.h * z / 2.0, full.w * z, full.h * z);
            if let Some(e) = self.layer.element_in(crate::render::prect(zr, scale), a) {
                out.push(Elem::Tex(e));
            }
        }
        let g = if look.zoom == 1.0 { rect } else { Rect::new(rect.cx() - rect.w * look.zoom / 2.0, rect.cy() - rect.h * look.zoom / 2.0, rect.w * look.zoom, rect.h * look.zoom) };
        if look.glass {
            let clip = (look.radius > 0.0).then(|| gfx.clip_for(g, [look.radius; 4], scale));
            if let Some(e) = gfx.glass(false, &self.glass, g, clip, scale, a) {
                out.push(Elem::Tex(e));
            }
        }
        if look.shadow {
            out.push(Elem::Shadow(gfx.shadow(&self.shadow, g, &gfx.shadow_panel, scale, a)));
        }
    }
}

#[derive(Clone, Copy)]
pub struct PanelLook {
    pub radius: f32,
    pub glass: bool,
    pub shadow: bool,
    pub alpha: f32,
    pub zoom: f32,
    pub dy: f32,
    /// The frosted part, when it isn't the whole panel.
    pub rect: Option<Rect>,
}

impl PanelLook {
    pub fn card(radius: f32) -> Self {
        Self { radius, glass: true, shadow: true, alpha: 1.0, zoom: 1.0, dy: 0.0, rect: None }
    }
    pub fn alpha(self, alpha: f32) -> Self {
        Self { alpha, ..self }
    }
}

/// Tint and edge of a frosted card.
pub fn card(cv: &mut Canvas, th: &Theme, r: Rect, radius: f32) {
    cv.fill(r, radius, th.panel);
    let h = cv.hairline();
    cv.stroke(r, radius, h, th.panel_edge);
    if th.dark {
        cv.stroke(r.inset(-0.0), radius, h * 0.5, Color::black(0.4));
    }
}

/// Eases in quickly over `secs`.
pub fn ease_in(age: f32, secs: f32) -> f32 {
    let t = (age / secs).clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

pub struct Osd {
    pub panel: Panel,
    pub icon: &'static str,
    pub value: f32,
    pub until: Instant,
}

#[derive(Default)]
pub struct ShellUi {
    pub bar: bar::Bar,
    pub dock: dock::Dock,
    pub menus: Option<menus::MenuStack>,
    pub search: Option<search::Search>,
    pub pad: Option<pad::Pad>,
    pub control: Option<control::Control>,
    pub running: running::Running,
    pub notes: notes::Notes,
    pub switcher: Option<mission::Switcher>,
    pub mission: Option<mission::Mission>,
    pub dialog: Option<dialog::Dialog>,
    pub lock: Option<lock::Lock>,
    pub osd: Option<Osd>,
    pub desk: desk::Desk,
    pub super_tap: Option<Instant>,
    pub refocus: Option<u64>,
    /// Files on their way somewhere, and the picture that goes with them.
    pub files: Option<drag::FileDrag>,
    pub ghost: Option<drag::Ghost>,
    /// What the desktop is handing to an app.
    pub sending: Vec<std::path::PathBuf>,
    pub outside_refused: bool,
    hint: Option<(Rect, Panel)>,
}

impl ShellUi {
    /// True while a panel, not an app, gets what's typed.
    pub fn takes_keys(&self) -> bool {
        self.lock.is_some()
            || self.menus.is_some()
            || self.search.is_some()
            || self.pad.as_ref().is_some_and(|p| !p.closing)
            || self.dialog.is_some()
            || self.mission.as_ref().is_some_and(|m| !m.closing)
            || self.switcher.is_some()
    }
    pub fn switching(&self) -> bool {
        self.switcher.is_some()
    }
    pub fn set_hint(&mut self, r: Option<Rect>) {
        if self.hint.as_ref().map(|h| h.0) != r {
            self.hint = r.map(|r| (r, Panel::at(r.inset(6.0))));
        }
    }
    pub fn take_hint(&mut self) -> Option<Rect> {
        self.hint.take().map(|h| h.0)
    }
    pub fn resized(&mut self) {
        self.all_dirty();
        self.menus = None;
        self.search = None;
        self.pad = None;
        self.control = None;
        self.running.panel = None;
        self.mission = None;
        self.desk.wall_key.clear();
        self.notes.center = None;
    }
    pub fn settings_changed(&mut self, _old: &Settings, _new: &Settings) {
        self.all_dirty();
    }
    pub fn all_dirty(&mut self) {
        self.bar.dirty = true;
        self.dock.dirty = true;
        self.dock.items_dirty = true;
        self.desk.panel.dirty = true;
        if let Some(c) = &mut self.control {
            c.panel.dirty = true;
        }
        if let Some(c) = &mut self.notes.center {
            c.dirty = true;
        }
        if let Some(c) = &mut self.running.panel {
            c.dirty = true;
        }
        for b in &mut self.notes.banners {
            b.panel.dirty = true;
        }
        if let Some(l) = &mut self.lock {
            l.panel.dirty = true;
        }
    }
}

impl Sienna {
    pub fn theme(&self) -> Theme {
        Theme::of(&self.settings)
    }
    /// True while an app fills the whole screen, hiding the menu bar and dock.
    pub fn immersed(&self) -> bool {
        self.wins.iter().rev().find(|w| w.visible() && !w.gone).is_some_and(|w| w.fullscreen)
    }

    pub fn ui_hit(&self, x: f32, y: f32) -> Option<PanelId> {
        let u = &self.ui;
        if u.lock.is_some() {
            return Some(PanelId::Lock);
        }
        if let Some(m) = &u.menus {
            if let Some(i) = m.hit(x, y) {
                return Some(PanelId::Menu(i));
            }
            if y < BAR_H && matches!(m.owner, MenuOwner::Bar(_)) {
                return Some(PanelId::Bar);
            }
        }
        if u.dialog.as_ref().is_some_and(|p| p.panel.rect.contains(x, y)) {
            return Some(PanelId::Dialog);
        }
        if u.search.as_ref().is_some_and(|p| p.panel.rect.contains(x, y)) {
            return Some(PanelId::Search);
        }
        for b in &u.notes.banners {
            if b.panel.rect.contains(x, y) {
                return Some(PanelId::Banner(b.id));
            }
        }
        if u.control.as_ref().is_some_and(|p| p.panel.rect.contains(x, y)) {
            return Some(PanelId::Control);
        }
        if u.notes.center.as_ref().is_some_and(|p| p.rect.contains(x, y)) {
            return Some(PanelId::Center);
        }
        if u.running.panel.as_ref().is_some_and(|p| p.rect.contains(x, y)) {
            return Some(PanelId::Running);
        }
        if u.switcher.as_ref().is_some_and(|p| p.panel.rect.contains(x, y)) {
            return Some(PanelId::Switcher);
        }
        if u.mission.as_ref().is_some_and(|m| !m.closing) {
            return Some(PanelId::Mission);
        }
        if u.pad.as_ref().is_some_and(|p| !p.closing) {
            return if u.dock.hit(x, y) { Some(PanelId::Dock) } else { Some(PanelId::Pad) };
        }
        if u.dock.hit(x, y) {
            return Some(PanelId::Dock);
        }
        if y < BAR_H && !self.immersed() {
            return Some(PanelId::Bar);
        }
        None
    }

    fn panel_mut(&mut self, id: PanelId) -> Option<&mut Panel> {
        let u = &mut self.ui;
        match id {
            PanelId::Desktop => Some(&mut u.desk.panel),
            PanelId::Bar => Some(&mut u.bar.panel),
            PanelId::Dock => Some(&mut u.dock.panel),
            PanelId::Menu(i) => u.menus.as_mut().and_then(|m| m.levels.get_mut(i)).map(|l| &mut l.panel),
            PanelId::Search => u.search.as_mut().map(|p| &mut p.panel),
            PanelId::Pad => u.pad.as_mut().map(|p| &mut p.panel),
            PanelId::Control => u.control.as_mut().map(|p| &mut p.panel),
            PanelId::Center => u.notes.center.as_mut(),
            PanelId::Running => u.running.panel.as_mut(),
            PanelId::Banner(n) => u.notes.banners.iter_mut().find(|b| b.id == n).map(|b| &mut b.panel),
            PanelId::Switcher => u.switcher.as_mut().map(|p| &mut p.panel),
            PanelId::Dialog => u.dialog.as_mut().map(|p| &mut p.panel),
            PanelId::Mission => u.mission.as_mut().map(|p| &mut p.panel),
            PanelId::Lock => u.lock.as_mut().map(|p| &mut p.panel),
        }
    }

    fn panel_ids(&self) -> Vec<PanelId> {
        let u = &self.ui;
        let mut v = vec![PanelId::Desktop, PanelId::Bar, PanelId::Dock, PanelId::Search, PanelId::Pad, PanelId::Control, PanelId::Center, PanelId::Running, PanelId::Switcher, PanelId::Dialog, PanelId::Mission, PanelId::Lock];
        v.extend((0..u.menus.as_ref().map_or(0, |m| m.levels.len())).map(PanelId::Menu));
        v.extend(u.notes.banners.iter().map(|b| PanelId::Banner(b.id)));
        v
    }

    pub fn ui_motion(&mut self, on: Option<PanelId>) {
        let (x, y) = self.ptr;
        for id in self.panel_ids() {
            if let Some(p) = self.panel_mut(id) {
                if Some(id) == on {
                    p.motion(x, y);
                } else {
                    p.leave();
                }
            }
        }
        self.ui.dock.pointer(x, y, on == Some(PanelId::Dock), self.size, &self.settings);
        if let Some(PanelId::Menu(i)) = on {
            self.menu_hover(i);
        }
    }

    pub fn ui_button(&mut self, id: PanelId, b: u32, down: bool) {
        let (x, y) = self.ptr;
        let n = self.last_press.2;
        if let PanelId::Menu(i) = id {
            if !down {
                // Releasing over another level still counts (press, drag, let go).
                let at = self.ui.menus.as_ref().and_then(|m| m.hit(x, y)).unwrap_or(i);
                self.menu_release(at);
            }
            return;
        }
        if id == PanelId::Bar && !down {
            // The same gesture starting from the menu bar.
            if let Some(i) = self.ui.menus.as_ref().and_then(|m| m.hit(x, y)) {
                self.menu_release(i);
            }
        }
        if let Some(p) = self.panel_mut(id) {
            p.motion(x, y);
            p.button(b, down, n);
        }
    }
    pub fn ui_button_all_up(&mut self, _b: u32) {}

    pub fn ui_scroll(&mut self, id: PanelId, h: f32, v: f32) {
        if let Some(p) = self.panel_mut(id) {
            p.scroll(h, v);
        }
    }

    /// Closes panels when something else is clicked. True if the click is used up.
    pub fn ui_click_away(&mut self, on: Option<PanelId>) -> bool {
        let mut eaten = false;
        if self.ui.lock.is_some() {
            return false;
        }
        if self.ui.menus.is_some() && !matches!(on, Some(PanelId::Menu(_))) {
            let from_bar = matches!(self.ui.menus.as_ref().unwrap().owner, MenuOwner::Bar(_));
            if !(from_bar && on == Some(PanelId::Bar)) {
                self.close_menus();
                eaten = on != Some(PanelId::Bar);
            }
        }
        if self.ui.search.is_some() && on != Some(PanelId::Search) {
            self.close_search();
        }
        if self.ui.control.is_some() && !matches!(on, Some(PanelId::Control | PanelId::Menu(_) | PanelId::Bar)) {
            self.ui.control = None;
        }
        if self.ui.notes.center.is_some() && !matches!(on, Some(PanelId::Center | PanelId::Menu(_) | PanelId::Bar)) {
            self.ui.notes.center = None;
        }
        if self.ui.running.panel.is_some() && !matches!(on, Some(PanelId::Running | PanelId::Menu(_) | PanelId::Bar)) {
            self.ui.running.panel = None;
        }
        eaten
    }

    pub fn ui_key(&mut self, k: Key) {
        let u = &self.ui;
        let id = if u.lock.is_some() {
            PanelId::Lock
        } else if u.menus.is_some() {
            return self.menu_key(k);
        } else if u.dialog.is_some() {
            PanelId::Dialog
        } else if u.search.is_some() {
            PanelId::Search
        } else if u.switcher.is_some() {
            PanelId::Switcher
        } else if u.mission.is_some() {
            PanelId::Mission
        } else if u.pad.is_some() {
            PanelId::Pad
        } else {
            return;
        };
        if let Some(p) = self.panel_mut(id) {
            p.key(k);
        }
    }

    /// Paints panels that need it and carries out what the user chose.
    pub fn update_panels(&mut self) {
        for _ in 0..3 {
            let mut acts = vec![];
            self.paint_desk(&mut acts);
            self.paint_bar(&mut acts);
            self.paint_dock(&mut acts);
            self.paint_menus();
            self.paint_search(&mut acts);
            self.paint_pad(&mut acts);
            self.paint_control(&mut acts);
            self.paint_notes(&mut acts);
            self.paint_running(&mut acts);
            self.paint_switcher(&mut acts);
            self.paint_mission(&mut acts);
            self.paint_dialog(&mut acts);
            self.paint_lock(&mut acts);
            self.paint_osd();
            if acts.is_empty() {
                break;
            }
            for a in acts {
                self.act(a);
            }
        }
        if !self.ui.takes_keys() && self.ui.refocus.take().is_some() {
            self.return_focus();
        }
    }

    /// When the next panel wants to redraw by itself.
    pub fn next_wake(&mut self) -> Option<Instant> {
        let mut t: Option<Instant> = None;
        for id in self.panel_ids() {
            if let Some(p) = self.panel_mut(id) {
                let w = if p.dirty { Some(Instant::now()) } else { p.wake };
                t = match (t, w) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (a, b) => a.or(b),
                };
            }
        }
        if let Some(o) = &self.ui.osd {
            t = Some(t.map_or(o.until, |t| t.min(o.until)));
        }
        t
    }

    pub fn act(&mut self, a: Act) {
        // Whatever opens should be seen, so Launchpad makes way for it.
        let opens = match &a {
            Act::Launch(_) | Act::Activate(_) | Act::Open(_) | Act::Focus(_) | Act::Restore(_) | Act::Settings(_) | Act::Delete(_) => true,
            Act::Run(c) => !c[0].starts_with('@'),
            _ => false,
        };
        if opens {
            self.close_pad();
        }
        match a {
            Act::Launch(id) => self.launch(&id, &[]),
            Act::Activate(id) => self.activate_app(&id),
            Act::Open(f) => self.open(&f),
            Act::Focus(id) => self.focus_window(id),
            Act::Restore(id) => self.restore(id),
            Act::Close(id) => self.close_window(id),
            Act::Menu { owner, x, y, min_w, items } => self.open_menu(owner, x, y, min_w, items),
            Act::Set(f) => self.set(f),
            Act::Power(w) => self.power(w),
            Act::Lock => self.lock(),
            Act::Unlock => {
                self.ui.lock = None;
                self.return_focus();
            }
            Act::Shot(area) => self.screenshot(area),
            Act::Search => self.toggle_search(),
            Act::Pad => self.toggle_pad(),
            Act::ClosePanels => {
                self.ui.control = None;
                self.ui.notes.center = None;
                self.ui.running.panel = None;
                self.close_search();
                self.close_pad();
                self.ui.dialog = None;
                self.return_focus();
            }
            Act::Dismiss(id) => self.ui.notes.dismiss(id),
            Act::ClearNotes => self.ui.notes.clear(),
            Act::Run(c) => {
                if let Err(e) = sienna_kit::apps::spawn(&c) {
                    self.notify("Couldn't start that", &e.to_string(), "sienna-settings", "");
                }
            }
            Act::Settings(page) => self.launch("sienna-settings", &[page.to_string()]),
            Act::Delete(id) => self.delete_app(&id),
            Act::Quit(id) => self.quit_app(&id),
            Act::Force(id) => self.force_quit(&id),
            Act::DropApp { app, x, y } => self.drop_app(&app, x, y),
        }
        self.queue_redraw();
    }

    pub fn shortcut(&mut self, s: Shortcut) {
        match s {
            Shortcut::Search => self.toggle_search(),
            Shortcut::Launchpad => self.toggle_pad(),
            Shortcut::Mission => self.toggle_mission(),
            Shortcut::Switch(back) => self.switch_app(back),
            Shortcut::SwitchEnd => self.switch_done(),
            Shortcut::Close => {
                if let Some(f) = self.focus {
                    self.close_window(f);
                }
            }
            Shortcut::Quit => {
                if let Some(g) = self.focus.and_then(|f| self.win(f)).map(|w| w.group()) {
                    self.quit_app(&g);
                }
            }
            Shortcut::Minimize => {
                if let Some(f) = self.focus {
                    self.minimize(f);
                }
            }
            Shortcut::Hide => {
                if let Some(g) = self.focus.and_then(|f| self.win(f)).map(|w| w.group()) {
                    self.hide_app(&g);
                }
            }
            Shortcut::Lock => self.lock(),
            Shortcut::Shot(area) => self.screenshot(area),
            Shortcut::Volume(d) => {
                let v = (self.settings.volume as i32 + d).clamp(0, 100) as u32;
                self.set(|s| {
                    s.volume = v;
                    s.muted = false;
                });
                self.show_osd(if v == 0 { "speaker-off" } else { "speaker" }, v as f32 / 100.0);
            }
            Shortcut::Mute => {
                let m = !self.settings.muted;
                self.set(|s| s.muted = m);
                let v = self.settings.volume as f32 / 100.0;
                self.show_osd(if m { "speaker-off" } else { "speaker" }, if m { 0.0 } else { v });
            }
            Shortcut::Tile(w) => {
                if let Some(f) = self.focus {
                    self.window_action(f, w);
                }
            }
            Shortcut::Fullscreen => {
                if let Some(f) = self.focus {
                    self.window_action(f, "full");
                }
            }
            Shortcut::Terminal => self.launch("sienna-terminal", &[]),
            Shortcut::Files => self.launch("sienna-files", &[]),
            Shortcut::Settings => self.activate_app("sienna-settings"),
            Shortcut::ForceQuit => self.toggle_running(),
            Shortcut::Vt(n) => {
                if let Some(b) = &mut self.backend {
                    b.change_vt(n);
                }
            }
        }
    }

    pub fn show_osd(&mut self, icon: &'static str, value: f32) {
        let r = Rect::new(self.size.0 - 256.0, BAR_H + 10.0, 244.0, 56.0);
        let mut o = self.ui.osd.take().unwrap_or_else(|| Osd { panel: Panel::at(r), icon, value, until: Instant::now() });
        o.icon = icon;
        o.value = value;
        o.until = Instant::now() + Duration::from_millis(1500);
        o.panel.dirty = true;
        self.ui.osd = Some(o);
        self.queue_redraw();
    }
    fn paint_osd(&mut self) {
        let th = self.theme();
        let (scale, time) = (self.scale, self.time());
        if let Some(o) = &mut self.ui.osd {
            if o.until <= Instant::now() {
                self.ui.osd = None;
                self.redraw = true;
                return;
            }
            if o.panel.due() {
                let (icon, v) = (o.icon, o.value);
                o.panel.paint(th, scale, time, |ui| {
                    let b = ui.bounds();
                    card(ui.cv, &th, b, 16.0);
                    ui.cv.symbol(icon, Rect::new(14.0, 17.0, 22.0, 22.0), th.text.fade(0.8), 1.1);
                    ui.progress(Rect::new(48.0, 25.0, b.w - 66.0, 6.0), v);
                });
            }
        }
    }

    pub fn launch(&mut self, id: &str, files: &[String]) {
        if id == "sienna-launcher" {
            return self.toggle_pad();
        }
        let Some(a) = self.apps.iter().find(|a| a.id == id).cloned().or_else(|| sienna_kit::apps::find(id)) else {
            self.notify("App not found", &format!("{id} isn't installed any more."), "sienna-store", "");
            return;
        };
        self.launching.push((a.id.clone(), Instant::now()));
        self.ui.dock.bounce(&a.id);
        if let Err(e) = sienna_kit::apps::launch(&a, files) {
            self.launching.retain(|l| l.0 != a.id);
            self.notify(&format!("{} couldn't open", a.name), &e.to_string(), &a.icon, "");
        }
        self.queue_redraw();
    }
    pub fn open(&mut self, target: &str) {
        if let Err(e) = sienna_kit::apps::open(target) {
            self.notify("Can't open that", &e, "sienna-files", "");
        }
    }

    /// A window of its own works out what came with the app, and asks.
    pub fn delete_app(&mut self, id: &str) {
        if let Err(e) = sienna_kit::apps::spawn_str(&["sienna-apps", "delete", id]) {
            self.notify("Couldn't start that", &e.to_string(), "sienna-trash", "");
        }
    }
    /// Dragging an app to the Bin deletes it; dragging it to the Dock keeps it there.
    pub fn drop_app(&mut self, id: &str, x: f32, y: f32) {
        match self.ui.dock.spot(x, y) {
            Some((_, dock::Kind::Trash)) => self.act(Act::Delete(id.into())),
            Some((at, _)) => self.pin(id, Some(at)),
            None => {}
        }
        self.queue_redraw();
    }
    /// Puts an app in the Dock at a place, moves it there, or takes it out.
    pub fn pin(&mut self, id: &str, at: Option<usize>) {
        let a = id.to_string();
        self.set(move |s| {
            let old = s.dock_pins.iter().position(|p| *p == a);
            if let Some(o) = old {
                s.dock_pins.remove(o);
            }
            if let Some(at) = at {
                let at = if old.is_some_and(|o| o < at) { at - 1 } else { at }.min(s.dock_pins.len());
                s.dock_pins.insert(at, a);
            }
        });
        self.ui.dock.items_dirty = true;
        self.ui.dock.dirty = true;
    }

    pub fn hide_app(&mut self, group: &str) {
        let ids: Vec<u64> = self.wins.iter().filter(|w| w.visible() && w.group() == group).map(|w| w.id).collect();
        for i in ids {
            self.minimize(i);
        }
    }

    pub fn power(&mut self, what: &str) {
        match what {
            "logout" => self.stop = true,
            "sleep" => {
                self.lock();
                let _ = sienna_kit::apps::spawn_str(&["systemctl", "suspend"]);
            }
            "windows" => {
                let _ = sienna_kit::apps::spawn_str(&["sienna-apps", "swap", "--now"]);
            }
            // On a real PC a plain restart would go to Windows.
            "restart" if crate::system::on_pc() => {
                let _ = sienna_kit::apps::spawn_str(&["sienna-apps", "swap", "--again"]);
            }
            "restart" => {
                let _ = sienna_kit::apps::spawn_str(&["systemctl", "reboot"]);
            }
            "off" => {
                let _ = sienna_kit::apps::spawn_str(&["systemctl", "poweroff"]);
            }
            _ => {}
        }
    }

    /// Everything above the app windows, front first.
    pub fn panel_elements(&mut self, gfx: &mut Gfx, out: &mut Vec<Elem>) {
        let s = self.scale;
        let screen = self.size;
        let immersed = self.immersed();
        let anim = self.settings.animations;
        let k = |age: f32, secs: f32| if anim { ease_in(age, secs) } else { 1.0 };
        let mut moving = false;
        let u = &mut self.ui;
        if let Some(l) = &mut u.lock {
            let a = k(l.panel.age(), 0.25);
            moving |= a < 1.0;
            l.panel.push(gfx, s, PanelLook { radius: 0.0, glass: true, shadow: false, alpha: a, zoom: 1.0, dy: 0.0, rect: None }, out);
            if a >= 1.0 {
                return;
            }
        }
        if let Some(m) = &mut u.menus {
            for l in m.levels.iter_mut().rev() {
                l.panel.push(gfx, s, PanelLook::card(9.0), out);
            }
        }
        if let Some(p) = &mut u.dialog {
            let a = k(p.panel.age(), 0.16);
            moving |= a < 1.0;
            p.panel.push(gfx, s, PanelLook { zoom: 0.94 + 0.06 * a, ..PanelLook::card(16.0).alpha(a) }, out);
        }
        if let Some(p) = &mut u.search {
            let a = k(p.panel.age(), 0.12);
            moving |= a < 1.0;
            p.panel.push(gfx, s, PanelLook { zoom: 0.97 + 0.03 * a, ..PanelLook::card(22.0).alpha(a) }, out);
        }
        if let Some(p) = &mut u.osd {
            let left = p.until.saturating_duration_since(Instant::now()).as_secs_f32();
            let a = k(p.panel.age(), 0.15).min((left / 0.25).min(1.0));
            moving |= a < 1.0;
            p.panel.push(gfx, s, PanelLook::card(16.0).alpha(a), out);
        }
        for b in &mut u.notes.banners {
            let a = k(b.panel.age(), 0.28);
            moving |= a < 1.0;
            let mut look = PanelLook::card(16.0).alpha(a.min(b.fade()));
            look.dy = 0.0;
            let home = b.panel.rect;
            b.panel.rect.x = home.x + (1.0 - a) * 90.0;
            b.panel.push(gfx, s, look, out);
            b.panel.rect = home;
            moving |= b.fade() < 1.0;
        }
        if let Some(p) = &mut u.control {
            let a = k(p.panel.age(), 0.14);
            moving |= a < 1.0;
            p.panel.push(gfx, s, PanelLook { dy: (a - 1.0) * 8.0, ..PanelLook::card(20.0).alpha(a) }, out);
        }
        if let Some(p) = &mut u.notes.center {
            let a = k(p.age(), 0.16);
            moving |= a < 1.0;
            p.push(gfx, s, PanelLook { dy: (a - 1.0) * 8.0, ..PanelLook::card(20.0).alpha(a) }, out);
        }
        if let Some(p) = &mut u.running.panel {
            let a = k(p.age(), 0.14);
            moving |= a < 1.0;
            p.push(gfx, s, PanelLook { dy: (a - 1.0) * 8.0, ..PanelLook::card(20.0).alpha(a) }, out);
        }
        if let Some(p) = &mut u.switcher {
            p.panel.push(gfx, s, PanelLook::card(24.0), out);
        }
        if !immersed || u.dock.revealed() {
            moving |= u.dock.push(gfx, s, screen, &self.settings, out);
        }
        if let Some(m) = &mut u.mission {
            moving |= m.push(gfx, s, &mut self.wins, out);
        }
        if let Some(p) = &mut u.pad {
            moving |= p.push(gfx, s, anim, out);
        }
        if !immersed {
            u.bar.panel.push(gfx, s, PanelLook { radius: 0.0, glass: true, shadow: false, alpha: 1.0, zoom: 1.0, dy: 0.0, rect: None }, out);
        }
        if let Some((_, p)) = &mut u.hint {
            let a = k(p.age(), 0.14);
            moving |= a < 1.0;
            if p.dirty {
                let th = Theme::of(&self.settings);
                p.paint(th, s, 0.0, |ui| {
                    let b = ui.bounds();
                    ui.cv.fill(b, 12.0, th.accent.alpha(0.18));
                    ui.cv.stroke(b, 12.0, 1.5, Color::white(0.55));
                });
            }
            p.push(gfx, s, PanelLook { shadow: false, ..PanelLook::card(12.0).alpha(a * 0.9) }, out);
        }
        if moving {
            self.redraw = true;
        }
    }
}
