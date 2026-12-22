//! Notifications: banners as they arrive, and the list with a calendar that
//! opens from the clock.

use super::{card, Act, Panel, BAR_H};
use crate::state::Sienna;
use chrono::Datelike;
use sienna_kit::{icons, text, Align, Color, Rect, TextStyle};
use std::time::Instant;

pub struct Note {
    pub id: u32,
    pub title: String,
    pub body: String,
    pub icon: String,
    pub app: String,
    pub at: chrono::DateTime<chrono::Local>,
}

pub struct Banner {
    pub id: u32,
    pub panel: Panel,
    pub until: Instant,
}
impl Banner {
    /// Fades away over its last moments.
    pub fn fade(&self) -> f32 {
        (self.until.saturating_duration_since(Instant::now()).as_secs_f32() / 0.3).min(1.0)
    }
}

#[derive(Default)]
pub struct Notes {
    pub list: Vec<Note>,
    pub banners: Vec<Banner>,
    pub center: Option<Panel>,
    pub unread: usize,
    next: u32,
    month: i32,
}

impl Notes {
    pub fn dismiss(&mut self, id: u32) {
        self.banners.retain(|b| b.id != id);
        self.list.retain(|n| n.id != id);
        if let Some(c) = &mut self.center {
            c.dirty = true;
        }
    }
    pub fn clear(&mut self) {
        self.list.clear();
        self.banners.clear();
        self.unread = 0;
        if let Some(c) = &mut self.center {
            c.dirty = true;
        }
    }
}

const W: f32 = 344.0;

impl Sienna {
    /// Shows a notification. Returns its number.
    pub fn notify(&mut self, title: &str, body: &str, icon: &str, app: &str) -> u32 {
        let quiet = self.settings.do_not_disturb;
        let right = self.size.0 - W - 12.0;
        let th = self.theme();
        let n = &mut self.ui.notes;
        n.next += 1;
        let id = n.next;
        n.list.insert(0, Note { id, title: title.into(), body: body.into(), icon: icon.into(), app: app.into(), at: chrono::Local::now() });
        n.list.truncate(60);
        n.unread += 1;
        if !quiet {
            let st = TextStyle::new(12.5, th.text2);
            let lines = if body.is_empty() { 0.0 } else { (text::wrapped(body, &st, W - 76.0, Align::Left, 1.0).height).min(50.0) };
            let h = (38.0 + lines).max(62.0);
            n.banners.push(Banner { id, panel: Panel::at(Rect::new(right, 0.0, W, h)), until: Instant::now() + std::time::Duration::from_secs(6) });
            if n.banners.len() > 4 {
                n.banners.remove(0);
            }
        }
        if let Some(c) = &mut n.center {
            c.dirty = true;
            n.unread = 0;
        }
        self.ui.bar.dirty = true;
        self.queue_redraw();
        id
    }

    pub fn toggle_center(&mut self) {
        if self.ui.notes.center.take().is_none() {
            self.ui.control = None;
            self.ui.running.panel = None;
            self.close_menus();
            self.ui.notes.month = 0;
            self.ui.notes.unread = 0;
            self.ui.notes.banners.clear();
            let h = (self.size.1 - BAR_H - 20.0).min(640.0);
            self.ui.notes.center = Some(Panel::at(Rect::new(self.size.0 - W - 10.0, BAR_H + 7.0, W, h)));
        }
        self.ui.bar.dirty = true;
        self.queue_redraw();
    }

