//! Mission Control (every window at once) and the app switcher.

use super::{card, ease_in, Act, Panel};
use crate::render::{prect, Elem, Gfx, TexElem};
use crate::rend::{Rend, Tex};
use crate::state::Sienna;
use crate::windows::Win;
use sienna_kit::{icons, text, Align, Color, Rect, Sym, TextStyle};
use smithay::{
    backend::renderer::{
        element::{Id, Kind},
        utils::CommitCounter,
        Texture,
    },
    utils::Rectangle,
};
use std::time::Instant;

pub struct Tile {
    pub win: u64,
    from: Rect,
    to: Rect,
    tex: Option<Tex>,
    id: Id,
    shadow: Id,
}

pub struct Mission {
    pub panel: Panel,
    pub tiles: Vec<Tile>,
    pub closing: bool,
    closed_at: Option<Instant>,
}

impl Mission {
    fn amount(&self) -> f32 {
        match self.closed_at {
            Some(t) => 1.0 - ease_in(t.elapsed().as_secs_f32(), 0.24),
            None => ease_in(self.panel.age(), 0.30),
        }
    }
    pub fn capture(&mut self, r: &mut Rend, gfx: &mut Gfx, th: &sienna_kit::Theme, focus: Option<u64>, scale: f64, wins: &mut [Win]) {
        for t in self.tiles.iter_mut().filter(|t| t.tex.is_none()) {
            if let Some(w) = wins.iter_mut().find(|w| w.id == t.win) {
                t.tex = if w.minimized { w.snap.clone() } else { w.capture(r, gfx, th, focus == Some(w.id), scale) };
            }
        }
    }
    pub fn push(&mut self, gfx: &mut Gfx, scale: f64, _wins: &mut [Win], out: &mut Vec<Elem>) -> bool {
        let a = self.amount();
        if let Some(mut e) = self.panel.layer.element(0.0, 0.0, scale, a) {
            e.alpha = a;
            out.push(Elem::Tex(e));
        }
        for t in &self.tiles {
            let Some(tex) = t.tex.clone() else { continue };
            let l = |a0: f32, b: f32| a0 + (b - a0) * a;
            let q = Rect::new(l(t.from.x, t.to.x), l(t.from.y, t.to.y), l(t.from.w, t.to.w), l(t.from.h, t.to.h));
            out.push(Elem::Tex(TexElem {
                id: t.id.clone(),
                commit: CommitCounter::from((a * 10_000.0) as usize),
                src: Rectangle::from_size(tex.size().to_f64()),
                tex,
                dst: prect(q, scale),
                alpha: 1.0,
                opaque: false,
                clip: None,
                kind: Kind::Unspecified,
            }));
            out.push(Elem::Shadow(gfx.shadow(&t.shadow, q, &gfx.shadow_idle, scale, 1.0)));
        }
        a < 1.0
    }
    pub fn covers(&self) -> bool {
        true
    }
}

/// Finds rows that show the windows as large as possible without overlap.
fn arrange(sizes: &[(f32, f32)], area: Rect) -> Vec<Rect> {
    let n = sizes.len();
    let mut best = (0.0, vec![]);
    for rows in 1..=n.clamp(1, 5) {
        let per = n.div_ceil(rows);
        let gap = 34.0;
        let mut k = 1.0f32;
        for row in sizes.chunks(per) {
            let w: f32 = row.iter().map(|s| s.0).sum();
            k = k.min((area.w - gap * (row.len() as f32 - 1.0)) / w);
            let h = row.iter().map(|s| s.1).fold(0.0, f32::max);
            k = k.min((area.h - (gap + 14.0) * (rows as f32 - 1.0)) / rows as f32 / h);
        }
        k = k.min(0.92);
        if k > best.0 {
            let mut v = vec![];
            let hs: Vec<f32> = sizes.chunks(per).map(|r| r.iter().map(|s| s.1).fold(0.0, f32::max) * k).collect();
            let total: f32 = hs.iter().sum::<f32>() + (gap + 14.0) * (hs.len() as f32 - 1.0);
            let mut y = area.y + (area.h - total) / 2.0;
            for (row, h) in sizes.chunks(per).zip(&hs) {
                let w: f32 = row.iter().map(|s| s.0 * k).sum::<f32>() + gap * (row.len() as f32 - 1.0);
                let mut x = area.x + (area.w - w) / 2.0;
                for s in row {
                    v.push(Rect::new(x, y + (h - s.1 * k) / 2.0, s.0 * k, s.1 * k));
                    x += s.0 * k + gap;
                }
                y += h + gap + 14.0;
            }
            best = (k, v);
        }
    }
    best.1
}

