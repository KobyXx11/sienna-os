//! Control Center: quick switches and sliders.

use super::{card, Act, Panel, BAR_H};
use crate::state::Sienna;
use sienna_kit::{Align, Color, Rect, TextStyle, Theme, Ui};

#[derive(Default)]
pub struct Control {
    pub panel: Panel,
}

fn tile(ui: &mut Ui, th: &Theme, r: Rect) {
    ui.cv.fill(r, 14.0, if th.dark { Color::white(0.09) } else { Color::white(0.52) });
    ui.cv.stroke(r, 14.0, 0.6, if th.dark { Color::white(0.08) } else { Color::black(0.05) });
}

fn round_switch(ui: &mut Ui, th: &Theme, r: Rect, sym: &str, title: &str, sub: &str, on: bool) -> bool {
    let resp = ui.interact(sienna_kit::ui::hash_id(("rs", title)), r);
    let c = Rect::new(r.x, r.cy() - 15.0, 30.0, 30.0);
    let fill = if on { th.accent } else if th.dark { Color::white(0.16) } else { Color::black(0.10) };
    ui.cv.circle(c.cx(), c.cy(), 15.0, if resp.held { fill.mix(Color::BLACK, 0.15) } else { fill });
    ui.cv.symbol(sym, c.centered(16.0, 16.0), if on { Color::WHITE } else { th.text }, 1.15);
    ui.cv.text(Rect::new(r.x + 39.0, r.cy() - 16.0, r.w - 40.0, 16.0), title, &TextStyle::new(13.0, th.text).semibold(), Align::Left);
    ui.cv.text(Rect::new(r.x + 39.0, r.cy() + 0.0, r.w - 40.0, 15.0), sub, &TextStyle::new(11.5, th.text2), Align::Left);
    resp.clicked
}

fn big_slider(ui: &mut Ui, th: &Theme, r: Rect, key: &str, sym: &str, v: &mut f32) -> bool {
    // A thick bar you can grab anywhere.
    let id = sienna_kit::ui::hash_id(("big", key));
    let resp = ui.interact(id, r);
    let mut changed = false;
    if resp.held {
        let k = ((ui.mouse().0 - r.x - r.h / 2.0) / (r.w - r.h)).clamp(0.0, 1.0);
        changed = (k - *v).abs() > 0.002;
        *v = k;
    } else if resp.hovered && ui.inp.scroll.1 != 0.0 {
        let k = (*v - ui.inp.scroll.1 / 700.0).clamp(0.0, 1.0);
        changed = k != *v;
        *v = k;
    }
    let rad = r.h / 2.0;
    ui.cv.fill(r, rad, if th.dark { Color::white(0.13) } else { Color::black(0.09) });
    let w = r.h + (r.w - r.h) * *v;
    ui.cv.fill(Rect::new(r.x, r.y, w, r.h), rad, Color::WHITE);
    ui.cv.shadow(Rect::new(r.x + w - r.h, r.y, r.h, r.h), rad, 3.0, Color::black(0.18));
    ui.cv.circle(r.x + w - rad, r.cy(), rad, Color::WHITE);
    ui.cv.symbol(sym, Rect::new(r.x + 5.0, r.cy() - 7.0, 14.0, 14.0), Color::black(0.5), 1.2);
    changed
}

impl Sienna {
    pub fn toggle_control(&mut self) {
        if self.ui.control.take().is_none() {
            self.ui.notes.center = None;
            self.ui.running.panel = None;
            self.close_menus();
            let r = Rect::new(self.size.0 - 330.0, BAR_H + 7.0, 320.0, 344.0);
            self.ui.control = Some(Control { panel: Panel::at(r) });
        }
        self.queue_redraw();
    }