    pub fn paint_notes(&mut self, acts: &mut Vec<Act>) {
        let th = self.theme();
        let (scale, time) = (self.scale, self.time());
        // Banners stack down the right side.
        let before = self.ui.notes.banners.len();
        self.ui.notes.banners.retain(|b| b.until > Instant::now());
        if before != self.ui.notes.banners.len() {
            self.redraw = true;
        }
        let mut y = BAR_H + 10.0;
        let mut banners = std::mem::take(&mut self.ui.notes.banners);
        for b in &mut banners {
            b.panel.rect.y = y;
            y += b.panel.rect.h + 9.0;
            if b.until.saturating_duration_since(Instant::now()).as_secs_f32() < 0.35 {
                self.redraw = true;
            }
            if b.panel.wake.is_none() {
                b.panel.wake = Some(b.until - std::time::Duration::from_millis(300));
            }
            if !b.panel.due() {
                continue;
            }
            let Some(n) = self.ui.notes.list.iter().find(|n| n.id == b.id) else { continue };
            let id = b.id;
            b.panel.paint(th, scale, time, |ui| {
                let r = ui.bounds();
                card(ui.cv, &th, r, 16.0);
                note_row(ui, &th, r, n, scale);
                let x = Rect::new(r.right() - 26.0, 8.0, 18.0, 18.0);
                if ui.hovering(r) {
                    ui.cv.circle(x.cx(), x.cy(), 8.5, if th.dark { Color::white(0.18) } else { Color::black(0.12) });
                    ui.cv.symbol("xmark", x.inset(4.5), th.text, 1.8);
                    if ui.interact(sienna_kit::ui::hash_id("x"), x).clicked {
                        acts.push(Act::Dismiss(id));
                    }
                }
                if ui.interact(sienna_kit::ui::hash_id("note"), r).clicked {
                    if let Some(page) = n.app.strip_prefix("sienna-settings:") {
                        acts.push(Act::Run(vec!["sienna-apps".into(), "settings".into(), page.into()]));
                    } else if !n.app.is_empty() {
                        acts.push(if n.app.starts_with('/') { Act::Open(n.app.clone()) } else { Act::Activate(n.app.clone()) });
                    }
                    acts.push(Act::Dismiss(id));
                }
            });
        }
        // Anything added while painting goes after what was already there.
        banners.append(&mut self.ui.notes.banners);
        self.ui.notes.banners = banners;

        let Some(mut c) = self.ui.notes.center.take() else { return };
        if c.due() {
            let mut month = self.ui.notes.month;
            let list = &self.ui.notes.list;
            c.paint(th, scale, time, |ui| {
                let b = ui.bounds();
                card(ui.cv, &th, b, 20.0);
                let mut a = b.inset(14.0);
                calendar(ui, &th, a.cut_top(236.0), &mut month);
                a.cut_top(10.0);
                let head = a.cut_top(26.0);
                ui.cv.text(head, "Notifications", &TextStyle::new(15.0, th.text).semibold(), Align::Left);
                if !list.is_empty() && ui.button_look(Rect::new(head.right() - 62.0, head.y, 62.0, 24.0), "Clear", sienna_kit::Look::Plain, true) {
                    acts.push(Act::ClearNotes);
                }
                a.cut_top(6.0);
                if list.is_empty() {
                    ui.cv.text(Rect::new(a.x, a.y + 24.0, a.w, 30.0), "No notifications", &TextStyle::new(13.5, th.text2), Align::Center);
                }
                let hs: Vec<f32> = list
                    .iter()
                    .map(|n| {
                        let st = TextStyle::new(12.5, th.text2);
                        let l = if n.body.is_empty() { 0.0 } else { text::wrapped(&n.body, &st, a.w - 76.0, Align::Left, 1.0).height.min(50.0) };
                        (38.0 + l).max(58.0) + 8.0
                    })
                    .collect();
                ui.scroll(a, "notes", hs.iter().sum(), |ui, v| {
                    let mut y = 0.0;
                    for (n, h) in list.iter().zip(&hs) {
                        let r = Rect::new(0.0, y, v.w, h - 8.0);
                        y += h;
                        if r.bottom() < v.y || r.y > v.bottom() {
                            continue;
                        }
                        ui.cv.fill(r, 13.0, if th.dark { Color::white(0.08) } else { Color::white(0.50) });
                        note_row(ui, &th, r, n, scale);
                        if ui.hovering(r) {
                            let x = Rect::new(r.right() - 24.0, r.y + 7.0, 16.0, 16.0);
                            ui.cv.symbol("xmark", x.inset(3.0), th.text2, 1.8);
                            if ui.interact(sienna_kit::ui::hash_id(("nx", n.id)), x).clicked {
                                acts.push(Act::Dismiss(n.id));
                            }
                        }
                    }
                });
            });
            self.ui.notes.month = month;
        }
        self.ui.notes.center = Some(c);
    }
}

