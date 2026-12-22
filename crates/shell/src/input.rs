//! Mouse and keyboard: decides whether the desktop or an app gets each event.

use crate::shell::PanelId;
use crate::state::{next_serial, Drag, Sienna};
use crate::windows::{Deco, TITLE_H};
use sienna_kit::{Key, Mods, Sym};
use smithay::{
    backend::input::{
        AbsolutePositionEvent, Axis, AxisSource, ButtonState, Event, InputBackend, InputEvent, KeyState, KeyboardKeyEvent, Keycode,
        PointerAxisEvent, PointerButtonEvent, PointerMotionEvent,
    },
    input::{
        keyboard::{xkb, FilterResult, Keysym},
        pointer::{AxisFrame, ButtonEvent, CursorIcon, MotionEvent, RelativeMotionEvent},
    },
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Point},
    wayland::{compositor::with_states, pointer_constraints::{with_pointer_constraint, PointerConstraint}},
};
use std::time::{Duration, Instant};

pub const LEFT: u32 = 0x110;
pub const RIGHT: u32 = 0x111;

pub enum Hit {
    Desktop,
    Panel(PanelId),
    Light(u64, usize),
    Bar(u64),
    Edge(u64, (i8, i8)),
    Surface(u64, WlSurface, Point<f64, Logical>),
    Layer(WlSurface, Point<f64, Logical>),
}

enum KeyAct {
    Forward,
    Panel(Key),
    Do(Shortcut),
    Eat,
}

#[derive(Clone, Copy, Debug)]
pub enum Shortcut {
    Search,
    Launchpad,
    Mission,
    Switch(bool),
    SwitchEnd,
    Close,
    Quit,
    Minimize,
    Hide,
    Lock,
    Shot(bool),
    Volume(i32),
    Mute,
    Tile(&'static str),
    Terminal,
    Files,
    Settings,
    ForceQuit,
    Fullscreen,
    Vt(i32),
}

impl Sienna {
    pub fn on_input<B: InputBackend>(&mut self, ev: InputEvent<B>) {
        match ev {
            InputEvent::Keyboard { event } => self.on_key(event.key_code(), event.state()),
            InputEvent::PointerMotion { event } => {
                let (d, raw) = (event.delta(), event.delta_unaccel());
                self.on_motion_rel(d, raw, event.time());
            }
            InputEvent::PointerMotionAbsolute { event } => {
                let x = event.x_transformed(100_000) as f32 / 100_000.0 * self.size.0;
                let y = event.y_transformed(100_000) as f32 / 100_000.0 * self.size.1;
                self.on_motion(x, y);
            }
            InputEvent::PointerButton { event } => self.on_button(event.button_code(), event.state() == ButtonState::Pressed),
            InputEvent::PointerAxis { event } => {
                let get = |a: Axis| {
                    let v = event.amount_v120(a).unwrap_or(0.0);
                    let px = event.amount(a).unwrap_or(v / 120.0 * 15.0);
                    (px, v)
                };
                self.on_axis(get(Axis::Horizontal), get(Axis::Vertical), event.source());
            }
            _ => {}
        }
    }

    // -------------------------------------------------------------- mouse

    fn on_motion_rel(&mut self, d: Point<f64, Logical>, raw: Point<f64, Logical>, utime: u64) {
        let p = self.pointer.clone();
        // Games can lock the pointer in place and just read its movement.
        if let Some((s, _)) = self.surface_under().filter(|_| self.drag.is_none()) {
            let locked = with_pointer_constraint(&s, &p, |c| c.is_some_and(|c| c.is_active() && matches!(&*c, PointerConstraint::Locked(_))));
            p.relative_motion(self, Some((s.clone(), (0.0, 0.0).into())), &RelativeMotionEvent { delta: d, delta_unaccel: raw, utime });
            if locked {
                p.frame(self);
                return;
            }
        }
        let (x, y) = (self.ptr.0 + d.x as f32, self.ptr.1 + d.y as f32);
        self.on_motion(x, y);
    }

