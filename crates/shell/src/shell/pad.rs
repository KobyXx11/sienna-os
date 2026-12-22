//! Launchpad: every app in a full-screen grid.

use super::{ease_in, Act, MenuOwner, Panel, PanelLook};
use crate::render::{Elem, Gfx};
use crate::state::Sienna;
use sienna_kit::{apps, icons, Align, Color, MenuItem as M, Rect, Sym, TextStyle};
use std::time::{Duration, Instant};

/// Holding an icon this long shows the buttons to delete apps with.
const HOLD: Duration = Duration::from_millis(650);

pub struct Pad {
    pub panel: Panel,
    pub closing: bool,
    closed_at: Option<Instant>,
    q: String,
    page: usize,
    slide: f32,
    sel: Option<usize>,
    /// Every icon has a button to delete it.
    edit: bool,
    held: Option<Instant>,
    /// This press has done its job: letting go shouldn't open anything.
    spent: bool,
}

impl Pad {
    pub fn push(&mut self, gfx: &mut Gfx, scale: f64, anim: bool, out: &mut Vec<Elem>) -> bool {
        let a = match self.closed_at {
            Some(t) => 1.0 - ease_in(t.elapsed().as_secs_f32(), if anim { 0.16 } else { 0.001 }),
            None => ease_in(self.panel.age(), if anim { 0.22 } else { 0.001 }),
        };
        if let Some(e) = self.panel.layer.texture().and_then(|_| {
            let z = 1.0 + (1.0 - a) * 0.10;
            let b = self.panel.rect;
            let q = Rect::new(b.cx() - b.w * z / 2.0, b.cy() - b.h * z / 2.0, b.w * z, b.h * z);
            self.panel.layer.element_in(crate::render::prect(q, scale), a)
        }) {
            out.push(Elem::Tex(e));
        }
        // The glass always covers the screen exactly; only the icons zoom.
        let mut only_glass = PanelLook { radius: 0.0, glass: true, shadow: false, alpha: a, zoom: 1.0, dy: 0.0, rect: None };
        only_glass.rect = Some(self.panel.rect);
        self.panel.push_glass(gfx, scale, only_glass, out);
        a < 1.0 && (a > 0.0 || self.closed_at.is_none())
    }
}

impl Panel {
    pub fn push_glass(&mut self, gfx: &mut Gfx, scale: f64, look: PanelLook, out: &mut Vec<Elem>) {
        if let Some(e) = gfx.glass(false, &self.glass, look.rect.unwrap_or(self.rect), None, scale, look.alpha) {
            out.push(Elem::Tex(e));
        }
    }
}

impl Sienna {
    pub fn toggle_pad(&mut self) {
        if self.ui.pad.as_ref().is_some_and(|p| !p.closing) {
            return self.close_pad();
        }
        self.close_menus();
        self.close_search();
        self.ui.mission = None;
        self.apps = apps::all();
        let r = Rect::new(0.0, 0.0, self.size.0, self.size.1);
        self.ui.pad = Some(Pad { panel: Panel::at(r), closing: false, closed_at: None, q: String::new(), page: 0, slide: 0.0, sel: None, edit: false, held: None, spent: false });
        let kb = self.keyboard.clone();
        kb.set_focus(self, None, crate::state::next_serial());
        self.queue_redraw();
    }
    pub fn edit_pad(&mut self) {
        if let Some(p) = &mut self.ui.pad {
            p.edit = true;
            p.panel.dirty = true;
        }
        // The menu that led here gave the keyboard back to a window.
        let kb = self.keyboard.clone();
        kb.set_focus(self, None, crate::state::next_serial());
        self.queue_redraw();
    }
    pub fn close_pad(&mut self) {
        if let Some(p) = &mut self.ui.pad {
            if !p.closing {
                p.closing = true;
                p.closed_at = Some(Instant::now());
                self.return_focus();
                self.queue_redraw();
            }
        }
    }