fn note_row(ui: &mut sienna_kit::Ui, th: &sienna_kit::Theme, r: Rect, n: &Note, scale: f64) {
    let img = icons::icon(&n.icon, (38.0 * scale) as u32);
    ui.cv.image(&img, Rect::new(r.x + 11.0, r.cy() - 19.0, 38.0, 38.0), 0.0, 1.0);
    let x = r.x + 60.0;
    let w = r.w - 74.0;
    let has = !n.body.is_empty();
    let t = Rect::new(x, if has { r.y + 9.0 } else { r.cy() - 9.0 }, w - 44.0, 18.0);
    ui.cv.text(t, &n.title, &TextStyle::new(13.5, th.text).semibold(), Align::Left);
    let age = (chrono::Local::now() - n.at).num_minutes();
    let when = if age < 1 { "now".into() } else if age < 60 { format!("{age}m ago") } else { n.at.format("%H:%M").to_string() };
    if !ui.hovering(r) {
        ui.cv.text(Rect::new(x, t.y, w, 18.0), &when, &TextStyle::new(11.5, th.text2), Align::Right);
    }
    if has {
        ui.clip(Rect::new(x, r.y + 28.0, w, r.h - 34.0), |ui| {
            ui.cv.paragraph(Rect::new(x, r.y + 28.0, w, 50.0), &n.body, &TextStyle::new(12.5, th.text.fade(0.78)), Align::Left);
        });
    }
}

/// One month, with today marked. Shared with nothing else; the Calendar app has its own.
fn calendar(ui: &mut sienna_kit::Ui, th: &sienna_kit::Theme, r: Rect, off: &mut i32) {
    ui.cv.fill(r, 14.0, if th.dark { Color::white(0.08) } else { Color::white(0.50) });
    let today = chrono::Local::now().date_naive();
    let m0 = today.year() * 12 + today.month0() as i32 + *off;
    let first = chrono::NaiveDate::from_ymd_opt(m0.div_euclid(12), m0.rem_euclid(12) as u32 + 1, 1).unwrap_or(today);
    let mut a = r.inset_xy(14.0, 9.0);
    let head = a.cut_top(28.0);
    ui.cv.text(head, &first.format("%B %Y").to_string(), &TextStyle::new(14.5, th.text).semibold(), Align::Left);
    if ui.icon_button(Rect::new(head.right() - 52.0, head.y + 1.0, 26.0, 26.0), "chevron-left") {
        *off -= 1;
    }
    if ui.icon_button(Rect::new(head.right() - 24.0, head.y + 1.0, 26.0, 26.0), "chevron-right") {
        *off += 1;
    }
    let cw = a.w / 7.0;
    let days = a.cut_top(22.0);
    for (i, d) in ["M", "T", "W", "T", "F", "S", "S"].iter().enumerate() {
        ui.cv.text(Rect::new(days.x + i as f32 * cw, days.y, cw, 22.0), d, &TextStyle::new(11.5, th.text2).medium(), Align::Center);
    }
    let lead = first.weekday().num_days_from_monday() as i64;
    let ch = a.h / 6.0;
    for i in 0..42 {
        let d = first + chrono::Duration::days(i - lead);
        let c = Rect::new(a.x + (i % 7) as f32 * cw, a.y + (i / 7) as f32 * ch, cw, ch);
        let inside = d.month() == first.month();
        let now = d == today;
        if now {
            ui.cv.circle(c.cx(), c.cy(), 13.0, th.accent);
        }
        let col = if now { Color::WHITE } else if inside { th.text } else { th.text3 };
        ui.cv.text(c, &d.day().to_string(), &TextStyle::new(13.0, col).weight(if now { 650 } else { 400 }), Align::Center);
    }
}