    pub fn on_motion(&mut self, x: f32, y: f32) {
        self.ptr = (x.clamp(0.0, self.size.0 - 1.0), y.clamp(0.0, self.size.1 - 1.0));
        self.last_input = Instant::now();
        self.cursor_hidden = false;
        let (x, y) = self.ptr;
        self.redraw = true;

        match &self.drag {
            Some(Drag::Panel(p)) => {
                let p = *p;
                return self.ui_motion(Some(p));
            }
            Some(Drag::Light { win, which }) => {
                let (win, which) = (*win, *which);
                let on = matches!(self.hit(x, y), Hit::Light(w, i) if w == win && i == which);
                if let Some(w) = self.win_mut(win) {
                    let p = on.then_some(which);
                    if w.press_light != p {
                        w.press_light = p;
                        w.stale = true;
                    }
                }
                return;
            }
            Some(_) => return self.drag_moved(),
            None => {}
        }

        let grabbed = self.pointer.is_grabbed();
        let hit = self.hit(x, y);
        let mut focus = None;
        let mut icon = None;
        let mut panel = None;
        let mut lights = None;
        match hit {
            // Files can go onto what's in the Dock, so it reacts to those too.
            Hit::Panel(PanelId::Dock) if self.ui.files.is_some() => panel = Some(PanelId::Dock),
            Hit::Panel(p) if !grabbed => {
                panel = Some(p);
                icon = Some(CursorIcon::Default);
            }
            Hit::Light(id, _) if !grabbed => {
                lights = Some(id);
                icon = Some(CursorIcon::Default);
            }
            Hit::Edge(_, e) if !grabbed => {
                icon = Some(match e {
                    (0, _) => CursorIcon::NsResize,
                    (_, 0) => CursorIcon::EwResize,
                    (a, b) if a == b => CursorIcon::NwseResize,
                    _ => CursorIcon::NeswResize,
                });
            }
            Hit::Surface(_, s, l) | Hit::Layer(s, l) => focus = Some((s, l)),
            Hit::Desktop if !grabbed => {
                panel = Some(PanelId::Desktop);
                icon = Some(CursorIcon::Default);
            }
            _ => icon = Some(CursorIcon::Default),
        }
        self.shell_cursor = icon;
        for w in &mut self.wins {
            let h = lights == Some(w.id);
            if w.hover_lights != h {
                w.hover_lights = h;
                w.stale = true;
            }
        }
        self.ui_motion(panel);
        let p = self.pointer.clone();
        let ev = MotionEvent { location: (x as f64, y as f64).into(), serial: next_serial(), time: self.millis() };
        let entered = focus.clone();
        p.motion(self, focus, &ev);
        p.frame(self);
        if self.ui.files.is_some() {
            return self.drag_over();
        }
        if let Some((s, _)) = entered {
            with_pointer_constraint(&s, &p, |c| {
                if let Some(c) = c.filter(|c| !c.is_active()) {
                    c.activate();
                }
            });
        }
    }

    /// Windows can appear, move or go away under a pointer that stays still.
    pub fn refresh_pointer(&mut self) {
        if self.drag.is_some() || self.ui.lock.is_some() || self.pointer.is_grabbed() {
            return;
        }
        let now = self.surface_under().map(|(s, _)| s);
        if now == self.pointer.current_focus() {
            self.pointer_told = None;
        } else if self.pointer_told != Some(now.clone()) {
            self.pointer_told = Some(now);
            let kept = (self.last_input, self.cursor_hidden);
            self.on_motion(self.ptr.0, self.ptr.1);
            (self.last_input, self.cursor_hidden) = kept;
        }
    }

    fn surface_under(&self) -> Option<(WlSurface, Point<f64, Logical>)> {
        match self.hit(self.ptr.0, self.ptr.1) {
            Hit::Surface(_, s, l) | Hit::Layer(s, l) => Some((s, l)),
            _ => None,
        }
    }

    /// What's under a point on screen.
    pub fn hit(&self, x: f32, y: f32) -> Hit {
        if let Some(p) = self.ui_hit(x, y) {
            return Hit::Panel(p);
        }
        if let Some((s, l)) = self.layer_at(x, y, true) {
            return Hit::Layer(s, l);
        }
        for w in self.wins.iter().rev().filter(|w| w.visible() && !w.gone) {
            // Pop-ups can stick out of the window, so they're checked first.
            if let Some((s, l)) = w.surface_at(x, y) {
                let in_popup = !w.content().contains(x, y)
                    || smithay::desktop::PopupManager::popups_for_surface(w.toplevel.wl_surface()).any(|(p, _)| crate::state::root_of(&s) == *p.wl_surface());
                if in_popup {
                    return Hit::Surface(w.id, s, l);
                }
            }
            let r = w.rect;
            if w.has_lights() && r.contains(x, y) {
                for i in 0..3 {
                    let (cx, cy) = w.light(i);
                    if (x - cx).abs() <= 9.0 && (y - cy).abs() <= 9.0 {
                        return Hit::Light(w.id, i);
                    }
                }
            }
            if !w.fullscreen && !w.maximized && w.resizable() && r.inset(-6.0).contains(x, y) {
                let near = 3.0;
                let corner = 14.0;
                let ex = if x < r.x + near { -1 } else if x > r.right() - near { 1 } else { 0 };
                let ey = if y < r.y + near { -1 } else if y > r.bottom() - near { 1 } else { 0 };
                if ex != 0 || ey != 0 {
                    // Corners are bigger targets than the sides.
                    let cx = if x < r.x + corner { -1 } else if x > r.right() - corner { 1 } else { 0 };
                    let cy = if y < r.y + corner { -1 } else if y > r.bottom() - corner { 1 } else { 0 };
                    let e = if cx != 0 && cy != 0 { (cx, cy) } else { (ex, ey) };
                    return Hit::Edge(w.id, e);
                }
            }
            if !r.contains(x, y) {
                continue;
            }
            if w.deco == Deco::Server && !w.fullscreen && y < r.y + TITLE_H {
                return Hit::Bar(w.id);
            }
            if let Some((s, l)) = w.surface_at(x, y) {
                return Hit::Surface(w.id, s, l);
            }
            return Hit::Bar(w.id);
        }
        if let Some((s, l)) = self.layer_at(x, y, false) {
            return Hit::Layer(s, l);
        }
        Hit::Desktop
    }

