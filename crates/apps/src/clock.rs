//! Clock: world clock, stopwatch and timer.

use crate::Res;
use chrono::{Offset, TimeZone, Timelike};
use sienna_kit::{client, Align, Color, Look, Rect, TextStyle, Ui};
use std::time::{Duration, Instant};

struct Clock {
    tab: usize,
    sw_start: Option<Instant>,
    sw_kept: Duration,
    laps: Vec<Duration>,
    t_mins: [f32; 3],
    t_end: Option<Instant>,
    t_left: Option<Duration>,
    t_total: Duration,
    rang: bool,
}

/// City, hours from UTC without daylight saving, and the daylight-saving rule.
const CITIES: &[(&str, f32, char)] = &[
    ("Los Angeles", -8.0, 'u'),
    ("New York", -5.0, 'u'),
    ("São Paulo", -3.0, 'n'),
    ("London", 0.0, 'e'),
    ("Berlin", 1.0, 'e'),
    ("Dubai", 4.0, 'n'),
    ("Mumbai", 5.5, 'n'),
    ("Tokyo", 9.0, 'n'),
    ("Sydney", 10.0, 'a'),
];

fn nth_sunday(y: i32, m: u32, n: i32) -> chrono::NaiveDate {
    use chrono::Datelike;
    if n > 0 {
        let f = chrono::NaiveDate::from_ymd_opt(y, m, 1).unwrap();
        f + chrono::Duration::days(((7 - f.weekday().num_days_from_sunday()) % 7) as i64 + 7 * (n as i64 - 1))
    } else {
        let l = chrono::NaiveDate::from_ymd_opt(if m == 12 { y + 1 } else { y }, m % 12 + 1, 1).unwrap().pred_opt().unwrap();
        l - chrono::Duration::days(l.weekday().num_days_from_sunday() as i64)
    }
}

fn offset(base: f32, rule: char, now: chrono::NaiveDateTime) -> f32 {
    use chrono::Datelike;
    let (y, d) = (now.date().year(), now.date());
    let dst = match rule {
        'u' => d >= nth_sunday(y, 3, 2) && d < nth_sunday(y, 11, 1),
        'e' => d >= nth_sunday(y, 3, -1) && d < nth_sunday(y, 10, -1),
        'a' => d >= nth_sunday(y, 10, 1) || d < nth_sunday(y, 4, 1),
        _ => false,
    };
    base + dst as i32 as f32
}

fn face(ui: &mut Ui, cx: f32, cy: f32, r: f32, h: f32, m: f32, s: Option<f32>, night: bool) {
    let (bg, fg) = if night { (Color::hex(0x1c1c1e), Color::WHITE) } else { (Color::WHITE, Color::hex(0x1c1c1e)) };
    ui.cv.shadow(Rect::new(cx - r, cy - r + 1.0, r * 2.0, r * 2.0), r, 6.0, Color::black(0.22));
    ui.cv.circle(cx, cy, r, bg);
    let n = if r > 60.0 { 60 } else { 12 };
    for i in 0..n {
        let (sn, cs) = (i as f32 / n as f32 * std::f32::consts::TAU).sin_cos();
        let big = i % (n / 12) == 0;
        let (o, l) = (r * 0.93, if big { r * 0.10 } else { r * 0.05 });
        ui.cv.line(cx + sn * o, cy - cs * o, cx + sn * (o - l), cy - cs * (o - l), if big { r * 0.028 } else { r * 0.013 }, fg.fade(if big { 0.75 } else { 0.35 }));
    }
    let mut hand = |a: f32, len: f32, w: f32, c: Color| {
        let (sn, cs) = (a * std::f32::consts::TAU).sin_cos();
        ui.cv.line(cx - sn * r * 0.12, cy + cs * r * 0.12, cx + sn * r * len, cy - cs * r * len, w, c);
    };
    hand(h / 12.0, 0.50, r * 0.065, fg);
    hand(m / 60.0, 0.76, r * 0.05, fg);
    if let Some(s) = s {
        hand(s / 60.0, 0.84, r * 0.02, Color::hex(0xff9500));
    }
    ui.cv.circle(cx, cy, r * 0.045, Color::hex(0xff9500));
}

fn show(d: Duration, cents: bool) -> String {
    let s = d.as_secs();
    let base = if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{:02}:{:02}", s / 60, s % 60) };
    if cents { format!("{base}.{:02}", d.subsec_millis() / 10) } else { base }
}

