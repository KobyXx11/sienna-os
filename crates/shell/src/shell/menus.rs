//! Pull-down and pop-up menus.

use super::{card, MenuOwner, Panel};
use crate::state::Sienna;
use sienna_kit::{text, Align, Color, Key, MenuItem, Rect, Sym, TextStyle};
use std::time::Instant;

const ROW: f32 = 24.0;
const SEP: f32 = 11.0;
const PAD: f32 = 5.0;

pub struct Level {
    pub panel: Panel,
    pub items: Vec<MenuItem>,
    pub sel: Option<usize>,
    /// The item in the level above that opened this one.
    pub from: Option<usize>,
}

pub struct MenuStack {
    pub owner: MenuOwner,
    pub levels: Vec<Level>,
    pub opened: Instant,
    pub at: (f32, f32),
}

fn height(i: &MenuItem) -> f32 {
    if i.separator {
        SEP
    } else {
        ROW
    }
}

impl Level {
    fn new(items: Vec<MenuItem>, x: f32, y: f32, min_w: f32, screen: (f32, f32), flip: Option<f32>) -> Self {
        let st = TextStyle::new(13.5, Color::BLACK);
        let mut w = min_w.max(120.0);
        for i in &items {
            let mut n = text::width(&i.label, &st) + 44.0;
            if !i.icon.is_empty() {
                n += 22.0;
            }
            if !i.shortcut.is_empty() {
                n += text::width(&i.shortcut, &st) + 26.0;
            }
            if !i.sub.is_empty() {
                n += 22.0;
            }
            w = w.max(n);
        }
        let h = items.iter().map(height).sum::<f32>() + PAD * 2.0;
        let h = h.min(screen.1 - super::BAR_H - 8.0);
        let mut x = x;
        if x + w > screen.0 - 4.0 {
            x = flip.map_or(screen.0 - 4.0 - w, |f| f - w);
        }
        let y = if y + h > screen.1 - 4.0 { (screen.1 - 4.0 - h).max(super::BAR_H) } else { y };
        Self { panel: Panel::at(Rect::new(x.max(4.0).round(), y.round(), w.ceil(), h.ceil())), items, sel: None, from: None }
    }
    fn row_at(&self, y: f32) -> Option<usize> {
        let mut t = PAD;
        for (i, m) in self.items.iter().enumerate() {
            let h = height(m);
            if y >= t && y < t + h {
                return (!m.separator).then_some(i);
            }
            t += h;
        }
        None
    }
    fn row_top(&self, n: usize) -> f32 {
        PAD + self.items[..n].iter().map(height).sum::<f32>()
    }
}

impl MenuStack {
    pub fn hit(&self, x: f32, y: f32) -> Option<usize> {
        self.levels.iter().rposition(|l| l.panel.rect.contains(x, y))
    }
}

impl Sienna {
    pub fn open_menu(&mut self, owner: MenuOwner, x: f32, y: f32, min_w: f32, items: Vec<MenuItem>) {
        if items.is_empty() {
            return;
        }
        let had = self.ui.menus.is_some();
        let l = Level::new(items, x, y, min_w, self.size, None);
        self.ui.menus = Some(MenuStack { owner, levels: vec![l], opened: Instant::now(), at: self.ptr });
        if !had {
            // Keys go to the menu, but the window keeps looking focused.
            let kb = self.keyboard.clone();
            kb.set_focus(self, None, crate::state::next_serial());
        }
        self.ui.bar.dirty = true;
        self.queue_redraw();
    }

    pub fn open_client_menu(&mut self, w: crate::protocol::server::sienna_window_v1::SiennaWindowV1, x: f32, y: f32, min_w: f32, items: Vec<MenuItem>) {
        // The app's own click started this; stop that drag so the menu gets the release.
        self.release_pointer();
        self.open_menu(MenuOwner::Client(w), x, y, min_w, items);
    }

    pub fn close_menus(&mut self) {
        if let Some(m) = self.ui.menus.take() {
            if let MenuOwner::Client(c) = &m.owner {
                c.menu_closed();
            }
            self.ui.bar.dirty = true;
            self.return_focus();
            self.queue_redraw();
        }
    }

    pub fn menu_hover(&mut self, level: usize) {
        let (x, y) = self.ptr;
        let screen = self.size;
        let Some(m) = &mut self.ui.menus else { return };
        let Some(l) = m.levels.get_mut(level) else { return };
        let row = l.row_at(y - l.panel.rect.y);
        let _ = x;
        if row != l.sel {
            l.sel = row;
            l.panel.dirty = true;
            self.open_sub(level, screen);
        }
    }

    fn open_sub(&mut self, level: usize, screen: (f32, f32)) {
        let Some(m) = &mut self.ui.menus else { return };
        let l = &m.levels[level];
        let want = l.sel.filter(|i| !l.items[*i].sub.is_empty() && !l.items[*i].disabled);
        if m.levels.get(level + 1).is_some_and(|n| n.from == want && want.is_some()) {
            return;
        }
        // Keep an open submenu while the pointer is between rows.
        if want.is_none() && l.sel.is_none() {
            return;
        }
        m.levels.truncate(level + 1);
        if let Some(i) = want {
            let l = &m.levels[level];
            let r = l.panel.rect;
            let y = r.y + l.row_top(i) - PAD;
            let mut n = Level::new(l.items[i].sub.clone(), r.right() - 3.0, y, 0.0, screen, Some(r.x + 3.0));
            n.from = Some(i);
            m.levels.push(n);
        }
    }