    pub fn on_button(&mut self, button: u32, down: bool) {
        self.last_input = Instant::now();
        let (x, y) = self.ptr;
        self.queue_redraw();
        let p = self.pointer.clone();
        let state = if down { ButtonState::Pressed } else { ButtonState::Released };
        if down {
            let near = (self.last_press.1 .0 - x).abs() < 5.0 && (self.last_press.1 .1 - y).abs() < 5.0;
            let n = if button == LEFT && near && self.last_press.0.elapsed() < Duration::from_millis(420) { self.last_press.2 + 1 } else { 1 };
            self.last_press = (Instant::now(), (x, y), n);
        }
        if !down {
            match self.drag.clone() {
                Some(Drag::Panel(id)) => {
                    self.drag = None;
                    self.ui_button(id, button, false);
                    self.pass_button(button, state);
                    self.on_motion(x, y);
                    return;
                }
                Some(Drag::Light { win, which }) => {
                    self.drag = None;
                    let fire = self.win(win).is_some_and(|w| w.press_light == Some(which));
                    if let Some(w) = self.win_mut(win) {
                        w.press_light = None;
                        w.stale = true;
                    }
                    if fire {
                        match which {
                            0 => self.close_window(win),
                            1 => self.minimize(win),
                            _ => self.zoom(win),
                        }
                    }
                    self.pass_button(button, state);
                    return;
                }
                Some(_) => {
                    if button == LEFT {
                        self.drag_ended();
                    }
                    self.pass_button(button, state);
                    self.on_motion(x, y);
                    return;
                }
                None => {}
            }
            if button == LEFT {
                self.drop_files();
            }
            self.pass_button(button, state);
            self.ui_button_all_up(button);
            return;
        }

        if p.is_grabbed() {
            return self.pass_button(button, state);
        }
        let hit = self.hit(x, y);
        // A click anywhere else closes menus and panels.
        let on = if let Hit::Panel(id) = &hit { Some(*id) } else { None };
        if self.ui_click_away(on) {
            return;
        }
        let super_drag = self.mods().logo;
        match hit {
            Hit::Panel(id) => {
                self.drag = Some(Drag::Panel(id));
                self.ui_button(id, button, true);
            }
            Hit::Light(id, i) => {
                self.focus_window(id);
                if button == LEFT {
                    self.drag = Some(Drag::Light { win: id, which: i });
                    if let Some(w) = self.win_mut(id) {
                        w.press_light = Some(i);
                        w.stale = true;
                    }
                } else if button == RIGHT {
                    self.window_menu(id);
                }
            }
            Hit::Bar(id) => {
                self.focus_window(id);
                if button == LEFT {
                    if self.last_press.2 == 2 {
                        self.zoom(id);
                    } else {
                        self.start_move(id);
                    }
                } else if button == RIGHT {
                    self.window_menu(id);
                }
            }
            Hit::Edge(id, e) => {
                if button == LEFT {
                    self.start_resize(id, e);
                }
            }
            Hit::Surface(id, ..) => {
                if self.focus != Some(id) {
                    self.focus_window(id);
                }
                if super_drag && button == LEFT {
                    return self.start_move(id);
                }
                if super_drag && button == RIGHT {
                    return self.start_resize(id, (1, 1));
                }
                self.pass_button(button, state);
            }
            Hit::Layer(..) => self.pass_button(button, state),
            Hit::Desktop => {
                self.drag = Some(Drag::Panel(PanelId::Desktop));
                self.ui_button(PanelId::Desktop, button, true);
            }
        }
    }

