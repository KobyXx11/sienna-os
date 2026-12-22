//! Calculator.

use crate::Res;
use sienna_kit::{calc, client, Align, Cmd, Color, Menu, MenuItem as M, Rect, Sym, TextStyle, Ui};

struct Calc {
    expr: String,
    shown: String,
    done: bool,
    history: Vec<(String, String)>,
    show_history: bool,
    bad: bool,
}

const KEYS: [[&str; 4]; 5] = [["AC", "±", "%", "÷"], ["7", "8", "9", "×"], ["4", "5", "6", "−"], ["1", "2", "3", "+"], ["0", ".", "⌫", "="]];

impl Calc {
    fn press(&mut self, k: &str) {
        self.bad = false;
        match k {
            "AC" => {
                self.expr.clear();
                self.shown.clear();
                self.done = false;
            }
            "⌫" => {
                if self.done {
                    self.expr.clear();
                    self.done = false;
                }
                self.expr.pop();
            }
            "=" => {
                if self.expr.is_empty() || self.done {
                    return;
                }
                match calc::eval(&self.expr) {
                    Some(v) => {
                        let r = calc::format(v);
                        self.history.insert(0, (self.expr.clone(), r.clone()));
                        self.history.truncate(50);
                        self.shown = self.expr.clone() + " =";
                        self.expr = r.replace(',', "");
                        self.done = true;
                    }
                    None => self.bad = true,
                }
            }
            "±" => {
                // Flips the sign of the last number typed.
                let i = self.expr.rfind(|c: char| !(c.is_ascii_digit() || c == '.')).map_or(0, |i| i + self.expr[i..].chars().next().unwrap().len_utf8());
                if self.expr[..i].ends_with('-') && (i == 1 || self.expr[..i - 1].ends_with(['+', '×', '÷', '−', '('])) {
                    self.expr.remove(i - 1);
                } else {
                    self.expr.insert(i, '-');
                }
            }
            op if "÷×−+".contains(op) => {
                while self.expr.ends_with(['÷', '×', '−', '+', '.']) {
                    self.expr.pop();
                }
                if !self.expr.is_empty() || op == "−" {
                    self.expr += op;
                }
                self.done = false;
            }
            "%" => {
                self.expr += "%";
                self.done = false;
            }
            d => {
                if self.done {
                    self.expr.clear();
                    self.shown.clear();
                    self.done = false;
                }
                if d == "." {
                    let last = self.expr.rsplit(|c: char| !(c.is_ascii_digit() || c == '.')).next().unwrap_or("");
                    if last.contains('.') {
                        return;
                    }
                    if last.is_empty() {
                        self.expr.push('0');
                    }
                }
                self.expr += d;
            }
        }
    }
}

