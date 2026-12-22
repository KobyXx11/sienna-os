//! Going back to Windows, when Sienna runs directly on the PC. Opened by
//! "Swap to Windows.bat" on the desktop.

use crate::{sys, Res};
use serde_json::json;
use sienna_kit::{client, icons, Align, Cmd, Look, Rect, Sym, TextStyle, Ui};

pub fn on_pc() -> bool {
    std::path::Path::new("/run/sienna-pc").exists()
}

struct Swap {
    pc: bool,
    err: Option<String>,
    going: bool,
}

impl client::App for Swap {
    fn ui(&mut self, ui: &mut Ui) {
        let (b, th) = (ui.bounds(), ui.th);
        ui.cv.rect(b, th.window);
        ui.drag_area(Rect::new(0.0, 0.0, b.w, 40.0));
        let s = ui.cv.scale;
        ui.cv.image(&icons::icon("sienna-winapps", (56.0 * s) as u32), Rect::new(24.0, 50.0, 56.0, 56.0), 0.0, 1.0);
        let (t, d) = match (&self.err, self.pc) {
            (Some(e), _) => ("That didn't work", e.clone()),
            (None, true) => ("Restart this PC into Windows?", "Save your work first. To come back, use \u{201c}Swap to Sienna.bat\u{201d} in Windows.".into()),
            (None, false) => ("Windows is right behind this window", "Sienna is running in a window on Windows at the moment. Press Ctrl+Alt+F to leave full screen.".to_string()),
        };
        ui.label(Rect::new(98.0, 50.0, b.w - 120.0, 24.0), t, &TextStyle::new(15.0, th.text).semibold(), Align::Left);
        ui.cv.paragraph(Rect::new(98.0, 77.0, b.w - 122.0, 60.0), &d, &TextStyle::new(12.5, th.text2), Align::Left);
        let y = b.h - 44.0;
        if self.pc && self.err.is_none() {
            if ui.button_look(Rect::new(b.w - 132.0, y, 110.0, 28.0), "Restart", Look::Primary, !self.going) || ui.key_sym(Sym::Enter) && !self.going {
                self.going = true;
                match sys::helper(json!({"op": "windows"}), |_| {}) {
                    Ok(()) => {}
                    Err(e) => (self.err, self.going) = (Some(e), false),
                }
            }
            if ui.button(Rect::new(b.w - 234.0, y, 92.0, 28.0), "Cancel") || ui.key_sym(Sym::Escape) {
                ui.cmd(Cmd::Close);
            }
        } else if ui.primary(Rect::new(b.w - 114.0, y, 92.0, 28.0), "OK") || ui.key_sym(Sym::Enter) || ui.key_sym(Sym::Escape) {
            ui.cmd(Cmd::Close);
        }
    }
}

pub fn run(args: Vec<String>) -> Res {
    // The desktop asks in its own way first, and then calls these.
    let op = match args.first().map(|a| a.as_str()) {
        Some("--now") => Some("windows"),
        Some("--again") => Some("again"),
        _ => None,
    };
    if let Some(op) = op {
        if let Err(e) = sys::helper(json!({"op": op}), |_| {}) {
            sys::notify("Can't restart", &e, "sienna-settings");
            return Err(e.into());
        }
        return Ok(());
    }
    let mut o = client::WindowOptions::new("sienna-swap", "Swap to Windows", 440, 190);
    o.min = (440, 190);
    o.lights = (18, 18);
    client::run(o, |_| Swap { pc: on_pc(), err: None, going: false })
}
