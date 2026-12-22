//! The dock: pinned and running apps, minimised windows and the bin.

use super::{Act, MenuOwner, Panel};
use crate::render::{Elem, Gfx};
use crate::state::Sienna;
use crate::windows::Win;
use sienna_kit::{icons, text, Align, Color, Image, MenuItem as M, Rect, Settings, TextStyle};
use smithay::backend::renderer::element::Id;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

const GAP: f32 = 5.0;
const PAD: f32 = 7.0;
const FOOT: f32 = 6.0;
/// Room above the dock for magnified icons, labels and bouncing.
const HEAD: f32 = 96.0;

#[derive(Clone, PartialEq, Debug)]
pub enum Kind {
    App(String),
    Window(u64),
    Trash,
    Line,
}

#[derive(Clone)]
struct Item {
    kind: Kind,
    name: String,
    icon: String,
    running: bool,
    thumb: Option<Rc<Image>>,
}

pub struct Dock {
    pub panel: Panel,
    pub dirty: bool,
    pub items_dirty: bool,
    items: Vec<Item>,
    /// The bar itself, in screen points.
    pub rect: Rect,
    spots: Vec<Rect>,
    mag: f32,
    inside: bool,
    mx: f32,
    bounce: HashMap<String, Instant>,
    pub thumbs: HashMap<u64, Rc<Image>>,
    glass: Id,
    shadow: Id,
    /// 1 = fully on screen.
    reveal: f32,
    reveal_goal: f32,
    last: Instant,
    pub trash_full: bool,
    hidden_by_app: bool,
    press: Option<(usize, f32)>,
    /// What dragged files would go to.
    aim: Option<Kind>,
}

impl Default for Dock {
    fn default() -> Self {
        Self {
            panel: Panel::default(),
            dirty: true,
            items_dirty: true,
            items: vec![],
            rect: Rect::default(),
            spots: vec![],
            mag: 0.0,
            inside: false,
            mx: 0.0,
            bounce: HashMap::new(),
            thumbs: HashMap::new(),
            glass: Id::new(),
            shadow: Id::new(),
            reveal: 1.0,
            reveal_goal: 1.0,
            last: Instant::now(),
            trash_full: false,
            hidden_by_app: false,
            press: None,
            aim: None,
        }
    }
}

pub fn height(s: &Settings) -> f32 {
    s.dock_size + PAD * 2.0 + 3.0
}

impl Dock {
    pub fn hit(&self, x: f32, y: f32) -> bool {
        if self.reveal < 0.5 {
            return false;
        }
        self.rect.inset_xy(-2.0, -2.0).contains(x, y)
            || (y >= self.rect.y - 2.0 && x >= self.rect.x && x <= self.rect.right())
            || (self.inside && self.spots.iter().any(|s| s.contains(x, y)))
    }
    /// The icon at a point on screen, counted among the apps, and what it is.
    pub fn spot(&self, x: f32, y: f32) -> Option<(usize, Kind)> {
        if self.reveal < 0.5 || y < self.rect.y - 8.0 || x < self.rect.x || x > self.rect.right() {
            return None;
        }
        let i = self.spots.iter().position(|s| x < s.right() + GAP / 2.0).unwrap_or(self.spots.len().checked_sub(1)?);
        let apps = |to: usize| self.items[..to].iter().filter(|i| matches!(i.kind, Kind::App(_))).count();
        let kind = self.items[i].kind.clone();
        let after = matches!(kind, Kind::App(_)) && x > self.spots[i].cx();
        Some((apps(i) + after as usize, kind))
    }
    pub fn aim(&mut self, k: Option<Kind>) {
        if self.aim != k {
            self.aim = k;
            self.dirty = true;
        }
    }
    pub fn revealed(&self) -> bool {
        self.reveal > 0.01
    }
    pub fn pointer(&mut self, x: f32, y: f32, on: bool, screen: (f32, f32), set: &Settings) {
        if on != self.inside || on && (x - self.mx).abs() > 0.1 {
            self.dirty = true;
        }
        self.inside = on;
        if on {
            self.mx = x;
        }
        let near = y >= screen.1 - 3.0 || on;
        self.reveal_goal = if near || !set.dock_autohide && !self.hidden_by_app { 1.0 } else { 0.0 };
    }
    pub fn bounce(&mut self, app: &str) {
        self.bounce.insert(app.into(), Instant::now());
        self.dirty = true;
    }

