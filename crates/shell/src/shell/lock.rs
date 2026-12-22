//! The lock screen.

use super::{Act, Panel};
use crate::state::Sienna;
use sienna_kit::{Align, Color, Paint, Rect, Sym, TextStyle};
use std::sync::mpsc;

pub struct Lock {
    pub panel: Panel,
    pw: String,
    wrong: Option<f64>,
    checking: Option<mpsc::Receiver<bool>>,
    needs_pw: bool,
}

impl Sienna {
    pub fn lock(&mut self) {
        if self.ui.lock.is_some() {
            return;
        }
        self.close_menus();
        self.close_search();
        self.ui.pad = None;
        self.ui.control = None;
        self.ui.notes.center = None;
        self.ui.dialog = None;
        self.ui.mission = None;
        self.release_pointer();
        let r = Rect::new(0.0, 0.0, self.size.0, self.size.1);
        self.ui.lock = Some(Lock { panel: Panel::at(r), pw: String::new(), wrong: None, checking: None, needs_pw: crate::system::has_password() });
        let kb = self.keyboard.clone();
        kb.set_focus(self, None, crate::state::next_serial());
        self.queue_redraw();
    }

    pub fn paint_lock(&mut self, acts: &mut Vec<Act>) {
        let Some(mut l) = self.ui.lock.take() else { return };
        let time = self.time();
        if let Some(ok) = l.checking.as_ref().and_then(|c| c.try_recv().ok()) {
            l.checking = None;
            l.pw.clear();
            l.panel.dirty = true;
            if ok {
                acts.push(Act::Unlock);
            } else {
                l.wrong = Some(time);
            }
        }
        if !l.panel.due() {
            self.ui.lock = Some(l);
            return;
        }
        let th = self.theme();
        let scale = self.scale;
        let name = self.settings.full_name.clone();
        let h24 = self.settings.clock_24h;
        let busy = l.checking.is_some();
        let (pw, wrong, needs) = (&mut l.pw, l.wrong, l.needs_pw);
        let mut go = false;
        l.panel.paint(th, scale, time, |ui| {
            let b = ui.bounds();
            ui.cv.rect(b, Color::black(if th.dark { 0.30 } else { 0.16 }));
            let now = chrono::Local::now();
            ui.cv.text(Rect::new(0.0, b.h * 0.10, b.w, 30.0), &now.format("%A, %-d %B").to_string(), &TextStyle::new(22.0, Color::white(0.92)).semibold(), Align::Center);
            ui.cv.text(Rect::new(0.0, b.h * 0.10 + 26.0, b.w, 116.0), &now.format(if h24 { "%H:%M" } else { "%-I:%M" }).to_string(), &TextStyle::new(100.0, Color::white(0.95)).bold().tabular(), Align::Center);
            ui.repaint_in(1.0);
            // Shakes the field when the password is wrong.
            let shake = wrong.map(|t| (time - t) as f32).filter(|t| *t < 0.45).map_or(0.0, |t| (t * 42.0).sin() * 11.0 * (1.0 - t / 0.45));
            if shake != 0.0 {
                ui.repaint();
            }
            let cy = b.h * 0.72;
            let av = Rect::new(b.cx() - 36.0, cy - 40.0, 72.0, 72.0);
            ui.cv.fill(av, 36.0, Paint::vertical(Color::hex(0xffb067), Color::hex(0xa5371f)));
            let ini: String = name.split_whitespace().filter_map(|w| w.chars().next()).take(2).collect();
            ui.cv.text(av, &ini.to_uppercase(), &TextStyle::new(27.0, Color::WHITE).semibold(), Align::Center);
            ui.cv.text(Rect::new(0.0, av.bottom() + 8.0, b.w, 24.0), &name, &TextStyle::new(16.0, Color::WHITE).semibold(), Align::Center);
            let f = Rect::new(b.cx() - 105.0 + shake, av.bottom() + 40.0, 210.0, 32.0);
            if needs {
                ui.cv.fill(f, 16.0, Color::white(0.24));
                ui.cv.stroke(f, 16.0, 0.8, Color::white(0.30));
                let was = ui.th;
                ui.th.text = Color::WHITE;
                ui.th.text3 = Color::white(0.72);
                ui.th.accent = Color::WHITE;
                if !ui.is_focused("pw") {
                    ui.focus("pw");
                }
                if busy {
                    ui.spinner(Rect::new(f.right() - 27.0, f.y + 7.0, 18.0, 18.0));
                }
                let r = ui.field_core(f.inset_xy(14.0, 0.0), "pw", pw, "Enter Password", true, false, 13.5);
                ui.th = was;
                go = r.submitted && !pw.is_empty() && !busy;
                if wrong.is_some_and(|t| time - t < 4.0) {
                    ui.cv.text(Rect::new(0.0, f.bottom() + 8.0, b.w, 20.0), "That password isn't right. Try again.", &TextStyle::new(12.5, Color::white(0.92)), Align::Center);
                }
            } else {
                ui.cv.text(f.inset_xy(-60.0, 0.0), "Click or press Enter to unlock", &TextStyle::new(13.5, Color::white(0.9)), Align::Center);
                if ui.inp.released[0] || ui.key(|k| matches!(k.sym, Sym::Enter | Sym::Char(' ') | Sym::Escape)).is_some() {
                    acts.push(Act::Unlock);
                }
            }
        });
        if go {
            let (tx, rx) = mpsc::channel();
            let p = l.pw.clone();
            std::thread::spawn(move || {
                let _ = tx.send(crate::system::check_password(&p));
            });
            l.checking = Some(rx);
        }
        if l.checking.is_some() {
            l.panel.wake = Some(std::time::Instant::now() + std::time::Duration::from_millis(50));
        }
        self.ui.lock = Some(l);
    }
}