impl client::App for Clock {
    fn ui(&mut self, ui: &mut Ui) {
        let b = ui.bounds();
        let th = ui.th;
        ui.cv.rect(b, th.window);
        let bar = Rect::new(0.0, 0.0, b.w, 52.0);
        crate::sys::toolbar(ui, bar);
        ui.segmented(bar.centered(300.0, 28.0), "tabs", &["World Clock", "Stopwatch", "Timer"], &mut self.tab);
        ui.drag_area(bar);
        let a = Rect::new(0.0, 52.0, b.w, b.h - 52.0);
        match self.tab {
            0 => {
                let now = chrono::Local::now();
                ui.repaint_in(1.0 - now.nanosecond() as f64 % 1e9 / 1e9 + 0.005);
                let r = 82.0;
                let secs = now.second() as f32;
                let mins = now.minute() as f32 + secs / 60.0;
                face(ui, 128.0, a.y + 122.0, r, (now.hour() % 12) as f32 + mins / 60.0, mins, Some(secs), th.dark);
                ui.label(Rect::new(240.0, a.y + 56.0, 330.0, 66.0), &now.format("%H:%M:%S").to_string(), &TextStyle::new(54.0, th.text).weight(300).tabular(), Align::Left);
                ui.label(Rect::new(243.0, a.y + 122.0, 330.0, 24.0), &now.format("%A, %-d %B %Y").to_string(), &TextStyle::new(16.0, th.text2), Align::Left);
                let utc = now.naive_utc();
                let mine = now.offset().fix().local_minus_utc() as f32 / 3600.0;
                let list = Rect::new(20.0, a.y + 232.0, b.w - 40.0, b.h - a.y - 246.0);
                ui.group(list);
                ui.rows(list.inset(1.0), "cities", CITIES.len(), 56.0, |ui, i, r| {
                    let (n, base, rule) = CITIES[i];
                    let off = offset(base, rule, utc);
                    let t = utc + chrono::Duration::minutes((off * 60.0) as i64);
                    let hf = t.hour() as f32 + t.minute() as f32 / 60.0;
                    face(ui, r.x + 34.0, r.cy(), 19.0, hf % 12.0, t.minute() as f32, None, !(6.0..18.0).contains(&hf));
                    let d = off - mine;
                    let rel = if d == 0.0 { "Same time as you".into() } else { format!("{} hour{} {}", d.abs(), if d.abs() == 1.0 { "" } else { "s" }, if d > 0.0 { "ahead" } else { "behind" }) };
                    ui.label(Rect::new(r.x + 68.0, r.y + 9.0, 250.0, 20.0), n, &TextStyle::new(14.0, th.text).medium(), Align::Left);
                    ui.label(Rect::new(r.x + 68.0, r.y + 28.0, 250.0, 18.0), &rel, &TextStyle::new(12.0, th.text2), Align::Left);
                    ui.label(Rect::new(r.x, r.y, r.w - 18.0, r.h), &t.format("%H:%M").to_string(), &TextStyle::new(24.0, th.text).weight(350).tabular(), Align::Right);
                    if i > 0 {
                        ui.hline(r.x + 68.0, r.y, r.w - 68.0);
                    }
                });
            }
            1 => {
                let run = self.sw_start.is_some();
                let t = self.sw_kept + self.sw_start.map_or(Duration::ZERO, |s| s.elapsed());
                if run {
                    ui.repaint_in(0.03);
                }
                ui.label(Rect::new(0.0, a.y + 40.0, b.w, 90.0), &show(t, true), &TextStyle::new(72.0, th.text).weight(250).tabular(), Align::Center);
                if ui.button(Rect::new(b.cx() - 130.0, a.y + 150.0, 120.0, 34.0), if run { "Lap" } else { "Reset" }) {
                    if run {
                        self.laps.insert(0, t);
                    } else {
                        self.sw_kept = Duration::ZERO;
                        self.laps.clear();
                    }
                }
                if ui.button_look(Rect::new(b.cx() + 10.0, a.y + 150.0, 120.0, 34.0), if run { "Stop" } else { "Start" }, if run { Look::Danger } else { Look::Primary }, true) {
                    match self.sw_start.take() {
                        Some(s) => self.sw_kept += s.elapsed(),
                        None => self.sw_start = Some(Instant::now()),
                    }
                }
                let list = Rect::new(60.0, a.y + 210.0, b.w - 120.0, a.h - 226.0);
                let laps = &self.laps;
                ui.rows(list, "laps", laps.len(), 34.0, |ui, i, r| {
                    let lap = laps[i] - laps.get(i + 1).copied().unwrap_or_default();
                    ui.label(r.inset_xy(10.0, 0.0), &format!("Lap {}", laps.len() - i), &TextStyle::new(14.0, th.text2), Align::Left);
                    ui.label(r.inset_xy(10.0, 0.0), &show(lap, true), &TextStyle::new(14.0, th.text).tabular(), Align::Right);
                    ui.hline(r.x, r.bottom(), r.w);
                });
            }
            _ => self.timer(ui, a),
        }
        if let Some(e) = self.t_end {
            if e <= Instant::now() {
                self.t_end = None;
                self.t_left = None;
                self.rang = true;
                std::thread::spawn(|| crate::sys::notify("Timer finished", "Time's up.", "sienna-clock"));
            } else {
                ui.repaint_in(0.2);
            }
        }
    }
}