    /// Where a window's thumbnail is, or will be once it's minimised.
    pub fn minimize_target(&self, screen: (f32, f32), set: &Settings, _wins: &[Win], id: u64) -> Rect {
        let s = set.dock_size;
        if let Some(i) = self.items.iter().position(|i| i.kind == Kind::Window(id)) {
            if let Some(r) = self.spots.get(i) {
                return r.inset(s * 0.12);
            }
        }
        // Just left of the bin.
        let y = screen.1 - FOOT - PAD - 3.0 - s;
        let x = self.spots.last().map_or(screen.0 / 2.0, |r| r.x) - s * 0.2;
        Rect::new(x, y, s * 0.8, s * 0.8)
    }

    fn rebuild(&mut self, st: &Sienna) {
        self.items_dirty = false;
        let apps = &st.apps;
        let mut items = vec![];
        let running: Vec<(String, String, String)> = {
            let mut v: Vec<(String, String, String)> = vec![];
            for w in st.wins.iter().filter(|w| w.mapped && !w.gone && !w.question()) {
                let g = w.group();
                if !v.iter().any(|x| x.0 == g) {
                    v.push((g, w.name(), w.icon()));
                }
            }
            // Still running without a window: they keep their dot, so there's
            // something to right-click and quit.
            for p in st.in_background() {
                if let Some(a) = apps.iter().find(|a| a.id == p.id) {
                    v.push((p.id, a.name.clone(), a.icon.clone()));
                }
            }
            v
        };
        for p in &st.settings.dock_pins {
            if let Some(a) = apps.iter().find(|a| a.id == *p) {
                items.push(Item { kind: Kind::App(a.id.clone()), name: a.name.clone(), icon: a.icon.clone(), running: running.iter().any(|r| r.0 == a.id), thumb: None });
            }
        }
        // Keep running apps in the order they first appeared.
        let mut extra: Vec<Item> = vec![];
        let old: Vec<String> = self.items.iter().filter_map(|i| if let Kind::App(a) = &i.kind { Some(a.clone()) } else { None }).collect();
        for (g, name, icon) in running {
            if !st.settings.dock_pins.contains(&g) {
                extra.push(Item { kind: Kind::App(g), name, icon, running: true, thumb: None });
            }
        }
        extra.sort_by_key(|e| if let Kind::App(a) = &e.kind { old.iter().position(|o| o == a).unwrap_or(999) } else { 999 });
        items.extend(extra);
        items.push(Item { kind: Kind::Line, name: String::new(), icon: String::new(), running: false, thumb: None });
        for w in st.wins.iter().filter(|w| w.minimized && w.mapped && !w.gone) {
            items.push(Item {
                kind: Kind::Window(w.id),
                name: if w.title.is_empty() { w.name() } else { w.title.clone() },
                icon: w.icon(),
                running: false,
                thumb: self.thumbs.get(&w.id).cloned(),
            });
        }
        items.push(Item {
            kind: Kind::Trash,
            name: "Bin".into(),
            icon: if self.trash_full { "sienna-trash-full".into() } else { "sienna-trash".into() },
            running: false,
            thumb: None,
        });
        self.items = items;
    }

    /// Lays the icons out for the current pointer position.
    fn layout(&mut self, screen: (f32, f32), set: &Settings) {
        let s = set.dock_size;
        let zoom = if set.dock_magnify { (set.dock_zoom - 1.0).max(0.0) } else { 0.0 } * self.mag;
        let base: f32 = self.items.iter().map(|i| if i.kind == Kind::Line { 13.0 } else { s + GAP }).sum::<f32>() - GAP + PAD * 2.0;
        // Shrink to fit when there are too many icons.
        let fit = ((screen.0 - 24.0) / base).min(1.0);
        let (s, gap) = (s * fit, GAP * fit);
        let x0 = (screen.0 - base * fit) / 2.0 + PAD * fit;
        let reach = s * 2.7;
        let mut x = x0;
        let mut sizes = vec![];
        for i in &self.items {
            let w = if i.kind == Kind::Line { 13.0 * fit - gap } else { s };
            let d = (self.mx - (x + w / 2.0)).abs();
            let k = if d < reach && i.kind != Kind::Line { ((d / reach * std::f32::consts::PI).cos() + 1.0) / 2.0 } else { 0.0 };
            sizes.push(w * (1.0 + zoom * k));
            x += w + gap;
        }
        let total: f32 = sizes.iter().sum::<f32>() + gap * (sizes.len() as f32 - 1.0);
        // Keep the spot under the pointer steady while its neighbours grow.
        let rel = ((self.mx - x0) / (base * fit - PAD * 2.0 * fit)).clamp(0.0, 1.0);
        let grow = total - (base * fit - PAD * 2.0 * fit);
        let mut x = x0 - grow * rel;
        let floor = screen.1 - FOOT - PAD - 3.0;
        self.spots.clear();
        for w in &sizes {
            self.spots.push(Rect::new(x, floor - w, *w, *w));
            x += w + gap;
        }
        let l = self.spots.first().map_or(0.0, |r| r.x) - PAD - 2.0;
        let r = self.spots.last().map_or(0.0, |r| r.right()) + PAD + 2.0;
        self.rect = Rect::new(l, screen.1 - FOOT - s - PAD * 2.0 - 3.0, r - l, s + PAD * 2.0 + 3.0);
    }

