//! Things several apps need: running commands, the helper service, dialogs.

use sienna_kit::{Align, Color, Look, Rect, Sym, TextStyle, Ui};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};

pub fn notify(title: &str, body: &str, icon: &str) {
    notify_app(title, body, icon, "");
}

/// A click on this one opens `app`, or a page of it: "sienna-settings:update".
pub fn notify_app(title: &str, body: &str, icon: &str, app: &str) {
    let more = if app.is_empty() { "{}".into() } else { format!("{{'desktop-entry': <'{app}'>}}") };
    let _ = Command::new("gdbus")
        .args(["call", "--session", "--dest", "org.freedesktop.Notifications", "--object-path", "/org/freedesktop/Notifications", "--method", "org.freedesktop.Notifications.Notify"])
        .args(["Sienna", "0", icon, title, body, "[]", &more, "-1"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Output of a command, or None if it failed.
pub fn output(cmd: &str, args: &[&str]) -> Option<String> {
    let o = Command::new(cmd).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).into_owned())
}

pub fn read(p: &str) -> Option<String> {
    std::fs::read_to_string(p).ok().map(|s| s.trim().to_string())
}

pub const HELPER: &str = "/run/sienna-helper.sock";

/// Asks the root helper to do something. Each line it says goes to `line`;
/// the result is Err with the last message if it failed.
pub fn helper(req: serde_json::Value, mut line: impl FnMut(&str)) -> Result<(), String> {
    let mut s = UnixStream::connect(HELPER).map_err(|_| "Sienna's system helper isn't running.".to_string())?;
    writeln!(s, "{req}").map_err(|e| e.to_string())?;
    let mut last = String::new();
    for l in BufReader::new(s).lines() {
        let l = l.map_err(|e| e.to_string())?;
        if l == "@ok" {
            return Ok(());
        }
        if let Some(e) = l.strip_prefix("@error ") {
            return Err(if e.is_empty() { last } else { e.to_string() });
        }
        if !l.trim().is_empty() {
            last = l.clone();
        }
        line(&l);
    }
    Err("The system helper stopped before finishing.".into())
}

/// A question in the middle of the window. Returns the button chosen.
pub fn ask(ui: &mut Ui, title: &str, body: &str, yes: &str, danger: bool) -> Option<bool> {
    let b = ui.bounds();
    let th = ui.th;
    ui.cv.rect(b, Color::black(if th.dark { 0.42 } else { 0.22 }));
    let w = 380.0f32.min(b.w - 30.0);
    let st = TextStyle::new(12.5, th.text2);
    let h = sienna_kit::text::wrapped(body, &st, w - 44.0, Align::Left, 1.0).height;
    let r = b.centered(w, 112.0 + h);
    sheet(ui, r);
    ui.cv.text(Rect::new(r.x + 22.0, r.y + 18.0, r.w - 44.0, 22.0), title, &TextStyle::new(14.5, th.text).semibold(), Align::Left);
    ui.cv.paragraph(Rect::new(r.x + 22.0, r.y + 44.0, r.w - 44.0, h), body, &st, Align::Left);
    let y = r.bottom() - 42.0;
    let mut out = None;
    if ui.button_look(Rect::new(r.right() - 130.0, y, 110.0, 27.0), yes, if danger { Look::Danger } else { Look::Primary }, true) || ui.key_sym(Sym::Enter) {
        out = Some(true);
    }
    if ui.button(Rect::new(r.right() - 230.0, y, 90.0, 27.0), "Cancel") || ui.key_sym(Sym::Escape) {
        out = Some(false);
    }
    out
}

/// Raised box for dialogs inside a window.
pub fn sheet(ui: &mut Ui, r: Rect) {
    let th = ui.th;
    ui.cv.shadow(r.offset(0.0, 8.0), 13.0, 40.0, Color::black(0.42));
    ui.cv.fill(r, 13.0, if th.dark { Color::hex(0x2f2f33) } else { Color::hex(0xf4f4f6) });
    ui.cv.stroke(r, 13.0, 0.8, if th.dark { Color::white(0.14) } else { Color::black(0.10) });
}

/// Title and toolbar background for the top of a window.
pub fn toolbar(ui: &mut Ui, r: Rect) {
    let th = ui.th;
    ui.cv.rect(r, th.toolbar);
    ui.hline(r.x, r.bottom() - ui.cv.hairline(), r.w);
}

pub fn sidebar_row(ui: &mut Ui, r: Rect, icon: &str, label: &str, on: bool) -> bool {
    let th = ui.th;
    let resp = ui.interact(sienna_kit::ui::hash_id(("side", label, r.y as i32)), r);
    if on {
        ui.cv.fill(r, 6.0, if ui.inp.active { th.accent } else { th.select_dim });
    } else if resp.hovered {
        ui.cv.fill(r, 6.0, th.hover);
    }
    let lit = on && ui.inp.active;
    let (c, ic) = if lit { (Color::WHITE, Color::WHITE) } else { (th.text, th.accent) };
    let mut x = r.x + 9.0;
    if !icon.is_empty() {
        ui.cv.symbol(icon, Rect::new(x, r.cy() - 8.0, 16.0, 16.0), ic, 1.1);
        x += 24.0;
    }
    ui.cv.text(Rect::new(x, r.y, r.right() - x - 6.0, r.h), label, &TextStyle::new(13.0, c), Align::Left);
    resp.pressed
}

pub fn sidebar_head(ui: &mut Ui, r: Rect, label: &str) {
    let c = ui.th.text2;
    ui.cv.text(r.inset_xy(9.0, 0.0), label, &TextStyle::new(11.0, c).semibold(), Align::Left);
}
