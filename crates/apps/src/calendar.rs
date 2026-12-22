//! Calendar with your own events, saved on this computer.

use crate::Res;
use chrono::{Datelike, Duration, NaiveDate};
use serde::{Deserialize, Serialize};
use sienna_kit::{client, Align, Color, Look, Menu, MenuItem as M, Rect, Sym, TextStyle, Ui};
use std::path::PathBuf;

#[derive(Clone, Serialize, Deserialize)]
struct Event {
    date: NaiveDate,
    time: String,
    title: String,
    color: usize,
}

struct Cal {
    month: NaiveDate,
    sel: NaiveDate,
    events: Vec<Event>,
    edit: Option<(Option<usize>, Event)>,
}

const COLORS: [u32; 6] = [0x0a84ff, 0xff453a, 0x32c759, 0xff9f0a, 0xbf5af2, 0xb5532f];

fn store() -> PathBuf {
    sienna_kit::files::home().join(".local/share/sienna/calendar.json")
}

impl Cal {
    fn save(&mut self) {
        self.events.sort_by(|a, b| (a.date, &a.time).cmp(&(b.date, &b.time)));
        let p = store();
        let _ = std::fs::create_dir_all(p.parent().unwrap());
        let _ = std::fs::write(p, serde_json::to_string_pretty(&self.events).unwrap_or_default());
    }
    fn shift(&mut self, n: i32) {
        let m = self.month.year() * 12 + self.month.month0() as i32 + n;
        self.month = NaiveDate::from_ymd_opt(m.div_euclid(12), m.rem_euclid(12) as u32 + 1, 1).unwrap_or(self.month);
    }
    fn new_event(&mut self) {
        self.edit = Some((None, Event { date: self.sel, time: "09:00".into(), title: String::new(), color: 0 }));
    }
}