impl client::App for Calc {
    fn menus(&self) -> Vec<Menu> {
        vec![
            Menu::new("Edit", vec![M::key("copy", "Copy Result", "Ctrl+C"), M::key("paste", "Paste", "Ctrl+V")]),
            Menu::new("View", vec![M::key("history", "Show History", "Ctrl+H").check(self.show_history)]),
        ]
    }
    fn ui(&mut self, ui: &mut Ui) {
        for a in ui.take_menu() {
            match a.as_str() {
                "copy" => ui.cmd(Cmd::Copy(self.expr.clone())),
                "paste" => ui.cmd(Cmd::Paste),
                "history" => self.show_history = !self.show_history,
                _ => {}
            }
        }
        if let Some(p) = ui.inp.paste.take() {
            self.expr += &p.trim().replace(',', "").chars().filter(|c| c.is_ascii_digit() || "+-*/().%^".contains(*c)).collect::<String>().replace('*', "×").replace('/', "÷");
        }
        for k in std::mem::take(&mut ui.inp.keys) {
            match k.sym {
                Sym::Enter => self.press("="),
                Sym::Escape => self.press("AC"),
                Sym::Backspace => self.press("⌫"),
                Sym::Char(c) if !k.mods.ctrl => match c {
                    '0'..='9' => self.press(&c.to_string()),
                    '.' | ',' => self.press("."),
                    '+' => self.press("+"),
                    '-' => self.press("−"),
                    '*' | 'x' => self.press("×"),
                    '/' => self.press("÷"),
                    '%' => self.press("%"),
                    '=' => self.press("="),
                    '(' | ')' | '^' => {
                        self.done = false;
                        self.expr.push(c)
                    }
                    _ => {}
                },
                _ => {}
            }
        }
        let b = ui.bounds();
        // Dark in both modes, like a real pocket calculator.
        ui.cv.rect(b, Color::hex(0x1d1d20));
        let mut a = b.inset_xy(12.0, 0.0);
        a.cut_bottom(12.0);
        let top = a.cut_top((b.h * 0.27).max(110.0));
        if ui.icon_button(Rect::new(b.w - 38.0, 7.0, 28.0, 26.0), "") {
            self.show_history = !self.show_history;
        }
        ui.cv.symbol("clock", Rect::new(b.w - 32.0, 12.0, 16.0, 16.0), Color::white(if self.show_history { 0.95 } else { 0.5 }), 1.1);
        let shown = pretty(&self.expr);
        let size = (52.0 * (top.w / (sienna_kit::text::width(&shown, &TextStyle::new(52.0, Color::WHITE).weight(300)) + 14.0)).min(1.0)).max(20.0);
        ui.label(Rect::new(top.x, top.bottom() - 100.0, top.w - 6.0, 24.0), &pretty(&self.shown), &TextStyle::new(16.0, Color::white(0.45)), Align::Right);
        ui.label(
            Rect::new(top.x, top.bottom() - 74.0, top.w - 6.0, 66.0),
            if self.bad { "That doesn't add up" } else if shown.is_empty() { "0" } else { &shown },
            &TextStyle::new(if self.bad { 22.0 } else { size }, Color::WHITE).weight(300).tabular(),
            Align::Right,
        );
        if self.show_history {
            ui.scroll(a, "hist", self.history.len() as f32 * 54.0, |ui, v| {
                for (i, (e, r)) in self.history.iter().enumerate() {
                    let c = Rect::new(0.0, i as f32 * 54.0, v.w - 6.0, 54.0);
                    if ui.interact(sienna_kit::ui::hash_id(("h", i)), c).clicked {
                        self.expr = r.replace(',', "");
                        self.done = true;
                    }
                    ui.label(Rect::new(c.x, c.y + 5.0, c.w, 18.0), &pretty(e), &TextStyle::new(13.0, Color::white(0.45)), Align::Right);
                    ui.label(Rect::new(c.x, c.y + 22.0, c.w, 26.0), r, &TextStyle::new(20.0, Color::WHITE), Align::Right);
                }
                if self.history.is_empty() {
                    ui.label(Rect::new(0.0, 40.0, v.w, 24.0), "No history yet", &TextStyle::new(14.0, Color::white(0.4)), Align::Center);
                }
            });
        } else {
            let gap = 9.0;
            let (cw, ch) = ((a.w - gap * 3.0) / 4.0, (a.h - gap * 4.0) / 5.0);
            for (r, row) in KEYS.iter().enumerate() {
                for (c, k) in row.iter().enumerate() {
                    let q = Rect::new(a.x + c as f32 * (cw + gap), a.y + r as f32 * (ch + gap), cw, ch);
                    let resp = ui.interact(sienna_kit::ui::hash_id(("k", k)), q);
                    let base = if c == 3 { 0xff9f0a } else if r == 0 { 0x5c5c61 } else { 0x37373b };
                    let mut col = Color::hex(base);
                    if resp.held && resp.hovered {
                        col = col.mix(Color::WHITE, 0.32);
                    } else if resp.hovered {
                        col = col.mix(Color::WHITE, 0.07);
                    }
                    ui.cv.fill(q, ch.min(cw) / 2.0, col);
                    let k = if *k == "AC" && !self.expr.is_empty() && !self.done { "AC" } else { k };
                    if k == "⌫" {
                        ui.cv.symbol("arrow-left", q.centered(24.0, 24.0), Color::WHITE, 1.0);
                    } else {
                        ui.label(q, k, &TextStyle::new(if c == 3 { 29.0 } else { 24.0 }, Color::WHITE).weight(if c == 3 { 400 } else { 450 }), Align::Center);
                    }
                    if resp.clicked {
                        self.press(k);
                    }
                }
            }
        }
        ui.drag_area(Rect::new(0.0, 0.0, b.w, 40.0));
    }
}

/// Adds commas between thousands in each number.
fn pretty(s: &str) -> String {
    let mut out = String::new();
    let mut num = String::new();
    let flush = |num: &mut String, out: &mut String| {
        if num.is_empty() {
            return;
        }
        let (i, f) = num.split_once('.').map_or((num.as_str(), None), |(a, b)| (a, Some(b)));
        for (k, c) in i.chars().enumerate() {
            if k > 0 && (i.len() - k) % 3 == 0 {
                out.push(',');
            }
            out.push(c);
        }
        if let Some(f) = f {
            out.push('.');
            *out += f;
        }
        num.clear();
    };
    for c in s.chars() {
        if c.is_ascii_digit() || c == '.' {
            num.push(c);
        } else {
            flush(&mut num, &mut out);
            out.push(c);
        }
    }
    flush(&mut num, &mut out);
    out
}

pub fn run() -> Res {
    let mut o = client::WindowOptions::new("sienna-calculator", "Calculator", 260, 420);
    o.min = (230, 360);
    client::run(o, |_| Calc { expr: String::new(), shown: String::new(), done: false, history: vec![], show_history: false, bad: false })
}