    pub fn pass_button(&mut self, button: u32, state: ButtonState) {
        let p = self.pointer.clone();
        let ev = ButtonEvent { button, state, serial: next_serial(), time: self.millis() };
        p.button(self, &ev);
        p.frame(self);
    }

    pub fn on_axis(&mut self, h: (f64, f64), v: (f64, f64), src: AxisSource) {
        self.last_input = Instant::now();
        self.queue_redraw();
        let k = self.settings.scroll_speed as f64;
        let hit = self.hit(self.ptr.0, self.ptr.1);
        if let Hit::Panel(id) = hit {
            let f = |a: (f64, f64)| (if a.1 != 0.0 { a.1 / 120.0 * 56.0 } else { a.0 } * k) as f32;
            return self.ui_scroll(id, f(h), f(v));
        }
        let mut fr = AxisFrame::new(self.millis()).source(src);
        for (a, (px, v120)) in [(Axis::Horizontal, h), (Axis::Vertical, v)] {
            if px != 0.0 {
                fr = fr.value(a, px * k);
                if v120 != 0.0 {
                    fr = fr.v120(a, (v120 * k) as i32);
                }
            } else if src == AxisSource::Finger {
                fr = fr.stop(a);
            }
        }
        let p = self.pointer.clone();
        p.axis(self, fr);
        p.frame(self);
    }

    // ----------------------------------------------------------- keyboard

    pub fn mods(&self) -> Mods {
        let m = self.keyboard.modifier_state();
        Mods { ctrl: m.ctrl, shift: m.shift, alt: m.alt, logo: m.logo }
    }

    pub fn on_key(&mut self, code: Keycode, state: KeyState) {
        self.last_input = Instant::now();
        let kb = self.keyboard.clone();
        let time = self.millis();
        let panel = self.ui.takes_keys();
        let locked = self.ui.lock.is_some();
        let switching = self.ui.switching();
        let tapped = &mut self.ui.super_tap;
        let is_super = matches!(code.raw(), 133 | 134);
        // Tapping the Windows/Command key by itself opens Launchpad.
        let mut tap = false;
        if state == KeyState::Pressed {
            *tapped = is_super.then(Instant::now);
        } else if is_super {
            tap = tapped.take().is_some_and(|t| t.elapsed() < Duration::from_millis(350));
        }
        let act = kb.input::<KeyAct, _>(self, code, state, next_serial(), time, |_, m, h| {
            let sym = h.modified_sym();
            let raw = h.raw_latin_sym_or_raw_current_sym().unwrap_or(sym);
            if state == KeyState::Released {
                if switching && matches!(sym, Keysym::Alt_L | Keysym::Alt_R | Keysym::Meta_L | Keysym::Meta_R) {
                    return FilterResult::Intercept(KeyAct::Do(Shortcut::SwitchEnd));
                }
                if tap && !locked {
                    return FilterResult::Intercept(KeyAct::Do(Shortcut::Launchpad));
                }
                return if panel { FilterResult::Intercept(KeyAct::Eat) } else { FilterResult::Forward };
            }
            let r = raw.raw();
            if m.ctrl && m.alt && (Keysym::F1.raw()..=Keysym::F12.raw()).contains(&r) {
                return FilterResult::Intercept(KeyAct::Do(Shortcut::Vt((r - Keysym::F1.raw() + 1) as i32)));
            }
            if (Keysym::XF86_Switch_VT_1.raw()..=Keysym::XF86_Switch_VT_12.raw()).contains(&sym.raw()) {
                return FilterResult::Intercept(KeyAct::Do(Shortcut::Vt((sym.raw() - Keysym::XF86_Switch_VT_1.raw() + 1) as i32)));
            }
            if !locked {
                if let Some(s) = shortcut(raw, m.ctrl, m.alt, m.shift, m.logo, switching) {
                    return FilterResult::Intercept(KeyAct::Do(s));
                }
            }
            if panel {
                let text = Some(xkb::keysym_to_utf8(sym).trim_end_matches('\0').to_string()).filter(|t| !t.is_empty() && !t.chars().any(|c| c.is_control()));
                let mods = Mods { ctrl: m.ctrl, shift: m.shift, alt: m.alt, logo: m.logo };
                return FilterResult::Intercept(KeyAct::Panel(Key { sym: to_sym(sym), text, mods }));
            }
            FilterResult::Forward
        });
        if state == KeyState::Pressed && code.raw() == 9 && self.cancel_drag() {
            return; // Escape puts files back where they were.
        }
        if self.ui.files.is_some() {
            // Ctrl and Shift change what letting go will do.
            self.on_motion(self.ptr.0, self.ptr.1);
        }
        match act {
            Some(KeyAct::Panel(k)) => self.ui_key(k),
            Some(KeyAct::Do(s)) => self.shortcut(s),
            Some(KeyAct::Forward | KeyAct::Eat) => {}
            None => {
                if state == KeyState::Pressed && !is_modifier(code) {
                    self.cursor_hidden = self.cursor_hidden || self.focus.is_some() && !self.mods().ctrl && !self.mods().alt;
                }
            }
        }
        self.queue_redraw();
    }