    pub fn menu_release(&mut self, level: usize) {
        let p = self.ptr;
        let Some(m) = &self.ui.menus else { return };
        let moved = (p.0 - m.at.0).abs() > 5.0 || (p.1 - m.at.1).abs() > 5.0;
        if !moved && m.opened.elapsed().as_millis() < 300 {
            return;
        }
        let Some(l) = m.levels.get(level) else { return };
        if let Some(i) = l.row_at(p.1 - l.panel.rect.y) {
            self.menu_pick(level, i);
        }
    }

    fn menu_pick(&mut self, level: usize, i: usize) {
        let Some(m) = &self.ui.menus else { return };
        let it = &m.levels[level].items[i];
        if it.disabled || it.separator || !it.sub.is_empty() {
            return;
        }
        let id = it.id.clone();
        let owner = m.owner.clone();
        if let MenuOwner::Client(c) = &owner {
            c.menu_action(id.clone());
        }
        self.close_menus();
        self.menu_chosen(owner, &id);
    }

    pub fn menu_key(&mut self, k: Key) {
        let screen = self.size;
        let Some(m) = &mut self.ui.menus else { return };
        let top = m.levels.len() - 1;
        let l = &mut m.levels[top];
        let pick = |items: &[MenuItem], from: Option<usize>, d: i32| -> Option<usize> {
            let n = items.len() as i32;
            let mut i = from.map_or(if d > 0 { -1 } else { n }, |f| f as i32);
            for _ in 0..n {
                i = (i + d).rem_euclid(n);
                if !items[i as usize].separator && !items[i as usize].disabled {
                    return Some(i as usize);
                }
            }
            None
        };
        l.panel.dirty = true;
        match k.sym {
            Sym::Escape => {
                if top > 0 {
                    m.levels.pop();
                } else {
                    self.close_menus();
                }
            }
            Sym::Down => l.sel = pick(&l.items, l.sel, 1),
            Sym::Up => l.sel = pick(&l.items, l.sel, -1),
            Sym::Enter | Sym::Char(' ') => {
                if let Some(i) = l.sel {
                    self.menu_pick(top, i);
                }
            }
            Sym::Right => {
                if l.sel.is_some_and(|i| !l.items[i].sub.is_empty()) {
                    self.open_sub(top, screen);
                    if let Some(n) = self.ui.menus.as_mut().and_then(|m| m.levels.get_mut(top + 1)) {
                        n.sel = pick(&n.items, None, 1);
                    }
                } else if let MenuOwner::Bar(i) = m.owner {
                    self.open_bar_menu(i + 1);
                }
            }
            Sym::Left => {
                if top > 0 {
                    m.levels.pop();
                } else if let MenuOwner::Bar(i) = m.owner {
                    self.open_bar_menu(i.wrapping_sub(1));
                }
            }
            Sym::Char(c) => {
                // Jump to the next item that starts with the letter.
                let n = l.items.len();
                let s = l.sel.map_or(0, |i| i + 1);
                let c = c.to_lowercase().to_string();
                if let Some(i) = (0..n).map(|i| (i + s) % n).find(|i| l.items[*i].label.to_lowercase().starts_with(&c)) {
                    l.sel = Some(i);
                }
            }
            _ => {}
        }
        self.queue_redraw();
    }

    pub fn paint_menus(&mut self) {
        let th = self.theme();
        let (scale, time) = (self.scale, self.time());
        let Some(m) = &mut self.ui.menus else { return };
        let open: Vec<Option<usize>> = (0..m.levels.len()).map(|i| m.levels.get(i + 1).and_then(|n| n.from)).collect();
        for (n, l) in m.levels.iter_mut().enumerate() {
            if !l.panel.due() {
                continue;
            }
            let (items, sel) = (&l.items, l.sel.or(open[n]));
            l.panel.paint(th, scale, time, |ui| {
                let b = ui.bounds();
                card(ui.cv, &th, b, 9.0);
                let mut y = PAD;
                for (i, it) in items.iter().enumerate() {
                    if it.separator {
                        ui.hline(12.0, y + SEP / 2.0, b.w - 24.0);
                        y += SEP;
                        continue;
                    }
                    let r = Rect::new(PAD, y, b.w - PAD * 2.0, ROW);
                    let on = sel == Some(i) && !it.disabled;
                    if on {
                        ui.cv.fill(r, 5.5, th.accent);
                    }
                    let c = if on { Color::WHITE } else if it.disabled { th.text3 } else { th.text };
                    let c2 = if on { Color::white(0.85) } else { th.text2 };
                    if it.checked {
                        ui.cv.symbol("check", Rect::new(r.x + 5.0, r.cy() - 6.0, 12.0, 12.0), c, 1.5);
                    }
                    let mut x = r.x + 21.0;
                    if !it.icon.is_empty() {
                        if it.icon.starts_with("sienna-") || it.icon.contains(['.', '/']) || it.icon.starts_with("folder") {
                            let img = sienna_kit::icons::icon(&it.icon, (18.0 * scale) as u32);
                            ui.cv.image(&img, Rect::new(x - 2.0, r.cy() - 9.0, 18.0, 18.0), 0.0, 1.0);
                        } else {
                            ui.cv.symbol(&it.icon, Rect::new(x - 1.0, r.cy() - 8.0, 16.0, 16.0), c, 1.0);
                        }
                        x += 22.0;
                    }
                    ui.cv.text(Rect::new(x, y, r.right() - x - 8.0, ROW), &it.label, &TextStyle::new(13.5, c), Align::Left);
                    if !it.sub.is_empty() {
                        ui.cv.symbol("chevron-right", Rect::new(r.right() - 17.0, r.cy() - 6.0, 12.0, 12.0), c2, 1.5);
                    } else if !it.shortcut.is_empty() {
                        ui.cv.text(Rect::new(x, y, r.right() - x - 9.0, ROW), &it.shortcut, &TextStyle::new(13.0, c2), Align::Right);
                    }
                    y += ROW;
                }
            });
        }
    }
}
