//! Small windows of the desktop's own: About and confirmations.

use super::{card, Act, Panel};
use crate::state::Sienna;
use sienna_kit::{icons, Align, Color, Look, Rect, Sym, TextStyle};

pub enum What {
    About(Vec<(String, String)>),
    AppAbout { name: String, icon: String, detail: String },
    Power { kind: &'static str, until: std::time::Instant },
    EmptyTrash,
}

pub struct Dialog {
    pub panel: Panel,
    pub what: What,
}

impl Sienna {
    fn show(&mut self, what: What, w: f32, h: f32) {
        self.close_menus();
        let r = Rect::new((self.size.0 - w) / 2.0, (self.size.1 - h) * 0.40, w, h);
        self.ui.dialog = Some(Dialog { panel: Panel::at(r), what });
        let kb = self.keyboard.clone();
        kb.set_focus(self, None, crate::state::next_serial());
        self.queue_redraw();
    }
    pub fn show_about(&mut self) {
        let gpu = self.backend.as_mut().map(|b| b.describe()).unwrap_or_default();
        let mut v = crate::system::about();
        v.insert(2, ("Graphics".into(), gpu));
        v.insert(3, ("Display".into(), format!("{} × {}", (self.size.0 as f64 * self.scale) as i32, (self.size.1 as f64 * self.scale) as i32)));
        self.show(What::About(v), 340.0, 452.0);
    }
    pub fn show_app_about(&mut self, win: u64, name: &str) {
        let Some(w) = self.win(win) else { return };
        let detail = match &w.app {
            Some(a) if a.builtin => format!("Part of Sienna {}. Written in Rust.", sienna_kit::VERSION),
            Some(a) if !a.comment.is_empty() => a.comment.clone(),
            _ if w.app_id.to_lowercase().ends_with(".exe") => "A Windows program, running with Wine.".into(),
            _ => w.app_id.clone(),
        };
        let icon = w.icon();
        self.show(What::AppAbout { name: name.into(), icon, detail }, 300.0, 230.0);
    }
    pub fn confirm_power(&mut self, kind: &'static str) {
        self.show(What::Power { kind, until: std::time::Instant::now() + std::time::Duration::from_secs(60) }, 420.0, 158.0);
    }
    pub fn confirm_empty_trash(&mut self) {
        if self.ui.dock.trash_full {
            self.show(What::EmptyTrash, 420.0, 158.0);
        }
    }