    pub fn push(&mut self, gfx: &mut Gfx, scale: f64, screen: (f32, f32), set: &Settings, out: &mut Vec<Elem>) -> bool {
        let dt = self.last.elapsed().as_secs_f32().min(0.05);
        self.last = Instant::now();
        let mut moving = false;
        let goal = if self.inside { 1.0 } else { 0.0 };
        if (self.mag - goal).abs() > 0.003 {
            self.mag += (goal - self.mag) * (1.0 - (-dt * 17.0).exp());
            self.dirty = true;
            moving = true;
        } else {
            self.mag = goal;
        }
        if (self.reveal - self.reveal_goal).abs() > 0.003 {
            self.reveal += (self.reveal_goal - self.reveal) * (1.0 - (-dt * 14.0).exp());
            moving = true;
        } else {
            self.reveal = self.reveal_goal;
        }
        let dy = (1.0 - self.reveal) * (self.rect.h + FOOT + 6.0);
        let _ = (screen, set);
        if let Some(e) = self.panel.layer.element(self.panel.rect.x, self.panel.rect.y + dy, scale, 1.0) {
            out.push(Elem::Tex(e));
        }
        let g = self.rect.offset(0.0, dy);
        let clip = gfx.clip_for(g, [19.0; 4], scale);
        if let Some(e) = gfx.glass(false, &self.glass, g, Some(clip), scale, 1.0) {
            out.push(Elem::Tex(e));
        }
        out.push(Elem::Shadow(gfx.shadow(&self.shadow, g, &gfx.shadow_panel, scale, 0.75)));
        moving || !self.bounce.is_empty()
    }
}