    pub fn paint_pad(&mut self, acts: &mut Vec<Act>) {
        let Some(mut p) = self.ui.pad.take() else { return };
        if p.closed_at.is_some_and(|t| t.elapsed().as_secs_f32() > 0.17) {
            self.redraw = true;
            return;
        }
        if !p.panel.due() {
            self.ui.pad = Some(p);
            return;
        }
        let th = self.theme();
        let (scale, time) = (self.scale, self.time());
        let dock = super::dock::height(&self.settings) + 20.0;
        let mut list: Vec<(i32, &apps::AppInfo)> =
            self.apps.iter().filter(|a| a.id != "sienna-launcher" && !self.settings.hidden_apps.contains(&a.id)).filter_map(|a| apps::score(a, &p.q).map(|s| (s, a))).collect();
        if !p.q.trim().is_empty() {
            list.sort_by_key(|x| std::cmp::Reverse(x.0));
        }
        let (mut close, mut run) = (false, None);
        let (mut menu, mut delete, mut drop, mut carry) = (None, None, None, None);
        let pointer = self.ptr;
        let pinned = &self.settings.dock_pins;
        let (q, page, slide, sel) = (&mut p.q, &mut p.page, &mut p.slide, &mut p.sel);
        let (edit, held, spent) = (&mut p.edit, &mut p.held, &mut p.spent);
        p.panel.paint(th, scale, time, |ui| {
            let b = ui.bounds();
            ui.cv.rect(b, if th.dark { Color::black(0.42) } else { Color::black(0.24) });
            // Search field, white on dark glass in both modes.
            let f = Rect::new(b.cx() - 130.0, 46.0, 260.0, 32.0);
            ui.cv.fill(f, 9.0, Color::white(0.18));
            ui.cv.stroke(f, 9.0, 0.8, Color::white(0.28));
            ui.cv.symbol("search", Rect::new(f.x + 9.0, f.cy() - 7.5, 15.0, 15.0), Color::white(0.8), 1.2);
            let was = ui.th;
            ui.th.text = Color::WHITE;
            ui.th.text3 = Color::white(0.6);
            if !ui.is_focused("pad") {
                ui.focus("pad");
            }
            let n = list.len();
            let area = Rect::new(b.w * 0.08, 100.0, b.w * 0.84, b.h - 100.0 - dock - 26.0);
            let cols = ((area.w / 150.0) as usize).clamp(4, 7);
            let rows = ((area.h / 136.0) as usize).clamp(2, 5);
            let per = cols * rows;
            let pages = n.div_ceil(per).max(1);
            for (s, d) in [(Sym::Right, 1i32), (Sym::Left, -1), (Sym::Down, cols as i32), (Sym::Up, -(cols as i32))] {
                if n > 0 && (q.is_empty() || sel.is_some() || matches!(s, Sym::Down)) && ui.key_sym(s) {
                    let c = sel.map_or(if d > 0 { 0 } else { n as i32 - 1 }, |c| (c as i32 + d).clamp(0, n as i32 - 1));
                    *sel = Some(c as usize);
                    *page = c as usize / per;
                }
            }
            let r = ui.field_core(Rect::new(f.x + 30.0, f.y, f.w - 40.0, f.h), "pad", q, "Search", false, false, 14.0);
            if r.changed {
                *page = 0;
                *sel = (!q.trim().is_empty()).then_some(0);
                ui.repaint();
            }
            if ui.key_sym(Sym::Escape) {
                close = !std::mem::take(edit);
            }
            if r.submitted {
                if let Some(a) = list.get(sel.unwrap_or(0)) {
                    run = Some(a.1.id.clone());
                }
            }
            ui.th = was;
            *page = (*page).min(pages - 1);
            let wheel = ui.inp.scroll.1 + ui.inp.scroll.0;
            if wheel.abs() > 20.0 && (*slide - *page as f32).abs() < 0.3 {
                *page = if wheel > 0.0 { (*page + 1).min(pages - 1) } else { page.saturating_sub(1) };
            }
            let gap = *page as f32 - *slide;
            if gap.abs() > 0.002 {
                *slide += gap * 0.24;
                ui.repaint();
            } else {
                *slide = *page as f32;
            }
            let (cw, ch) = (area.w / cols as f32, area.h / rows as f32);
            let size = (ch - 42.0).min(cw - 40.0).clamp(56.0, 96.0);
            let mut hit = false;
            let mut carried = None;
            if ui.inp.pressed[0] {
                (*held, *spent) = (None, false);
            }
            for (i, (_, a)) in list.iter().enumerate() {
                let pg = (i / per) as f32 - *slide;
                if pg.abs() >= 1.0 {
                    continue;
                }
                let k = i % per;
                let c = Rect::new(area.x + pg * b.w + (k % cols) as f32 * cw, area.y + (k / cols) as f32 * ch, cw, ch);
                let ic = Rect::new(c.cx() - size / 2.0, c.y + 6.0, size, size);
                let hot = Rect::new(ic.x - 10.0, ic.y - 4.0, size + 20.0, size + 34.0);
                // The button on the corner comes first, as it's on top.
                let can = !apps::NEEDED.contains(&a.id.as_str());
                let bin = Rect::new(ic.x - 5.0, ic.y - 5.0, 26.0, 26.0);
                if *edit && can {
                    let b = ui.interact(sienna_kit::ui::hash_id(("del", &a.id)), bin);
                    hit |= ui.hovering(bin);
                    if b.clicked && !*spent {
                        delete = Some(a.id.clone());
                    }
                }
                let resp = ui.interact(sienna_kit::ui::hash_id(("app", &a.id)), hot);
                hit |= ui.hovering(hot);
                if *sel == Some(i) {
                    ui.cv.fill(hot, 14.0, Color::white(0.18));
                }
                let img = icons::icon(&a.icon, (size * scale as f32) as u32);
                if resp.pressed {
                    *held = Some(Instant::now());
                }
                let moved = resp.drag.0.abs().max(resp.drag.1.abs()) > 8.0;
                if resp.held && moved || resp.held && *spent && held.is_none() {
                    // On its way to the Dock or the Bin.
                    (*held, *spent) = (None, true);
                    carried = Some((img.clone(), a.id.clone()));
                    ui.cv.image(&img, ic, 0.0, 0.35);
                } else {
                    ui.cv.image(&img, ic, 0.0, 1.0);
                }
                if let Some(t) = held.filter(|_| resp.held && !moved) {
                    if t.elapsed() >= HOLD {
                        (*edit, *spent) = (true, true);
                        ui.repaint();
                    } else {
                        ui.repaint_in((HOLD - t.elapsed()).as_secs_f64() + 0.01);
                    }
                }
                if *spent && ui.inp.released[0] && resp.drag != (0.0, 0.0) && held.is_none() && carried.is_none() {
                    drop = Some(a.id.clone());
                }
                if resp.right {
                    let mut v = vec![M::new("open", "Open"), M::new("pin", "Keep in Dock").check(pinned.contains(&a.id)), M::sep()];
                    v.push(M::new("delete", "Delete App…").enable(can));
                    v.push(M::new("edit", "Delete Several…"));
                    menu = Some((a.id.clone(), v));
                }
                if *edit && can {
                    let c = bin.centered(22.0, 22.0);
                    ui.cv.shadow(c.offset(0.0, 1.0), 11.0, 4.0, Color::black(0.35));
                    ui.cv.circle(c.cx(), c.cy(), 11.0, Color::hex(0xe8e8ec));
                    ui.cv.symbol("xmark", c.inset(6.0), Color::hex(0x2c2c30), 2.2);
                }
                if resp.held && resp.hovered && !*spent {
                    ui.cv.save();
                    ui.cv.fade(0.3);
                    ui.cv.fill(ic.inset(size * 0.09), size * 0.19, Color::BLACK);
                    ui.cv.restore();
                }
                let st = TextStyle::new(13.0, Color::WHITE).weight(500);
                let l = Rect::new(c.x + 4.0, ic.bottom() + 5.0, c.w - 8.0, 18.0);
                ui.cv.text(l.offset(0.0, 1.0), &a.name, &st.color(Color::black(0.35)), Align::Center);
                ui.cv.text(l, &a.name, &st, Align::Center);
                if resp.clicked && !*spent && !*edit {
                    run = Some(a.id.clone());
                }
            }
            carry = carried.map(|(img, _)| (img, size));
            if n == 0 {
                ui.cv.text(Rect::new(0.0, b.h * 0.4, b.w, 40.0), "No apps match", &TextStyle::new(22.0, Color::white(0.7)), Align::Center);
            }
            if pages > 1 {
                let y = b.h - dock - 12.0;
                for i in 0..pages {
                    let x = b.cx() + (i as f32 - (pages - 1) as f32 / 2.0) * 18.0;
                    let r = Rect::new(x - 8.0, y - 8.0, 16.0, 16.0);
                    ui.cv.circle(x, y, 3.8, Color::white(if i == *page { 0.95 } else { 0.38 }));
                    hit |= ui.hovering(r);
                    if ui.interact(sienna_kit::ui::hash_id(("dot", i)), r).pressed {
                        *page = i;
                    }
                }
            }
            if *edit {
                let t = Rect::new(b.cx() - 300.0, 82.0, 600.0, 20.0);
                ui.cv.text(t, "Click an \u{00d7} to delete that app. Click anywhere else when you're done.", &TextStyle::new(12.5, Color::white(0.78)), Align::Center);
            }
            if ui.inp.released[0] && !hit && !ui.hovering(f) && run.is_none() && !*spent {
                close = !std::mem::take(edit);
                ui.repaint();
            }
        });
        self.ui.pad = Some(p);
        // Over the Dock too, the icon stays in sight.
        match &carry {
            Some((img, size)) => {
                if self.ui.ghost.is_none() {
                    self.ui.ghost = Some(super::drag::Ghost::new((**img).clone(), (size / 2.0, size / 2.0)));
                }
                let bin = matches!(self.ui.dock.spot(pointer.0, pointer.1), Some((_, super::dock::Kind::Trash)));
                self.ui.dock.aim(bin.then_some(super::dock::Kind::Trash));
            }
            None if self.ui.files.is_none() && self.ui.ghost.take().is_some() => self.ui.dock.aim(None),
            None => {}
        }
        if let Some(id) = delete {
            acts.push(Act::Delete(id));
        }
        if let Some(app) = drop {
            acts.push(Act::DropApp { app, x: pointer.0, y: pointer.1 });
        }
        if let Some((app, items)) = menu {
            acts.push(Act::Menu { owner: MenuOwner::Pad(app), x: pointer.0, y: pointer.1, min_w: 0.0, items });
        }
        if let Some(a) = run {
            self.close_pad();
            acts.push(Act::Activate(a));
        } else if close {
            self.close_pad();
        }
    }
}