impl Clock {
    fn timer(&mut self, ui: &mut Ui, a: Rect) {
        let th = ui.th;
        let left = self.t_end.map(|e| e.saturating_duration_since(Instant::now())).or(self.t_left);
        if let Some(l) = left {
            let (cx, cy, r) = (a.cx(), a.y + 150.0, 112.0);
            let k = l.as_secs_f32() / self.t_total.as_secs_f32().max(0.1);
            ui.cv.stroke(Rect::new(cx - r, cy - r, r * 2.0, r * 2.0), r, 9.0, th.line);
            let pts: Vec<(f32, f32)> = (0..=90)
                .map(|i| {
                    let (s, c) = (i as f32 / 90.0 * k * std::f32::consts::TAU).sin_cos();
                    (cx + s * (r - 4.5), cy - c * (r - 4.5))
                })
                .collect();
            ui.cv.polyline(&pts, 9.0, th.orange);
            ui.label(Rect::new(cx - 100.0, cy - 36.0, 200.0, 72.0), &show(l + Duration::from_millis(999), false), &TextStyle::new(48.0, th.text).weight(300).tabular(), Align::Center);
            let y = a.y + 292.0;
            if ui.button(Rect::new(cx - 130.0, y, 120.0, 34.0), "Cancel") {
                self.t_end = None;
                self.t_left = None;
            }
            let run = self.t_end.is_some();
            if ui.primary(Rect::new(cx + 10.0, y, 120.0, 34.0), if run { "Pause" } else { "Resume" }) {
                if run {
                    self.t_left = Some(l);
                    self.t_end = None;
                } else {
                    self.t_end = Some(Instant::now() + l);
                    self.t_left = None;
                }
            }
            return;
        }
        let mut y = a.y + 34.0;
        if self.rang {
            ui.label(Rect::new(0.0, a.y + 6.0, a.w, 24.0), "Time's up", &TextStyle::new(15.0, th.orange).semibold(), Align::Center);
        }
        for (i, (n, max)) in [("Hours", 23.0), ("Minutes", 59.0), ("Seconds", 59.0)].iter().enumerate() {
            ui.label(Rect::new(a.cx() - 220.0, y, 90.0, 30.0), n, &TextStyle::new(14.0, th.text), Align::Left);
            ui.slider(Rect::new(a.cx() - 130.0, y, 270.0, 30.0), ("t", i), &mut self.t_mins[i], 0.0, *max);
            self.t_mins[i] = self.t_mins[i].round();
            ui.label(Rect::new(a.cx() + 150.0, y, 60.0, 30.0), &format!("{:02}", self.t_mins[i]), &TextStyle::new(22.0, th.text).tabular(), Align::Right);
            y += 46.0;
        }
        for (i, (n, m)) in [("1 min", 1.0), ("5 min", 5.0), ("10 min", 10.0), ("25 min", 25.0)].iter().enumerate() {
            if ui.button(Rect::new(a.cx() - 182.0 + i as f32 * 92.0, y + 10.0, 84.0, 30.0), n) {
                self.t_mins = [0.0, *m, 0.0];
            }
        }
        let total = Duration::from_secs((self.t_mins[0] * 3600.0 + self.t_mins[1] * 60.0 + self.t_mins[2]) as u64);
        if ui.button_look(Rect::new(a.cx() - 70.0, y + 64.0, 140.0, 36.0), "Start", Look::Primary, !total.is_zero()) {
            self.t_total = total;
            self.t_end = Some(Instant::now() + total);
            self.rang = false;
        }
    }
}

pub fn run() -> Res {
    let _ = chrono::Local.timestamp_opt(0, 0);
    let mut o = client::WindowOptions::new("sienna-clock", "Clock", 600, 620);
    o.min = (560, 480);
    o.lights = (22, 26);
    client::run(o, |_| Clock {
        tab: 0,
        sw_start: None,
        sw_kept: Duration::ZERO,
        laps: vec![],
        t_mins: [0.0, 5.0, 0.0],
        t_end: None,
        t_left: None,
        t_total: Duration::ZERO,
        rang: false,
    })
}