impl client::App for Cal {
    fn menus(&self) -> Vec<Menu> {
        vec![
            Menu::new("File", vec![M::key("new", "New Event", "Ctrl+N")]),
            Menu::edit(),
            Menu::new("View", vec![M::key("today", "Go to Today", "Ctrl+T"), M::key("next", "Next Month", "Ctrl+Right"), M::key("prev", "Previous Month", "Ctrl+Left")]),
        ]
    }
    fn ui(&mut self, ui: &mut Ui) {
        let today = chrono::Local::now().date_naive();
        for a in ui.take_menu() {
            match a.as_str() {
                "new" => self.new_event(),
                "today" => {
                    self.sel = today;
                    self.month = today.with_day(1).unwrap();
                }
                "next" => self.shift(1),
                "prev" => self.shift(-1),
                _ => {}
            }
        }
        let b = ui.bounds();
        let th = ui.th;
        let open = self.edit.is_some();
        ui.enable(!open, |ui| {
            ui.cv.rect(b, th.content);
            let bar = Rect::new(0.0, 0.0, b.w, 58.0);
            ui.label(Rect::new(88.0, 0.0, 330.0, 58.0), &self.month.format("%B %Y").to_string(), &TextStyle::new(22.0, th.text).bold(), Align::Left);
            if ui.icon_button(Rect::new(b.w - 50.0, 15.0, 30.0, 28.0), "chevron-right") {
                self.shift(1);
            }
            if ui.button(Rect::new(b.w - 122.0, 16.0, 68.0, 26.0), "Today") {
                self.sel = today;
                self.month = today.with_day(1).unwrap();
            }
            if ui.icon_button(Rect::new(b.w - 156.0, 15.0, 30.0, 28.0), "chevron-left") {
                self.shift(-1);
            }
            if ui.icon_button(Rect::new(b.w - 196.0, 15.0, 30.0, 28.0), "plus") {
                self.new_event();
            }
            ui.drag_area(bar);
            if ui.inp.scroll.1.abs() > 30.0 {
                let d = ui.inp.scroll.1.signum() as i32;
                ui.inp.scroll.1 = 0.0;
                self.shift(d);
            }
            let days = Rect::new(0.0, 58.0, b.w, 24.0);
            let cw = b.w / 7.0;
            for (i, d) in ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"].iter().enumerate() {
                ui.label(Rect::new(i as f32 * cw, days.y, cw - 9.0, 24.0), d, &TextStyle::new(12.0, th.text2).medium(), Align::Right);
            }
            let lead = self.month.weekday().num_days_from_monday() as i64;
            let g = Rect::new(0.0, 84.0, b.w, b.h - 84.0);
            let ch = g.h / 6.0;
            for i in 0..42i64 {
                let d = self.month + Duration::days(i - lead);
                let c = Rect::new((i % 7) as f32 * cw, g.y + (i / 7) as f32 * ch, cw, ch);
                let inside = d.month() == self.month.month();
                if d.weekday().num_days_from_monday() > 4 {
                    ui.cv.rect(c, th.content_alt);
                }
                if d == self.sel {
                    ui.cv.rect(c, th.accent.fade(0.10));
                }
                ui.hline(c.x, c.y, c.w);
                if i % 7 > 0 {
                    ui.vline(c.x, c.y, c.h);
                }
                let r = ui.style(13.0);
                let t = d.day().to_string();
                let nr = Rect::new(c.right() - 31.0, c.y + 5.0, 24.0, 24.0);
                if d == today {
                    ui.cv.circle(nr.cx(), nr.cy(), 12.0, th.red);
                }
                let col = if d == today { Color::WHITE } else if inside { th.text } else { th.text3 };
                ui.label(nr, &t, &r.color(col).weight(if d == today { 650 } else { 400 }), Align::Center);
                let mut y = c.y + 32.0;
                let mut hit = false;
                let day: Vec<usize> = (0..self.events.len()).filter(|k| self.events[*k].date == d).collect();
                let fit = (((c.bottom() - y) / 19.0) as usize).max(1);
                for (n, k) in day.iter().enumerate() {
                    let e = self.events[*k].clone();
                    if n + 1 == fit && day.len() > fit {
                        ui.label(Rect::new(c.x + 8.0, y, cw - 12.0, 17.0), &format!("{} more", day.len() - n), &TextStyle::new(11.0, th.text2), Align::Left);
                        break;
                    }
                    let r = Rect::new(c.x + 4.0, y, cw - 8.0, 17.0);
                    let k2 = Color::hex(COLORS[e.color % 6]);
                    ui.cv.fill(r, 4.5, k2.fade(if th.dark { 0.34 } else { 0.18 }));
                    ui.cv.fill(Rect::new(r.x + 2.0, r.y + 2.5, 3.0, 12.0), 1.5, k2);
                    ui.label(Rect::new(r.x + 9.0, r.y, r.w - 12.0, 17.0), &format!("{} {}", e.time, e.title), &TextStyle::new(11.0, th.text), Align::Left);
                    let resp = ui.interact(sienna_kit::ui::hash_id(("ev", k)), r);
                    if resp.clicked {
                        self.edit = Some((Some(*k), e));
                    }
                    hit |= resp.hovered || resp.held;
                    y += 19.0;
                }
                if !hit {
                    let resp = ui.interact(sienna_kit::ui::hash_id(("day", i)), c);
                    if resp.pressed {
                        self.sel = d;
                    }
                    if resp.double {
                        self.sel = d;
                        self.new_event();
                    }
                }
            }
        });
        if let Some((idx, mut e)) = self.edit.take() {
            let mut keep = true;
            ui.cv.rect(b, Color::black(if th.dark { 0.4 } else { 0.2 }));
            let r = b.centered(380.0, 236.0);
            crate::sys::sheet(ui, r);
            ui.label(Rect::new(r.x + 20.0, r.y + 14.0, 300.0, 24.0), if idx.is_some() { "Edit Event" } else { "New Event" }, &TextStyle::new(15.0, th.text).semibold(), Align::Left);
            ui.label(Rect::new(r.x + 20.0, r.y + 14.0, r.w - 40.0, 24.0), &e.date.format("%a %-d %B").to_string(), &TextStyle::new(13.0, th.text2), Align::Right);
            if ui.mem.focus.is_none() {
                ui.focus("title");
            }
            let f = ui.field(Rect::new(r.x + 20.0, r.y + 52.0, r.w - 40.0, 30.0), "title", &mut e.title, "Title");
            ui.label(Rect::new(r.x + 20.0, r.y + 96.0, 60.0, 28.0), "Time", &ui.style(13.0), Align::Left);
            ui.field(Rect::new(r.x + 70.0, r.y + 96.0, 80.0, 28.0), "time", &mut e.time, "09:00");
            for (i, c) in COLORS.iter().enumerate() {
                let (x, y) = (r.x + 180.0 + i as f32 * 28.0, r.y + 110.0);
                ui.cv.circle(x, y, 9.0, Color::hex(*c));
                if e.color == i {
                    ui.cv.stroke(Rect::new(x - 12.5, y - 12.5, 25.0, 25.0), 12.5, 2.0, Color::hex(*c));
                }
                if ui.interact(sienna_kit::ui::hash_id(("c", i)), Rect::new(x - 12.0, y - 12.0, 24.0, 24.0)).clicked {
                    e.color = i;
                }
            }
            let y = r.bottom() - 46.0;
            let ok = !e.title.trim().is_empty();
            if (ui.button_look(Rect::new(r.right() - 110.0, y, 90.0, 28.0), "Save", Look::Primary, ok) || f.submitted) && ok {
                match idx {
                    Some(i) => self.events[i] = e.clone(),
                    None => self.events.push(e.clone()),
                }
                self.save();
                keep = false;
            }
            if ui.button(Rect::new(r.right() - 208.0, y, 90.0, 28.0), "Cancel") || f.cancelled || ui.key_sym(Sym::Escape) {
                keep = false;
            }
            if let Some(i) = idx {
                if ui.button_look(Rect::new(r.x + 20.0, y, 80.0, 28.0), "Delete", Look::Danger, true) {
                    self.events.remove(i);
                    self.save();
                    keep = false;
                }
            }
            if keep {
                self.edit = Some((idx, e));
            } else {
                ui.unfocus();
            }
        }
    }
}

pub fn run() -> Res {
    let today = chrono::Local::now().date_naive();
    let events = std::fs::read_to_string(store()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    let mut o = client::WindowOptions::new("sienna-calendar", "Calendar", 900, 640);
    o.min = (640, 480);
    o.lights = (22, 29);
    client::run(o, |_| Cal { month: today.with_day(1).unwrap(), sel: today, events, edit: None })
}