    fn layer_at(&self, x: f32, y: f32, top: bool) -> Option<(WlSurface, Point<f64, Logical>)> {
        use smithay::desktop::{layer_map_for_output, WindowSurfaceType};
        use smithay::wayland::shell::wlr_layer::Layer;
        let m = layer_map_for_output(&self.output);
        let ls: &[Layer] = if top { &[Layer::Overlay, Layer::Top] } else { &[Layer::Bottom, Layer::Background] };
        for l in ls {
            for s in m.layers_on(*l).rev() {
                let g = m.layer_geometry(s)?;
                let p = Point::<f64, Logical>::from((x as f64, y as f64)) - g.loc.to_f64();
                if let Some((sf, loc)) = s.surface_under(p, WindowSurfaceType::ALL) {
                    return Some((sf, (loc + g.loc).to_f64()));
                }
            }
        }
        None
    }
}

fn is_modifier(c: Keycode) -> bool {
    matches!(c.raw(), 37 | 50 | 62 | 64 | 66 | 105 | 108 | 133 | 134)
}

fn shortcut(k: Keysym, ctrl: bool, alt: bool, shift: bool, logo: bool, switching: bool) -> Option<Shortcut> {
    use Shortcut as S;
    let none = !ctrl && !alt && !logo;
    Some(match k {
        Keysym::space if logo || (ctrl && !alt && !shift) => S::Search,
        Keysym::Tab | Keysym::ISO_Left_Tab if alt || logo => S::Switch(shift),
        Keysym::grave if alt => S::Switch(true),
        Keysym::F3 if none => S::Mission,
        Keysym::F4 if none => S::Launchpad,
        Keysym::F4 if alt => S::Close,
        Keysym::Escape if switching => S::SwitchEnd,
        Keysym::Escape if alt && logo || ctrl && shift => S::ForceQuit,
        Keysym::l if logo => S::Lock,
        Keysym::q if logo => S::Quit,
        Keysym::w if logo => S::Close,
        Keysym::m if logo => S::Minimize,
        Keysym::h if logo => S::Hide,
        Keysym::e if logo => S::Files,
        Keysym::i | Keysym::comma if logo => S::Settings,
        Keysym::t if logo || (ctrl && alt) => S::Terminal,
        Keysym::Print => S::Shot(shift || alt),
        Keysym::s if logo && shift => S::Shot(false),
        Keysym::numbersign | Keysym::_3 if logo && shift => S::Shot(false),
        Keysym::dollar | Keysym::_4 if logo && shift => S::Shot(true),
        Keysym::Left if logo => S::Tile("left"),
        Keysym::Right if logo => S::Tile("right"),
        Keysym::Up if logo => S::Tile("zoom"),
        Keysym::Down if logo => S::Minimize,
        Keysym::f if logo && ctrl => S::Fullscreen,
        Keysym::XF86_AudioRaiseVolume => S::Volume(6),
        Keysym::XF86_AudioLowerVolume => S::Volume(-6),
        Keysym::XF86_AudioMute => S::Mute,
        _ => return None,
    })
}

pub fn to_sym(k: Keysym) -> Sym {
    match k {
        Keysym::Return | Keysym::KP_Enter => Sym::Enter,
        Keysym::Escape => Sym::Escape,
        Keysym::BackSpace => Sym::Backspace,
        Keysym::Delete => Sym::Delete,
        Keysym::Tab | Keysym::ISO_Left_Tab => Sym::Tab,
        Keysym::Left => Sym::Left,
        Keysym::Right => Sym::Right,
        Keysym::Up => Sym::Up,
        Keysym::Down => Sym::Down,
        Keysym::Home => Sym::Home,
        Keysym::End => Sym::End,
        Keysym::Page_Up => Sym::PageUp,
        Keysym::Page_Down => Sym::PageDown,
        k => k.key_char().map_or(Sym::Other, Sym::Char),
    }
}

/// Asks whether a surface wants the pointer hidden while typing.
#[allow(dead_code)]
pub fn has_role(s: &WlSurface, role: &str) -> bool {
    with_states(s, |st| st.role == Some(role))
}