    pub fn paint_dialog(&mut self, acts: &mut Vec<Act>) {
        let Some(mut d) = self.ui.dialog.take() else { return };
        if let What::Power { kind, until } = &d.what {
            if *until <= std::time::Instant::now() {
                acts.push(Act::Power(kind));
                return;
            }
        }
        if !d.panel.due() {
            self.ui.dialog = Some(d);
            return;
        }
        let th = self.theme();
        let (scale, time) = (self.scale, self.time());
        let mut close = false;
        let mut empty = false;
        let what = &mut d.what;
        d.panel.paint(th, scale, time, |ui| {
            let b = ui.bounds();
            card(ui.cv, &th, b, 16.0);
            if th.dark {
                ui.cv.fill(b, 16.0, Color::rgba(0.12, 0.12, 0.13, 0.55));
            } else {
                ui.cv.fill(b, 16.0, Color::white(0.45));
            }
            if ui.key_sym(Sym::Escape) {
                close = true;
            }
            let enter = ui.key_sym(Sym::Enter);
            match what {
                What::About(rows) => {
                    crate::windows::draw_lights(ui.cv, 18.0, 18.0, false, false, None, false, th.dark);
                    let red = Rect::new(9.0, 9.0, 18.0, 18.0);
                    ui.cv.circle(18.0, 18.0, 6.0, Color::hex(0xff5f57));
                    if ui.interact(sienna_kit::ui::hash_id("close"), red).clicked || enter {
                        close = true;
                    }
                    ui.cv.image(&icons::icon("sienna-logo", (112.0 * scale) as u32), Rect::new(b.cx() - 56.0, 36.0, 112.0, 112.0), 0.0, 1.0);
                    ui.cv.text(Rect::new(0.0, 152.0, b.w, 34.0), "Sienna", &TextStyle::new(27.0, th.text).bold(), Align::Center);
                    ui.cv.text(Rect::new(0.0, 184.0, b.w, 20.0), &format!("Version {}", sienna_kit::VERSION), &TextStyle::new(13.0, th.text2), Align::Center);
                    let mut y = 220.0;
                    for (k, v) in rows.iter() {
                        ui.cv.text(Rect::new(10.0, y, 98.0, 21.0), k, &TextStyle::new(12.5, th.text).semibold(), Align::Right);
                        ui.cv.text(Rect::new(118.0, y, b.w - 134.0, 21.0), v, &TextStyle::new(12.5, th.text2), Align::Left);
                        y += 22.0;
                    }
                    if ui.button(Rect::new(b.cx() - 58.0, b.h - 72.0, 116.0, 26.0), "More Info…") {
                        acts.push(Act::Settings("about"));
                        close = true;
                    }
                    ui.cv.text(Rect::new(0.0, b.h - 34.0, b.w, 18.0), "Desktop and apps written in Rust, on Linux", &TextStyle::new(11.0, th.text3), Align::Center);
                }
                What::AppAbout { name, icon, detail } => {
                    ui.cv.image(&icons::icon(icon, (80.0 * scale) as u32), Rect::new(b.cx() - 40.0, 18.0, 80.0, 80.0), 0.0, 1.0);
                    ui.cv.text(Rect::new(10.0, 102.0, b.w - 20.0, 26.0), name, &TextStyle::new(18.0, th.text).bold(), Align::Center);
                    ui.cv.paragraph(Rect::new(24.0, 132.0, b.w - 48.0, 44.0), detail, &TextStyle::new(12.5, th.text2), Align::Center);
                    if ui.primary(Rect::new(b.cx() - 50.0, b.h - 42.0, 100.0, 26.0), "OK") || enter {
                        close = true;
                    }
                }
                What::Power { kind, until } => {
                    let (t, verb, icon) = match *kind {
                        "restart" => ("Are you sure you want to restart?", "Restart", "restart"),
                        "off" => ("Are you sure you want to shut down?", "Shut Down", "power"),
                        "windows" => ("Restart this PC into Windows?", "Swap", "windows"),
                        _ => ("Are you sure you want to log out?", "Log Out", "person"),
                    };
                    let left = until.saturating_duration_since(std::time::Instant::now()).as_secs() + 1;
                    ui.repaint_in(0.25);
                    ui.cv.fill(Rect::new(20.0, 22.0, 52.0, 52.0), 13.0, th.accent);
                    ui.cv.symbol(icon, Rect::new(32.0, 34.0, 28.0, 28.0), Color::WHITE, 1.1);
                    ui.cv.text(Rect::new(88.0, 20.0, b.w - 100.0, 24.0), t, &TextStyle::new(14.5, th.text).semibold(), Align::Left);
                    ui.cv.paragraph(Rect::new(88.0, 46.0, b.w - 108.0, 40.0), &format!("This happens by itself in {left} second{}. Save your work first.", if left == 1 { "" } else { "s" }), &TextStyle::new(12.5, th.text2), Align::Left);
                    if ui.primary(Rect::new(b.w - 122.0, b.h - 46.0, 104.0, 28.0), verb) || enter {
                        acts.push(Act::Power(kind));
                        close = true;
                    }
                    if ui.button(Rect::new(b.w - 226.0, b.h - 46.0, 94.0, 28.0), "Cancel") {
                        close = true;
                    }
                }
                What::EmptyTrash => {
                    ui.cv.image(&icons::icon("sienna-trash-full", (56.0 * scale) as u32), Rect::new(18.0, 20.0, 56.0, 56.0), 0.0, 1.0);
                    ui.cv.text(Rect::new(88.0, 20.0, b.w - 100.0, 24.0), "Empty the Bin?", &TextStyle::new(14.5, th.text).semibold(), Align::Left);
                    ui.cv.paragraph(Rect::new(88.0, 46.0, b.w - 108.0, 40.0), "Everything in it will be deleted for good. You can't undo this.", &TextStyle::new(12.5, th.text2), Align::Left);
                    if ui.button_look(Rect::new(b.w - 122.0, b.h - 46.0, 104.0, 28.0), "Empty Bin", Look::Danger, true) {
                        empty = true;
                        close = true;
                    }
                    if ui.button(Rect::new(b.w - 226.0, b.h - 46.0, 94.0, 28.0), "Cancel") {
                        close = true;
                    }
                }
            }
        });
        if empty {
            if let Err(e) = sienna_kit::files::empty_trash() {
                self.notify("The Bin couldn't be emptied", &e, "sienna-trash", "");
            }
            self.refresh_desktop();
        }
        if close {
            self.return_focus();
            self.redraw = true;
        } else {
            self.ui.dialog = Some(d);
        }
    }
}