impl Sienna {
    pub fn paint_dock(&mut self, acts: &mut Vec<Act>) {
        let mut d = std::mem::take(&mut self.ui.dock);
        let immersed = self.immersed();
        if d.hidden_by_app != immersed {
            d.hidden_by_app = immersed;
            d.reveal_goal = if immersed || self.settings.dock_autohide { 0.0 } else { 1.0 };
            self.redraw = true;
        }
        if d.items_dirty || d.dirty {
            d.rebuild(self);
        }
        // Stop bouncing once the app's window shows up, or after a while.
        let wins: Vec<String> = self.wins.iter().filter(|w| w.mapped).map(|w| w.group()).collect();
        d.bounce.retain(|a, t| t.elapsed().as_secs_f32() < 0.62 || !wins.contains(a) && t.elapsed().as_secs_f32() < 7.0);
        if !d.bounce.is_empty() {
            d.dirty = true;
            self.redraw = true;
        }
        if !(d.dirty || d.panel.due()) {
            self.ui.dock = d;
            return;
        }
        d.dirty = false;
        d.layout(self.size, &self.settings);
        let wide = d.rect.w.max(200.0) + 160.0;
        d.panel.rect = Rect::new((self.size.0 - wide) / 2.0, d.rect.y - HEAD, wide, self.size.1 - d.rect.y + HEAD);
        let (px, py) = (d.panel.rect.x, d.panel.rect.y);
        d.panel.inp.mouse = if d.inside { (self.ptr.0 - px, self.ptr.1 - py) } else { (-1.0, -1.0) };
        let th = self.theme();
        let (scale, time) = (self.scale, self.time());
        let dots = self.settings.show_running_dots;
        let bar = d.rect.offset(-px, -py);
        let menu_open = self.ui.menus.is_some();
        let (items, spots, bounce, aim) = (&d.items, &d.spots, &d.bounce, &d.aim);
        let mut press = d.press;
        let mut reorder = None;
        d.panel.paint(th, scale, time, |ui| {
            let tint = if th.dark { Color::rgba(0.16, 0.16, 0.19, 0.46) } else { Color::rgba(0.97, 0.97, 1.0, 0.36) };
            ui.cv.fill(bar, 19.0, tint);
            ui.cv.stroke(bar, 19.0, 1.0, if th.dark { Color::white(0.16) } else { Color::white(0.50) });
            let mut label = None;
            for (n, (it, spot)) in items.iter().zip(spots).enumerate() {
                let mut r = spot.offset(-px, -py);
                if it.kind == Kind::Line {
                    let c = if th.dark { Color::white(0.24) } else { Color::black(0.20) };
                    ui.cv.rect(Rect::new(r.cx() - 0.5, bar.y + 10.0, 1.0, bar.h - 20.0), c);
                    continue;
                }
                let hot = Rect::new(r.x - GAP / 2.0, r.y - 2.0, r.w + GAP, bar.bottom() - r.y + 4.0);
                let id = sienna_kit::ui::hash_id(("dock", n));
                let resp = ui.interact(id, hot);
                if resp.pressed {
                    press = Some((n, ui.mouse().0));
                }
                if resp.hovered && !menu_open {
                    label = Some((r, it.name.clone()));
                }
                if let Kind::App(a) = &it.kind {
                    if let Some(t) = bounce.get(a) {
                        let k = (t.elapsed().as_secs_f32() / 0.62).fract();
                        r.y -= 4.0 * k * (1.0 - k) * r.h * 0.55;
                    }
                }
                let dragged = resp.held && resp.drag.0.abs() > 12.0 && matches!(it.kind, Kind::App(_));
                if dragged {
                    r.x += resp.drag.0;
                    reorder = Some((n, r.cx(), ui.inp.released[0]));
                }
                if let Some(t) = &it.thumb {
                    let k = (r.w / t.w as f32).min(r.h / t.h as f32);
                    let b = r.centered(t.w as f32 * k, t.h as f32 * k);
                    ui.cv.shadow(b, 3.0, 4.0, Color::black(0.35));
                    ui.cv.image(t, b, 3.0, 1.0);
                    let small = icons::icon(&it.icon, (r.w * 0.42 * scale as f32) as u32);
                    ui.cv.image(&small, Rect::new(r.right() - r.w * 0.40, r.bottom() - r.w * 0.40, r.w * 0.42, r.w * 0.42), 0.0, 1.0);
                } else {
                    // Draw icons at a few fixed sizes and stretch slightly between them.
                    let want = r.w * scale as f32;
                    let px = if (r.w - r.w.round()).abs() < 0.02 { want.round() } else { (want / 6.0).ceil() * 6.0 };
                    let img = icons::icon(&it.icon, px as u32);
                    ui.cv.image(&img, r, 0.0, 1.0);
                }
                if resp.held && resp.hovered && !dragged || aim.as_ref() == Some(&it.kind) {
                    ui.cv.save();
                    ui.cv.fade(0.28);
                    ui.cv.fill(r.inset(r.w * 0.09), r.w * 0.19, Color::BLACK);
                    ui.cv.restore();
                    if aim.is_some() {
                        ui.cv.stroke(r.inset(r.w * 0.05), r.w * 0.22, 2.0, th.accent);
                    }
                }
                if it.running && dots {
                    let c = if th.dark { Color::white(0.80) } else { Color::black(0.62) };
                    ui.cv.circle(spot.cx() - px, bar.bottom() - 4.2, 2.0, c);
                }
                if resp.clicked && !dragged {
                    acts.push(match &it.kind {
                        Kind::App(a) if a == "sienna-launcher" => Act::Pad,
                        Kind::App(a) => Act::Activate(a.clone()),
                        Kind::Window(w) => Act::Restore(*w),
                        _ => Act::Run(vec!["sienna-apps".into(), "files".into(), "trash:".into()]),
                    });
                }
                if resp.right {
                    let (x, y) = (spot.cx() - 70.0, bar.y + py - 10.0);
                    acts.push(Act::Run(vec!["@dockmenu".into(), n.to_string(), x.to_string(), y.to_string()]));
                }
            }
            if let Some((r, name)) = label {
                let st = TextStyle::new(13.0, th.text).medium();
                let w = (text::width(&name, &st) + 22.0).min(300.0);
                let b = Rect::new((r.cx() - w / 2.0).max(2.0), r.y - 36.0, w, 25.0);
                ui.cv.shadow(b.offset(0.0, 1.0), 7.0, 8.0, Color::black(0.26));
                ui.cv.fill(b, 7.0, if th.dark { Color::hex(0x35353a) } else { Color::hex(0xf7f7f9) });
                ui.cv.stroke(b, 7.0, 0.7, if th.dark { Color::white(0.15) } else { Color::black(0.10) });
                ui.cv.text(b.inset_xy(9.0, 0.0), &name, &st, Align::Center);
            }
        });
        d.press = press;
        // Dropping a dragged icon moves it, unpins it (away from the dock), or
        // asks to delete the app (on the Bin).
        let mut pin = None;
        if let Some((n, cx, true)) = reorder {
            if let Kind::App(a) = d.items[n].kind.clone() {
                let at = d.items.iter().zip(&d.spots).filter(|(i, s)| matches!(i.kind, Kind::App(_)) && s.cx() - px < cx).count();
                let away = self.ptr.1 < d.rect.y - 60.0;
                if matches!(d.spot(self.ptr.0, self.ptr.1), Some((_, Kind::Trash))) {
                    acts.push(Act::Delete(a));
                } else {
                    pin = Some((a, (!away).then_some(at)));
                }
                d.dirty = true;
            }
        }
        let mut open = None;
        acts.retain(|a| match a {
            Act::Run(c) if c[0] == "@dockmenu" => {
                open = Some((c[1].parse::<usize>().unwrap(), c[2].parse::<f32>().unwrap(), c[3].parse::<f32>().unwrap()));
                false
            }
            _ => true,
        });
        let item = open.and_then(|(n, x, y)| d.items.get(n).cloned().map(|i| (i, x, y)));
        self.ui.dock = d;
        if let Some((a, at)) = pin {
            self.pin(&a, at);
        }
        if let Some((it, x, y)) = item {
            self.dock_item_menu(&it, x, y, acts);
        }
    }

