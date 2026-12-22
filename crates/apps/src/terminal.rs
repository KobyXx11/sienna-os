//! Terminal: tabs, 24-bit colour, scrollback, selection and the usual keys.

use crate::Res;
use alacritty_terminal::{
    event::{Event, EventListener, WindowSize},
    event_loop::{EventLoop, EventLoopSender, Msg},
    grid::{Dimensions, Scroll},
    index::{Column, Line, Point, Side},
    selection::{Selection, SelectionType},
    sync::FairMutex,
    term::{cell::Flags, Config, Term, TermMode},
    tty,
    vte::ansi::{Color as TColor, CursorShape, NamedColor},
};
use sienna_kit::{client, text, Align, Cmd, Color, Cursor, Key, Menu, MenuItem as M, Rect, Sym, TextStyle, Ui};
use std::borrow::Cow;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Shared {
    title: Option<String>,
    copy: Option<String>,
    paste: bool,
    exited: bool,
    bell: bool,
}

#[derive(Clone)]
struct Proxy {
    waker: client::Waker,
    shared: Arc<Mutex<Shared>>,
    tx: Arc<Mutex<Option<EventLoopSender>>>,
}

impl EventListener for Proxy {
    fn send_event(&self, e: Event) {
        let mut s = self.shared.lock().unwrap();
        match e {
            Event::Title(t) => s.title = Some(t),
            Event::ResetTitle => s.title = None,
            Event::ClipboardStore(_, t) => s.copy = Some(t),
            Event::ClipboardLoad(..) => s.paste = true,
            Event::PtyWrite(t) => {
                if let Some(tx) = &*self.tx.lock().unwrap() {
                    let _ = tx.send(Msg::Input(Cow::Owned(t.into_bytes())));
                }
            }
            Event::Bell => s.bell = true,
            Event::Exit | Event::ChildExit(_) => s.exited = true,
            _ => {}
        }
        drop(s);
        self.waker.wake();
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Size {
    cols: usize,
    rows: usize,
}
impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

struct Tab {
    term: Arc<FairMutex<Term<Proxy>>>,
    tx: EventLoopSender,
    shared: Arc<Mutex<Shared>>,
    size: Size,
    name: String,
    wheel: f32,
}

struct Terminal {
    tabs: Vec<Tab>,
    cur: usize,
    font: f32,
    waker: client::Waker,
    bell: f64,
    quit: bool,
    title: String,
}

fn metrics(size: f32) -> (f32, f32) {
    let w = text::width("MMMMMMMMMM", &TextStyle::new(size, Color::WHITE).mono()) / 10.0;
    (w, (size * 1.32).round())
}

impl Terminal {
    fn open(&mut self, cmd: Option<Vec<String>>) -> std::io::Result<()> {
        let size = self.tabs.first().map_or(Size { cols: 90, rows: 28 }, |t| t.size);
        let shared = Arc::new(Mutex::new(Shared::default()));
        let tx = Arc::new(Mutex::new(None));
        let proxy = Proxy { waker: self.waker.clone(), shared: shared.clone(), tx: tx.clone() };
        let cfg = Config { scrolling_history: 20_000, ..Default::default() };
        let term = Arc::new(FairMutex::new(Term::new(cfg, &size, proxy.clone())));
        let mut env = std::collections::HashMap::new();
        env.insert("TERM".into(), "xterm-256color".into());
        env.insert("COLORTERM".into(), "truecolor".into());
        let shell = std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/bash".into());
        let (prog, args, name) = match cmd {
            Some(c) => {
                // Keep the window open afterwards, so the output can be read.
                let line = "\"$@\"; r=$?; printf '\\n\\033[2m[finished, code %s. Press Enter to close]\\033[0m' $r; read -r _".to_string();
                let mut a = vec!["-c".to_string(), line, "sh".into()];
                let n = c.first().map(|s| s.rsplit('/').next().unwrap_or(s).to_string()).unwrap_or_default();
                a.extend(c);
                ("/bin/bash".to_string(), a, n)
            }
            None => (shell.clone(), vec!["-l".into()], shell.rsplit('/').next().unwrap_or("shell").to_string()),
        };
        let opts = tty::Options {
            shell: Some(tty::Shell::new(prog, args)),
            working_directory: Some(sienna_kit::files::home()),
            drain_on_exit: true,
            env,
        };
        let (cw, ch) = metrics(self.font);
        let ws = WindowSize { num_lines: size.rows as u16, num_cols: size.cols as u16, cell_width: cw as u16, cell_height: ch as u16 };
        let pty = tty::new(&opts, ws, 0)?;
        let el = EventLoop::new(term.clone(), proxy, pty, true, false)?;
        let sender = el.channel();
        *tx.lock().unwrap() = Some(sender.clone());
        el.spawn();
        self.tabs.push(Tab { term, tx: sender, shared, size, name, wheel: 0.0 });
        self.cur = self.tabs.len() - 1;
        Ok(())
    }
    fn close(&mut self, i: usize) {
        if i < self.tabs.len() {
            let t = self.tabs.remove(i);
            let _ = t.tx.send(Msg::Shutdown);
        }
        if self.cur >= self.tabs.len() {
            self.cur = self.tabs.len().saturating_sub(1);
        }
        self.quit = self.tabs.is_empty();
    }
}

impl Tab {
    fn write(&self, s: impl Into<Vec<u8>>) {
        let _ = self.tx.send(Msg::Input(Cow::Owned(s.into())));
    }
    fn title(&self) -> String {
        self.shared.lock().unwrap().title.clone().filter(|t| !t.is_empty()).unwrap_or_else(|| self.name.clone())
    }
}

/// The bytes a key sends to the program.
fn encode(k: &Key, mode: TermMode) -> Option<Vec<u8>> {
    let app = mode.contains(TermMode::APP_CURSOR);
    let m = 1 + k.mods.shift as u8 + 2 * k.mods.alt as u8 + 4 * k.mods.ctrl as u8;
    let arrow = |c: char| -> Vec<u8> {
        if m > 1 { format!("\x1b[1;{m}{c}").into_bytes() } else if app { format!("\x1bO{c}").into_bytes() } else { format!("\x1b[{c}").into_bytes() }
    };
    let tilde = |n: u8| -> Vec<u8> { if m > 1 { format!("\x1b[{n};{m}~").into_bytes() } else { format!("\x1b[{n}~").into_bytes() } };
    Some(match k.sym {
        Sym::Enter if k.mods.alt => b"\x1b\r".to_vec(),
        Sym::Enter => b"\r".to_vec(),
        Sym::Escape => b"\x1b".to_vec(),
        Sym::Backspace if k.mods.ctrl => b"\x17".to_vec(),
        Sym::Backspace if k.mods.alt => b"\x1b\x7f".to_vec(),
        Sym::Backspace => b"\x7f".to_vec(),
        Sym::Tab if k.mods.shift => b"\x1b[Z".to_vec(),
        Sym::Tab => b"\t".to_vec(),
        Sym::Up => arrow('A'),
        Sym::Down => arrow('B'),
        Sym::Right => arrow('C'),
        Sym::Left => arrow('D'),
        Sym::Home => arrow('H'),
        Sym::End => arrow('F'),
        Sym::Insert => tilde(2),
        Sym::Delete => tilde(3),
        Sym::PageUp => tilde(5),
        Sym::PageDown => tilde(6),
        Sym::F(n @ 1..=4) if m == 1 => format!("\x1bO{}", (b'P' + n - 1) as char).into_bytes(),
        Sym::F(n @ 1..=4) => format!("\x1b[1;{m}{}", (b'P' + n - 1) as char).into_bytes(),
        Sym::F(n) => tilde([15, 17, 18, 19, 20, 21, 23, 24][(n.clamp(5, 12) - 5) as usize]),
        Sym::Char(c) if k.mods.ctrl => {
            let b = match c.to_ascii_lowercase() {
                c @ 'a'..='z' => c as u8 - b'a' + 1,
                ' ' | '2' | '@' => 0,
                '[' | '3' => 27,
                '\\' | '4' => 28,
                ']' | '5' => 29,
                '^' | '6' => 30,
                '_' | '-' | '/' | '7' => 31,
                '8' => 127,
                _ => return None,
            };
            if k.mods.alt { vec![27, b] } else { vec![b] }
        }
        _ => {
            let t = k.text.clone()?;
            if k.mods.alt { [b"\x1b", t.as_bytes()].concat() } else { t.into_bytes() }
        }
    })
}

const ANSI: [u32; 16] = [
    0x2a2c33, 0xff6b67, 0x5fd38a, 0xf4bf5f, 0x6fa8ff, 0xd38aff, 0x5fd0e0, 0xd7dae0, 0x6d727d, 0xff8a85, 0x86e5a5, 0xffd685, 0x96c2ff, 0xe3b0ff,
    0x8ee6f1, 0xffffff,
];
const FG: u32 = 0xe8eaf0;

fn color(c: TColor, fg: bool, bold: bool) -> Color {
    let idx = |i: u8| -> Color {
        match i {
            0..=15 => Color::hex(ANSI[i as usize]),
            16..=231 => {
                let i = i - 16;
                let v = |n: u8| if n == 0 { 0u32 } else { 55 + 40 * n as u32 };
                Color::hex(v(i / 36) << 16 | v(i / 6 % 6) << 8 | v(i % 6))
            }
            _ => {
                let g = 8 + 10 * (i as u32 - 232);
                Color::hex(g << 16 | g << 8 | g)
            }
        }
    };
    match c {
        TColor::Spec(r) => Color::hex((r.r as u32) << 16 | (r.g as u32) << 8 | r.b as u32),
        TColor::Indexed(i) => idx(i),
        TColor::Named(n) => match n {
            NamedColor::Foreground | NamedColor::BrightForeground => Color::hex(FG),
            NamedColor::DimForeground => Color::hex(0x9da1ab),
            NamedColor::Background => Color::CLEAR,
            NamedColor::Cursor => Color::hex(FG),
            n if (n as usize) < 8 && bold && fg => idx(n as u8 + 8),
            n if (n as usize) < 16 => idx(n as u8),
            n => idx(((n as usize) - NamedColor::DimBlack as usize).min(7) as u8).mix(Color::BLACK, 0.3),
        },
    }
}

impl client::App for Terminal {
    fn drops(&self) -> client::Drops {
        client::Drops::Own
    }
    fn raw_keys(&self) -> bool {
        true
    }
    fn frost(&self, w: f32, h: f32) -> Option<Rect> {
        Some(Rect::new(0.0, 0.0, w, h))
    }
    fn menus(&self) -> Vec<Menu> {
        vec![
            Menu::new("Shell", vec![M::key("window", "New Window", "Ctrl+Shift+N"), M::key("tab", "New Tab", "Ctrl+Shift+T"), M::sep(), M::key("close", "Close Tab", "Ctrl+Shift+W")]),
            Menu::new("Edit", vec![M::key("copy", "Copy", "Ctrl+Shift+C"), M::key("paste", "Paste", "Ctrl+Shift+V"), M::new("all", "Select All"), M::sep(), M::key("clear", "Clear", "Ctrl+Shift+K")]),
            Menu::new("View", vec![M::key("bigger", "Bigger Text", "Ctrl++"), M::key("smaller", "Smaller Text", "Ctrl+-"), M::key("normal", "Normal Size", "Ctrl+0")]),
        ]
    }
    fn ui(&mut self, ui: &mut Ui) {
        let mut acts = ui.take_menu();
        // Ctrl+Shift shortcuts, so plain Ctrl keys still reach programs.
        while let Some(k) = ui.key(|k| k.mods.ctrl && (k.mods.shift || matches!(k.sym, Sym::Char('+' | '=' | '-' | '0')) || k.sym == Sym::Tab) && matches!(k.sym, Sym::Char('n' | 'N' | 't' | 'T' | 'w' | 'W' | 'c' | 'C' | 'v' | 'V' | 'k' | 'K' | '+' | '=' | '-' | '0') | Sym::Tab)) {
            acts.push(
                match k.sym {
                    Sym::Tab => "next",
                    Sym::Char(c) => match c.to_ascii_lowercase() {
                        'n' => "window",
                        't' => "tab",
                        'w' => "close",
                        'c' => "copy",
                        'v' => "paste",
                        'k' => "clear",
                        '+' | '=' => "bigger",
                        '-' => "smaller",
                        _ => "normal",
                    },
                    _ => "",
                }
                .into(),
            );
        }
        for a in acts {
            match a.as_str() {
                "window" => {
                    let _ = sienna_kit::apps::spawn_str(&["sienna-apps", "terminal"]);
                }
                "tab" => {
                    let _ = self.open(None);
                }
                "close" => self.close(self.cur),
                "next" => self.cur = (self.cur + 1) % self.tabs.len().max(1),
                "paste" => ui.cmd(Cmd::Paste),
                "bigger" => self.font = (self.font + 1.0).min(32.0),
                "smaller" => self.font = (self.font - 1.0).max(8.0),
                "normal" => self.font = 13.5,
                "copy" | "all" | "clear" => {
                    if let Some(t) = self.tabs.get(self.cur) {
                        let mut term = t.term.lock();
                        match a.as_str() {
                            "copy" => {
                                if let Some(s) = term.selection_to_string().filter(|s| !s.is_empty()) {
                                    ui.cmd(Cmd::Copy(s));
                                }
                            }
                            "all" => {
                                let mut s = Selection::new(SelectionType::Lines, Point::new(term.topmost_line(), Column(0)), Side::Left);
                                s.update(Point::new(term.bottommost_line(), term.last_column()), Side::Right);
                                term.selection = Some(s);
                            }
                            _ => {
                                term.grid_mut().clear_history();
                                drop(term);
                                t.write(b"\x0c".to_vec());
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        for i in (0..self.tabs.len()).rev() {
            if self.tabs[i].shared.lock().unwrap().exited {
                self.close(i);
            }
        }
        if self.quit || self.tabs.is_empty() {
            ui.cmd(Cmd::Close);
            return;
        }

        let b = ui.bounds();
        ui.cv.rect(b, Color::rgba(0.075, 0.08, 0.10, 0.88));
        let many = self.tabs.len() > 1;
        let head = Rect::new(0.0, 0.0, b.w, if many { 68.0 } else { 38.0 });
        ui.cv.rect(head, Color::white(0.05));
        let title = self.tabs[self.cur].title();
        if title != self.title {
            self.title = title.clone();
            ui.cmd(Cmd::Title(title.clone()));
        }
        let fg = Color::white(if ui.inp.active { 0.82 } else { 0.42 });
        ui.label(Rect::new(90.0, 0.0, b.w - 180.0, 38.0), &title, &TextStyle::new(13.0, fg).semibold(), Align::Center);
        let plus = Rect::new(b.w - 38.0, 6.0, 28.0, 26.0);
        let hover = ui.hovering(plus);
        if hover {
            ui.cv.fill(plus, 6.0, Color::white(0.10));
        }
        ui.cv.symbol("plus", plus.centered(16.0, 16.0), fg, 1.1);
        if ui.interact(sienna_kit::ui::hash_id("plus"), plus).clicked {
            let _ = self.open(None);
        }
        if many {
            let mut close = None;
            for (i, r) in Rect::new(8.0, 38.0, b.w - 16.0, 26.0).cols(self.tabs.len(), 4.0).into_iter().enumerate() {
                let on = i == self.cur;
                let over = ui.hovering(r);
                ui.cv.fill(r, 6.0, Color::white(if on { 0.16 } else if over { 0.08 } else { 0.03 }));
                let x = Rect::new(r.x + 5.0, r.y + 5.0, 16.0, 16.0);
                if over {
                    ui.cv.symbol("xmark", x.inset(3.0), Color::white(0.7), 1.6);
                    if ui.interact(sienna_kit::ui::hash_id(("x", i)), x).clicked {
                        close = Some(i);
                    }
                }
                ui.label(r.inset_xy(24.0, 0.0), &self.tabs[i].title(), &TextStyle::new(12.0, Color::white(if on { 0.9 } else { 0.55 })), Align::Center);
                if ui.interact(sienna_kit::ui::hash_id(("tab", i)), r).pressed {
                    self.cur = i;
                }
            }
            if let Some(i) = close {
                self.close(i);
                ui.repaint();
                return;
            }
        }
        ui.drag_area(Rect::new(0.0, 0.0, b.w, 38.0));

        let (cw, ch) = metrics(self.font);
        let area = Rect::new(10.0, head.h + 6.0, b.w - 16.0, b.h - head.h - 10.0);
        let size = Size { cols: ((area.w / cw) as usize).max(2), rows: ((area.h / ch) as usize).max(1) };
        let t = &mut self.tabs[self.cur];
        if t.size != size {
            t.size = size;
            t.term.lock().resize(size);
            let _ = t.tx.send(Msg::Resize(WindowSize { num_lines: size.rows as u16, num_cols: size.cols as u16, cell_width: cw as u16, cell_height: ch as u16 }));
        }
        {
            let mut s = t.shared.lock().unwrap();
            if let Some(c) = s.copy.take() {
                ui.cmd(Cmd::Copy(c));
            }
            if std::mem::take(&mut s.bell) {
                self.bell = ui.inp.time;
            }
        }
        let mode = *t.term.lock().mode();

        // Files dropped here become their names, ready to use in a command.
        let names: Vec<String> = std::mem::take(&mut ui.inp.dropped).iter().map(|f| quoted(f)).collect();
        if !names.is_empty() {
            ui.inp.paste = Some(names.join(" ") + " ");
        }
        // Keyboard and paste
        if let Some(p) = ui.inp.paste.take() {
            let p = p.replace("\r\n", "\r").replace('\n', "\r");
            t.term.lock().scroll_display(Scroll::Bottom);
            if mode.contains(TermMode::BRACKETED_PASTE) {
                t.write(format!("\x1b[200~{}\x1b[201~", p.replace('\x1b', "")));
            } else {
                t.write(p);
            }
        }
        for k in std::mem::take(&mut ui.inp.keys) {
            if k.mods.shift && matches!(k.sym, Sym::PageUp | Sym::PageDown) {
                t.term.lock().scroll_display(if k.sym == Sym::PageUp { Scroll::PageUp } else { Scroll::PageDown });
                continue;
            }
            if let Some(v) = encode(&k, mode) {
                let mut term = t.term.lock();
                term.selection = None;
                term.scroll_display(Scroll::Bottom);
                drop(term);
                t.write(v);
            }
        }

        // Mouse: selecting, scrolling, and passing clicks to programs that ask.
        let id = sienna_kit::ui::hash_id("grid");
        let resp = ui.interact(id, area);
        if resp.hovered {
            ui.mem.cursor = Cursor::Text;
        }
        let (mx, my) = ui.mouse();
        let col = (((mx - area.x) / cw).max(0.0) as usize).min(size.cols - 1);
        let row = (((my - area.y) / ch).max(0.0) as usize).min(size.rows - 1);
        let side = if ((mx - area.x) / cw).fract() < 0.5 { Side::Left } else { Side::Right };
        let wants = mode.intersects(TermMode::MOUSE_MODE) && !ui.inp.mods.shift;
        let report = |t: &Tab, b: u8, down: bool| {
            if mode.contains(TermMode::SGR_MOUSE) {
                t.write(format!("\x1b[<{b};{};{}{}", col + 1, row + 1, if down { 'M' } else { 'm' }));
            } else if down {
                t.write(vec![27, b'[', b'M', 32 + b, (33 + col).min(255) as u8, (33 + row).min(255) as u8]);
            }
        };
        if wants && resp.hovered {
            for (i, code) in [(0, 0u8), (1, 2), (2, 1)] {
                if ui.inp.pressed[i] {
                    report(t, code, true);
                }
                if ui.inp.released[i] {
                    report(t, code, false);
                }
            }
        } else {
            let mut term = t.term.lock();
            let off = term.grid().display_offset() as i32;
            let p = Point::new(Line(row as i32 - off), Column(col));
            if resp.pressed {
                let ty = match ui.inp.clicks {
                    2 => SelectionType::Semantic,
                    n if n >= 3 => SelectionType::Lines,
                    _ => SelectionType::Simple,
                };
                term.selection = Some(Selection::new(ty, p, side));
            } else if resp.held {
                if let Some(s) = &mut term.selection {
                    s.update(p, side);
                }
                if my < area.y {
                    term.scroll_display(Scroll::Delta(1));
                    ui.mem.repaint(0.04);
                } else if my > area.bottom() {
                    term.scroll_display(Scroll::Delta(-1));
                    ui.mem.repaint(0.04);
                }
            }
            if resp.right {
                let has = term.selection_to_string().is_some_and(|s| !s.is_empty());
                drop(term);
                ui.context_menu(id, vec![M::new("copy", "Copy").enable(has), M::new("paste", "Paste"), M::sep(), M::new("tab", "New Tab"), M::new("clear", "Clear")]);
            }
        }
        if let Some(c) = ui.menu_choice(id) {
            ui.inp.menu.push(c);
        }
        if ui.inp.pressed[2] && resp.hovered && !wants {
            ui.cmd(Cmd::Paste);
        }
        if ui.hovering(area) && ui.inp.scroll.1 != 0.0 {
            t.wheel -= ui.inp.scroll.1 / ch;
            let n = t.wheel.trunc() as i32;
            t.wheel -= n as f32;
            if n != 0 {
                if wants {
                    for _ in 0..n.abs() {
                        report(t, if n > 0 { 64 } else { 65 }, true);
                    }
                } else if mode.contains(TermMode::ALT_SCREEN) {
                    let k = if n > 0 { "\x1bOA" } else { "\x1bOB" };
                    t.write(k.repeat(n.unsigned_abs() as usize));
                } else {
                    t.term.lock().scroll_display(Scroll::Delta(n));
                }
            }
        }

        // Drawing: backgrounds first, then runs of text in the same style.
        struct Cell {
            col: usize,
            c: char,
            zero: String,
            fg: Color,
            bg: Color,
            flags: Flags,
        }
        let mut rows: Vec<Vec<Cell>> = (0..size.rows).map(|_| Vec::with_capacity(size.cols)).collect();
        let (cursor, shape, offset, hist);
        {
            let term = t.term.lock();
            let rc = term.renderable_content();
            offset = rc.display_offset;
            hist = term.grid().history_size();
            cursor = rc.cursor.point;
            shape = rc.cursor.shape;
            let sel = rc.selection;
            for i in rc.display_iter {
                let r = i.point.line.0 + offset as i32;
                if r < 0 || r as usize >= size.rows {
                    continue;
                }
                let f = i.cell.flags;
                let (mut fg, mut bg) = (color(i.cell.fg, true, f.contains(Flags::BOLD)), color(i.cell.bg, false, false));
                if f.contains(Flags::INVERSE) {
                    let b2 = if bg.a == 0.0 { Color::hex(0x15171c) } else { bg };
                    bg = fg;
                    fg = b2;
                }
                if f.contains(Flags::DIM) {
                    fg = fg.fade(0.6);
                }
                if sel.as_ref().is_some_and(|s| s.contains(i.point)) {
                    bg = Color::rgba(0.25, 0.47, 0.85, 0.55);
                }
                let z = i.cell.zerowidth().map(|z| z.iter().collect()).unwrap_or_default();
                rows[r as usize].push(Cell { col: i.point.column.0, c: i.cell.c, zero: z, fg, bg, flags: f });
            }
        }
        let snap = |v: f32| v.round();
        let active = ui.inp.active;
        ui.clip(area.inset_xy(-2.0, -1.0), |ui| {
            for (r, cells) in rows.iter().enumerate() {
                let y = area.y + r as f32 * ch;
                let mut i = 0;
                while i < cells.len() {
                    let bg = cells[i].bg;
                    let s = i;
                    while i < cells.len() && cells[i].bg == bg {
                        i += 1;
                    }
                    if bg.a > 0.0 {
                        let (x0, x1) = (snap(area.x + cells[s].col as f32 * cw), snap(area.x + (cells[i - 1].col + 1) as f32 * cw));
                        ui.cv.rect(Rect::new(x0, y, x1 - x0, ch), bg);
                    }
                }
                let mut i = 0;
                while i < cells.len() {
                    let c = &cells[i];
                    if c.c == ' ' && !c.flags.intersects(Flags::ALL_UNDERLINES | Flags::STRIKEOUT) || c.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::HIDDEN) {
                        i += 1;
                        continue;
                    }
                    let key = |c: &Cell| (c.fg.pack(), c.flags & (Flags::BOLD | Flags::ITALIC | Flags::ALL_UNDERLINES | Flags::STRIKEOUT | Flags::WIDE_CHAR));
                    let k = key(c);
                    let start = i;
                    let mut s = String::new();
                    // Unusual characters may come from another font with its own
                    // width, so those are placed one at a time.
                    let plain = |c: &Cell| c.c.is_ascii() || ('\u{2500}'..='\u{259f}').contains(&c.c) || ('\u{a0}'..='\u{24f}').contains(&c.c);
                    if plain(c) && !c.flags.contains(Flags::WIDE_CHAR) {
                        while i < cells.len() && key(&cells[i]) == k && plain(&cells[i]) {
                            s.push(if cells[i].c == '\t' { ' ' } else { cells[i].c });
                            s += &cells[i].zero;
                            i += 1;
                        }
                    } else {
                        s.push(c.c);
                        s += &c.zero;
                        i += 1;
                    }
                    let mut st = TextStyle::new(self.font, c.fg).mono();
                    if c.flags.contains(Flags::BOLD) {
                        st = st.bold();
                    }
                    if c.flags.contains(Flags::ITALIC) {
                        st = st.italic();
                    }
                    let x = area.x + c.col as f32 * cw;
                    let l = text::line(s.trim_end(), &st, None, 1.0);
                    let base = y + ch / 2.0 + self.font * 0.35;
                    ui.cv.layout(&l, x, base - l.first_baseline, c.fg);
                    let w = (i - start) as f32 * cw;
                    if c.flags.intersects(Flags::ALL_UNDERLINES) {
                        ui.cv.rect(Rect::new(x, snap(base + 2.0), w, 1.0), c.fg);
                    }
                    if c.flags.contains(Flags::STRIKEOUT) {
                        ui.cv.rect(Rect::new(x, snap(base - self.font * 0.28), w, 1.0), c.fg);
                    }
                }
            }
            // Cursor
            let r = cursor.line.0 + offset as i32;
            if r >= 0 && (r as usize) < size.rows && shape != CursorShape::Hidden {
                let (x, y) = (area.x + cursor.column.0 as f32 * cw, area.y + r as f32 * ch);
                let c = Color::hex(0xff9f5a);
                match shape {
                    _ if !active => ui.cv.stroke(Rect::new(x, y, cw, ch), 1.5, 1.0, c),
                    CursorShape::Beam => ui.cv.rect(Rect::new(x, y, 2.0, ch), c),
                    CursorShape::Underline => ui.cv.rect(Rect::new(x, y + ch - 2.0, cw, 2.0), c),
                    _ => {
                        ui.cv.fill(Rect::new(x, y, cw, ch), 1.5, c);
                        if let Some(k) = rows[r as usize].iter().find(|k| k.col == cursor.column.0 && k.c != ' ') {
                            let st = TextStyle::new(self.font, Color::hex(0x15171c)).mono();
                            let l = text::line(&k.c.to_string(), &st, None, 1.0);
                            ui.cv.layout(&l, x, y + ch / 2.0 + self.font * 0.35 - l.first_baseline, st.color);
                        }
                    }
                }
            }
        });
        if offset > 0 && hist > 0 {
            let total = (hist + size.rows) as f32;
            let h = (area.h * size.rows as f32 / total).max(26.0);
            let y = area.y + (area.h - h) * (1.0 - offset as f32 / hist as f32);
            ui.cv.fill(Rect::new(b.w - 9.0, y, 6.0, h), 3.0, Color::white(0.40));
        }
        let ago = ui.inp.time - self.bell;
        if self.bell > 0.0 && ago < 0.18 {
            ui.cv.rect(b, Color::white(0.10 * (1.0 - ago as f32 / 0.18)));
            ui.repaint();
        }
    }
}

pub fn run(args: Vec<String>) -> Res {
    let cmd = args.iter().position(|a| a == "-e").map(|i| args[i + 1..].to_vec()).filter(|c| !c.is_empty());
    // "--as ID NAME" makes a program that runs in a terminal look like its own app.
    let (id, name) = match args.iter().position(|a| a == "--as").and_then(|i| args.get(i + 1..i + 3)) {
        Some([a, b]) => (a.as_str(), b.as_str()),
        _ => ("sienna-terminal", "Terminal"),
    };
    let mut o = client::WindowOptions::new(id, name, if id == "claude" { 900 } else { 760 }, if id == "claude" { 620 } else { 500 });
    o.min = (320, 180);
    o.lights = (20, 19);
    let mut err = None;
    let r = client::run(o, |waker| {
        let mut t = Terminal { tabs: vec![], cur: 0, font: 13.5, waker, bell: 0.0, quit: false, title: String::new() };
        if let Err(e) = t.open(cmd) {
            err = Some(e);
        }
        t
    });
    if let Some(e) = err {
        return Err(e.into());
    }
    r
}

/// A file name the way a shell needs it.
fn quoted(f: &str) -> String {
    if f.chars().all(|c| c.is_alphanumeric() || "/._-+,@".contains(c)) {
        return f.into();
    }
    format!("'{}'", f.replace('\'', "'\\''"))
}