impl Sienna {
    pub fn toggle_mission(&mut self) {
        if self.ui.mission.as_ref().is_some_and(|m| !m.closing) {
            return self.close_mission(None);
        }
        self.close_menus();
        self.close_search();
        self.close_pad();
        let wins: Vec<(u64, Rect)> = self.wins.iter().rev().filter(|w| w.visible() && !w.gone).map(|w| (w.id, w.rect)).collect();
        let area = self.work_area().inset_xy(50.0, 46.0);
        let to = arrange(&wins.iter().map(|w| (w.1.w, w.1.h)).collect::<Vec<_>>(), area);
        let tiles = wins.iter().zip(to).map(|((id, from), to)| Tile { win: *id, from: *from, to, tex: None, id: Id::new(), shadow: Id::new() }).collect();
        let r = Rect::new(0.0, 0.0, self.size.0, self.size.1);
        self.ui.mission = Some(Mission { panel: Panel::at(r), tiles, closing: false, closed_at: None });
        let kb = self.keyboard.clone();
        kb.set_focus(self, None, crate::state::next_serial());
        self.queue_redraw();
    }

    fn close_mission(&mut self, pick: Option<u64>) {
        if let Some(m) = &mut self.ui.mission {
            m.closing = true;
            m.closed_at = Some(Instant::now());
        }
        match pick {
            Some(w) => self.focus_window(w),
            None => self.return_focus(),
        }
        self.queue_redraw();
    }

    pub fn paint_mission(&mut self, _acts: &mut Vec<Act>) {
        let Some(mut m) = self.ui.mission.take() else { return };
        if m.closed_at.is_some_and(|t| t.elapsed().as_secs_f32() > 0.24) {
            self.redraw = true;
            return;
        }
        m.tiles.retain(|t| self.win(t.win).is_some());
        let mut end = None;
        if m.panel.due() {
            let th = self.theme();
            let (scale, time) = (self.scale, self.time());
            let names: Vec<(String, String)> =
                m.tiles.iter().map(|t| self.win(t.win).map(|w| (if w.title.is_empty() { w.name() } else { w.title.clone() }, w.icon())).unwrap_or_default()).collect();
            let tiles = &m.tiles;
            m.panel.paint(th, scale, time, |ui| {
                if ui.key_sym(Sym::Escape) {
                    end = Some(None);
                }
                let mut over = false;
                for (t, (name, icon)) in tiles.iter().zip(&names) {
                    let r = t.to;
                    let resp = ui.interact(sienna_kit::ui::hash_id(("m", t.win)), r);
                    over |= resp.hovered;
                    if resp.hovered {
                        ui.cv.stroke(r.inset(-5.0), 14.0, 4.0, th.accent);
                    }
                    let st = TextStyle::new(13.0, Color::WHITE).semibold();
                    let w = (text::width(name, &st) + 40.0).min(r.w.max(160.0));
                    let l = Rect::new(r.cx() - w / 2.0, r.bottom() + 6.0, w, 24.0);
                    ui.cv.fill(l, 7.0, Color::black(0.42));
                    ui.cv.image(&icons::icon(icon, (18.0 * scale) as u32), Rect::new(l.x + 6.0, l.y + 3.0, 18.0, 18.0), 0.0, 1.0);
                    ui.cv.text(Rect::new(l.x + 28.0, l.y, l.w - 36.0, l.h), name, &st, Align::Left);
                    if resp.clicked {
                        end = Some(Some(t.win));
                    }
                }
                if tiles.is_empty() {
                    let b = ui.bounds();
                    ui.cv.text(b, "No open windows", &TextStyle::new(22.0, Color::white(0.85)).medium(), Align::Center);
                }
                if !over && ui.inp.released[0] {
                    end = Some(None);
                }
            });
        }
        let closing = m.closing;
        self.ui.mission = Some(m);
        if let (Some(p), false) = (end, closing) {
            self.close_mission(p);
        }
    }
}