    pub fn paint_control(&mut self, acts: &mut Vec<Act>) {
        let Some(mut c) = self.ui.control.take() else { return };
        if !c.panel.due() {
            self.ui.control = Some(c);
            return;
        }
        let th = self.theme();
        let (scale, time) = (self.scale, self.time());
        let s = self.settings.clone();
        let net = crate::system::network();
        c.panel.paint(th, scale, time, |ui| {
            let b = ui.bounds();
            card(ui.cv, &th, b, 20.0);
            let g = 11.0;
            let mut a = b.inset(12.0);
            let top = a.cut_top(116.0);
            let cols = top.cols(2, g);
            tile(ui, &th, cols[0]);
            let i = cols[0].inset_xy(11.0, 8.0);
            let (n1, n2, n3) = match net {
                crate::system::Net::Wifi => ("wifi", "Wi-Fi", "Connected"),
                crate::system::Net::Wired => ("globe", "Network", "Connected"),
                crate::system::Net::Off => ("globe", "Network", "Not connected"),
            };
            if round_switch(ui, &th, Rect::new(i.x, i.y, i.w, 50.0), n1, n2, n3, net != crate::system::Net::Off) {
                acts.push(Act::Settings("network"));
            }
            if round_switch(ui, &th, Rect::new(i.x, i.y + 50.0, i.w, 50.0), "contrast", "Dark Mode", if s.dark { "On" } else { "Off" }, s.dark) {
                acts.push(Act::Set(Box::new(|s| s.dark = !s.dark)));
            }
            tile(ui, &th, cols[1]);
            let i = cols[1].inset_xy(11.0, 8.0);
            if round_switch(ui, &th, Rect::new(i.x, i.y, i.w, 50.0), "moon", "Focus", if s.do_not_disturb { "On" } else { "Off" }, s.do_not_disturb) {
                acts.push(Act::Set(Box::new(|s| s.do_not_disturb = !s.do_not_disturb)));
            }
            if round_switch(ui, &th, Rect::new(i.x, i.y + 50.0, i.w, 50.0), "sun", "Night Shift", if s.night_shift { "On" } else { "Off" }, s.night_shift) {
                acts.push(Act::Set(Box::new(|s| s.night_shift = !s.night_shift)));
            }
            a.cut_top(g);
            for (name, sym, is_vol) in [("Display", "sun", false), ("Sound", if s.muted { "speaker-off" } else { "speaker-low" }, true)] {
                let r = a.cut_top(64.0);
                tile(ui, &th, r);
                ui.cv.text(Rect::new(r.x + 13.0, r.y + 7.0, 200.0, 18.0), name, &TextStyle::new(13.0, th.text).semibold(), Align::Left);
                let mut v = if is_vol { if s.muted { 0.0 } else { s.volume as f32 / 100.0 } } else { (s.brightness - 0.3) / 0.7 };
                if big_slider(ui, &th, Rect::new(r.x + 12.0, r.y + 30.0, r.w - 24.0, 24.0), name, sym, &mut v) {
                    acts.push(Act::Set(Box::new(move |s| {
                        if is_vol {
                            s.volume = (v * 100.0).round() as u32;
                            s.muted = false;
                        } else {
                            s.brightness = 0.3 + v * 0.7;
                        }
                    })));
                }
                a.cut_top(g);
            }
            for (r, (sym, name, act)) in a.cols(3, g).into_iter().zip([("camera", "Screenshot", 0), ("lock", "Lock", 1), ("gear", "Settings", 2)]) {
                tile(ui, &th, r);
                let resp = ui.interact(sienna_kit::ui::hash_id(("cc", name)), r);
                if resp.hovered {
                    ui.cv.fill(r, 14.0, th.hover);
                }
                ui.cv.symbol(sym, Rect::new(r.cx() - 9.0, r.y + 7.0, 18.0, 18.0), th.text.fade(0.85), 1.1);
                ui.cv.text(Rect::new(r.x, r.bottom() - 18.0, r.w, 14.0), name, &TextStyle::new(11.0, th.text2), Align::Center);
                if resp.clicked {
                    acts.push(Act::ClosePanels);
                    acts.push(match act {
                        0 => Act::Shot(false),
                        1 => Act::Lock,
                        _ => Act::Activate("sienna-settings".into()),
                    });
                }
            }
        });
        self.ui.control = Some(c);
    }
}