    fn dock_item_menu(&mut self, it: &Item, x: f32, bottom: f32, acts: &mut Vec<Act>) {
        let mut v = vec![];
        let owner = match &it.kind {
            Kind::App(a) => {
                let wins: Vec<_> = self.wins.iter().filter(|w| w.mapped && !w.gone && w.group() == *a).collect();
                for w in &wins {
                    let t = if w.title.is_empty() { it.name.clone() } else { w.title.clone() };
                    let t: String = if t.chars().count() > 40 { t.chars().take(38).collect::<String>() + "…" } else { t };
                    v.push(M::new(&format!("focus:{}", w.id), &t).check(self.focus == Some(w.id)));
                }
                if !v.is_empty() {
                    v.push(M::sep());
                }
                if a != "sienna-launcher" {
                    v.push(M::new("new", if wins.is_empty() { "Open" } else { "New Window" }));
                }
                let pinned = self.settings.dock_pins.contains(a);
                if self.apps.iter().any(|x| x.id == *a) {
                    v.push(M::new("pin", "Keep in Dock").check(pinned));
                }
                if self.can_delete(a) {
                    v.push(M::new("delete", "Delete App…"));
                }
                if !wins.is_empty() || it.running {
                    v.push(M::sep());
                    if !wins.is_empty() {
                        v.push(M::new("hide", "Hide"));
                    }
                    v.push(M::new("quit", "Quit"));
                }
                MenuOwner::Dock(a.clone())
            }
            Kind::Window(w) => {
                v = vec![M::new("open", "Open"), M::new("close", "Close")];
                MenuOwner::DockWindow(*w)
            }
            Kind::Trash => {
                v = vec![M::new("open", "Open"), M::sep(), M::new("empty", "Empty Bin…").enable(self.ui.dock.trash_full)];
                MenuOwner::Trash
            }
            Kind::Line => return,
        };
        let h: f32 = v.iter().map(|i| if i.separator { 11.0 } else { 24.0 }).sum::<f32>() + 10.0;
        acts.push(Act::Menu { owner, x, y: bottom - h, min_w: 150.0, items: v });
    }

    /// Everything but the few apps Sienna can't do without.
    pub fn can_delete(&self, id: &str) -> bool {
        !sienna_kit::apps::NEEDED.contains(&id) && self.apps.iter().any(|a| a.id == id)
    }

    pub fn dock_menu(&mut self, app: &str, id: &str) {
        if let Some(w) = id.strip_prefix("focus:").and_then(|w| w.parse().ok()) {
            return self.focus_window(w);
        }
        match id {
            "new" => self.launch(app, &[]),
            "pin" => {
                let on = self.settings.dock_pins.iter().any(|p| p == app);
                self.pin(app, (!on).then_some(usize::MAX));
            }
            "delete" => self.act(Act::Delete(app.into())),
            "hide" => self.hide_app(app),
            "quit" => self.quit_app(app),
            _ => {}
        }
    }
}