pub struct Switcher {
    pub panel: Panel,
    apps: Vec<(String, String, String)>,
    sel: usize,
}

impl Sienna {
    pub fn switch_app(&mut self, back: bool) {
        if let Some(s) = &mut self.ui.switcher {
            let n = s.apps.len();
            s.sel = if back { (s.sel + n - 1) % n } else { (s.sel + 1) % n };
            s.panel.dirty = true;
            return;
        }
        let mut v: Vec<(u64, String, String, String)> = vec![];
        let mut wins: Vec<_> = self.wins.iter().filter(|w| w.mapped && !w.gone).collect();
        wins.sort_by_key(|w| std::cmp::Reverse(w.used));
        for w in wins {
            let g = w.group();
            if !v.iter().any(|x| x.1 == g) {
                v.push((w.used, g, w.name(), w.icon()));
            }
        }
        if v.is_empty() {
            return;
        }
        let n = v.len();
        let w = (n as f32 * 96.0 + 32.0).min(self.size.0 - 40.0);
        let r = Rect::new((self.size.0 - w) / 2.0, self.size.1 / 2.0 - 74.0, w, 148.0);
        let sel = if back { n - 1 } else { 1 % n };
        self.ui.switcher = Some(Switcher { panel: Panel::at(r), apps: v.into_iter().map(|x| (x.1, x.2, x.3)).collect(), sel });
        self.queue_redraw();
    }
    pub fn switch_done(&mut self) {
        if let Some(s) = self.ui.switcher.take() {
            let a = s.apps[s.sel].0.clone();
            self.activate_app(&a);
            self.return_focus();
            self.queue_redraw();
        }
    }
    pub fn paint_switcher(&mut self, acts: &mut Vec<Act>) {
        let th = self.theme();
        let (scale, time) = (self.scale, self.time());
        let Some(s) = &mut self.ui.switcher else { return };
        if !s.panel.due() {
            return;
        }
        let (apps, sel) = (&s.apps, &mut s.sel);
        let mut done = false;
        s.panel.paint(th, scale, time, |ui| {
            let b = ui.bounds();
            card(ui.cv, &th, b, 24.0);
            let cw = (b.w - 32.0) / apps.len() as f32;
            let size = (cw - 12.0).min(80.0);
            for (i, (_, name, icon)) in apps.iter().enumerate() {
                let c = Rect::new(16.0 + i as f32 * cw, 14.0, cw, 96.0);
                let resp = ui.interact(sienna_kit::ui::hash_id(("sw", i)), c);
                if resp.clicked {
                    *sel = i;
                    done = true;
                }
                if *sel == i {
                    ui.cv.fill(c.centered(size + 14.0, size + 14.0), 16.0, if th.dark { Color::white(0.18) } else { Color::black(0.13) });
                    let l = Rect::new((c.cx() - 120.0).max(4.0), 114.0, 240.0, 20.0);
                    ui.cv.text(l, name, &TextStyle::new(13.5, th.text).semibold(), Align::Center);
                }
                ui.cv.image(&icons::icon(icon, (size * scale as f32) as u32), c.centered(size, size), 0.0, 1.0);
            }
        });
        if done {
            let a = s.apps[s.sel].0.clone();
            self.ui.switcher = None;
            acts.push(Act::Activate(a));
        }
    }
}
