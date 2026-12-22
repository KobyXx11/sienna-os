//! System Settings.

use crate::update::{self, News};
use crate::{sys, Res};
use serde_json::json;
use sienna_kit::{client, files, icons, theme::ACCENTS, wallpaper, Align, Color, Image, Look, Rect, Settings, TextStyle, Ui};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver, Sender};

const PANES: &[(&str, &str, &str, u32)] = &[
    ("appearance", "Appearance", "contrast", 0x3a3a3c),
    ("wallpaper", "Wallpaper", "photo", 0x30b0c7),
    ("dock", "Dock & Menu Bar", "dock", 0x5856d6),
    ("display", "Displays", "desktop", 0x007aff),
    ("sound", "Sound", "speaker", 0xff2d55),
    ("network", "Network", "globe", 0x007aff),
    ("bluetooth", "Bluetooth", "bluetooth", 0x007aff),
    ("keyboard", "Keyboard", "keyboard", 0x8e8e93),
    ("mouse", "Mouse", "mouse", 0x8e8e93),
    ("users", "Users", "person", 0x34c759),
    ("date", "Date & Time", "clock", 0xff9500),
    ("storage", "Storage", "drive", 0x8e8e93),
    ("update", "Software Update", "restart", 0x636366),
    ("about", "About", "info", 0xb5532f),
];
const SIDE: f32 = 222.0;

const LAYOUTS: &[(&str, &str)] = &[
    ("us", "English (US)"), ("gb", "English (UK)"), ("de", "German"), ("fr", "French"), ("es", "Spanish"), ("it", "Italian"), ("pt", "Portuguese"),
    ("br", "Portuguese (Brazil)"), ("nl", "Dutch"), ("se", "Swedish"), ("no", "Norwegian"), ("dk", "Danish"), ("fi", "Finnish"), ("pl", "Polish"),
    ("cz", "Czech"), ("sk", "Slovak"), ("hu", "Hungarian"), ("ro", "Romanian"), ("bg", "Bulgarian"), ("gr", "Greek"), ("tr", "Turkish"), ("ru", "Russian"),
    ("ua", "Ukrainian"), ("rs", "Serbian"), ("hr", "Croatian"), ("lt", "Lithuanian"), ("lv", "Latvian"), ("ee", "Estonian"), ("ch", "Swiss"), ("jp", "Japanese"),
];

enum Msg {
    Wall(String, Image),
    Net(Vec<(String, String)>),
    Line(String),
    Updates(Result<Vec<String>, String>),
    News(Result<News, String>),
    Done(&'static str, Result<(), String>),
    Sizes(Vec<(String, u64, u32)>),
    Sound([Ends; 2]),
}

/// Speakers or microphones: the one in use, and each one's name and id.
#[derive(Clone, Default)]
struct Ends {
    now: String,
    all: Vec<(String, String)>,
}

fn sound_ends() -> [Ends; 2] {
    [("sinks", "get-default-sink"), ("sources", "get-default-source")].map(|(kind, now)| {
        let j: serde_json::Value = sys::output("pactl", &["-f", "json", "list", kind]).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        let all = j.as_array().into_iter().flatten().filter_map(|d| Some((d["description"].as_str()?.to_string(), d["name"].as_str()?.to_string())));
        // What's being played also shows up as something to record from.
        let all = all.filter(|(_, n)| !n.ends_with(".monitor")).collect();
        Ends { now: sys::output("pactl", &[now]).unwrap_or_default().trim().to_string(), all }
    })
}

struct Set {
    air: crate::wireless::Wireless,
    pane: usize,
    s: Settings,
    seen: Option<std::time::SystemTime>,
    q: String,
    walls: HashMap<String, Rc<Image>>,
    asked: bool,
    net: Option<Vec<(String, String)>>,
    updates: Option<Result<Vec<String>, String>>,
    /// A newer Sienna, if there is one, and the file it was opened from.
    news: Option<Result<News, String>>,
    news_file: Option<String>,
    /// The version that was just installed and waits for the desktop to reopen.
    fresh: Option<String>,
    ask_back: bool,
    log: Vec<String>,
    busy: Option<&'static str>,
    note: Option<(bool, String)>,
    pw: [String; 3],
    has_pw: bool,
    sizes: Option<Vec<(String, u64, u32)>>,
    ends: Option<[Ends; 2]>,
    ends_at: f64,
    zones: Vec<String>,
    zone: String,
    zq: String,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    waker: client::Waker,
    changing: bool,
}

/// Lays out rows inside a rounded card.
struct Card {
    r: Rect,
    y: f32,
    n: usize,
}
impl Card {
    fn new(ui: &mut Ui, x: f32, y: &mut f32, w: f32, rows: &[f32]) -> Self {
        let h: f32 = rows.iter().sum();
        let r = Rect::new(x, *y, w, h);
        ui.group(r);
        *y += h + 18.0;
        Self { r, y: r.y, n: 0 }
    }
    fn row(&mut self, ui: &mut Ui, h: f32, label: &str, sub: &str) -> Rect {
        let r = Rect::new(self.r.x, self.y, self.r.w, h);
        if self.n > 0 {
            ui.hline(r.x + 14.0, r.y, r.w - 14.0);
        }
        self.n += 1;
        self.y += h;
        let th = ui.th;
        if sub.is_empty() {
            ui.label(Rect::new(r.x + 14.0, r.y, r.w * 0.5, h), label, &TextStyle::new(13.0, th.text), Align::Left);
        } else {
            ui.label(Rect::new(r.x + 14.0, r.y + h / 2.0 - 17.0, r.w * 0.62, 18.0), label, &TextStyle::new(13.0, th.text), Align::Left);
            ui.label(Rect::new(r.x + 14.0, r.y + h / 2.0 + 1.0, r.w * 0.68, 16.0), sub, &TextStyle::new(11.5, th.text2), Align::Left);
        }
        Rect::new(r.x + 14.0, r.y, r.w - 28.0, h)
    }
}

fn head(ui: &mut Ui, x: f32, y: &mut f32, s: &str) {
    let c = ui.th.text;
    ui.label(Rect::new(x + 2.0, *y, 400.0, 20.0), s, &TextStyle::new(13.0, c).semibold(), Align::Left);
    *y += 26.0;
}

impl Set {
    fn put(&mut self, f: impl FnOnce(&mut Settings)) {
        self.s = Settings::change(f);
        self.seen = Settings::mtime();
        self.changing = true;
    }
    fn bg(&self, f: impl FnOnce(&dyn Fn(Msg)) + Send + 'static) {
        let (tx, w) = (self.tx.clone(), self.waker.clone());
        std::thread::spawn(move || {
            f(&|m| {
                let _ = tx.send(m);
                w.wake();
            })
        });
    }
    fn helper(&mut self, name: &'static str, req: serde_json::Value) {
        self.busy = Some(name);
        self.note = None;
        self.log.clear();
        self.bg(move |send| {
            let r = sys::helper(req, |l| send(Msg::Line(l.to_string())));
            send(Msg::Done(name, r));
        });
    }

    fn pane_ui(&mut self, ui: &mut Ui, x: f32, w: f32, y: &mut f32) {
        let th = ui.th;
        match PANES[self.pane].0 {
            "appearance" => {
                let mut c = Card::new(ui, x, y, w, &[122.0, 54.0, 46.0]);
                let r = c.row(ui, 122.0, "Appearance", "");
                for (i, (n, dark)) in [("Light", false), ("Dark", true)].iter().enumerate() {
                    let q = Rect::new(r.right() - 210.0 + i as f32 * 108.0, r.y + 14.0, 100.0, 68.0);
                    let t = sienna_kit::Theme::new(*dark, &self.s.accent);
                    ui.cv.fill(q, 8.0, sienna_kit::Paint::vertical(if *dark { Color::hex(0x2a2350) } else { Color::hex(0x9cc3ff) }, if *dark { Color::hex(0x7a3b52) } else { Color::hex(0xffc79a) }));
                    let wn = Rect::new(q.x + 18.0, q.y + 16.0, 74.0, 46.0);
                    ui.cv.shadow(wn, 4.0, 8.0, Color::black(0.3));
                    ui.cv.fill(wn, 4.0, t.content);
                    ui.cv.fill(Rect::new(wn.x, wn.y, 22.0, wn.h), sienna_kit::Radii::left(4.0), t.window);
                    for (k, col) in [0xff5f57, 0xfebc2e, 0x28c840].iter().enumerate() {
                        ui.cv.circle(wn.x + 5.0 + k as f32 * 5.0, wn.y + 5.0, 1.7, Color::hex(*col));
                    }
                    ui.cv.fill(Rect::new(wn.x + 28.0, wn.y + 12.0, 38.0, 5.0), 2.5, t.accent);
                    ui.cv.fill(Rect::new(wn.x + 28.0, wn.y + 22.0, 30.0, 4.0), 2.0, t.text3);
                    if self.s.dark == *dark {
                        ui.cv.stroke(q.inset(-3.5), 11.0, 3.0, th.accent);
                    }
                    ui.label(Rect::new(q.x, q.bottom() + 6.0, q.w, 20.0), n, &TextStyle::new(12.0, th.text).weight(if self.s.dark == *dark { 600 } else { 400 }), Align::Center);
                    if ui.interact(sienna_kit::ui::hash_id(("ap", i)), q).clicked {
                        self.put(|s| s.dark = *dark);
                    }
                }
                let r = c.row(ui, 54.0, "Accent colour", &self.s.accent.clone());
                for (i, (n, l, d)) in ACCENTS.iter().enumerate() {
                    let cx = r.right() - 10.0 - (ACCENTS.len() - 1 - i) as f32 * 25.0;
                    ui.cv.circle(cx, r.cy(), 8.5, Color::hex(if th.dark { *d } else { *l }));
                    if self.s.accent == *n {
                        ui.cv.circle(cx, r.cy(), 3.0, Color::WHITE);
                    }
                    if ui.interact(sienna_kit::ui::hash_id(("ac", i)), Rect::new(cx - 12.0, r.cy() - 12.0, 24.0, 24.0)).clicked {
                        self.put(|s| s.accent = n.to_string());
                    }
                }
                let r = c.row(ui, 46.0, "Window animations", "");
                let mut v = self.s.animations;
                if ui.toggle(r, "anim", &mut v) {
                    self.put(|s| s.animations = v);
                }
            }
            "wallpaper" => {
                if !self.asked {
                    self.asked = true;
                    for p in wallpaper::PRESETS {
                        let dark = self.s.dark;
                        self.bg(move |send| send(Msg::Wall(p.id.into(), wallpaper::render(p.id, 320, 200, dark))));
                    }
                    self.bg(|send| {
                        for e in std::fs::read_dir(files::home().join("Pictures")).into_iter().flatten().flatten().take(200) {
                            let p = e.path();
                            if icons::for_file(&p, false) == "file-image" {
                                if let Some(i) = Image::load(&p) {
                                    send(Msg::Wall(p.to_string_lossy().into_owned(), i.cover(320, 200)));
                                }
                            }
                        }
                    });
                }
                let cols = ((w / 176.0) as usize).max(2);
                let cw = (w - 14.0 * (cols as f32 - 1.0)) / cols as f32;
                let ch = cw * 0.625;
                let mut mine: Vec<String> = self.walls.keys().filter(|k| k.starts_with('/')).cloned().collect();
                mine.sort();
                let sets: [(&str, Vec<(String, String)>); 2] = [
                    ("Sienna pictures", wallpaper::PRESETS.iter().map(|p| (p.id.to_string(), p.name.to_string())).collect()),
                    ("Your pictures", mine.into_iter().map(|p| (p.clone(), PathBuf::from(&p).file_stem().unwrap_or_default().to_string_lossy().into_owned())).collect()),
                ];
                for (title, list) in sets {
                    head(ui, x, y, title);
                    if list.is_empty() {
                        ui.label(Rect::new(x + 2.0, *y - 4.0, w, 20.0), "Pictures in your Pictures folder show up here.", &TextStyle::new(12.5, th.text2), Align::Left);
                    }
                    for (i, (id, name)) in list.iter().enumerate() {
                        let r = Rect::new(x + (i % cols) as f32 * (cw + 14.0), *y + (i / cols) as f32 * (ch + 34.0), cw, ch);
                        match self.walls.get(id) {
                            Some(im) => ui.cv.image(im, r, 9.0, 1.0),
                            None => ui.cv.fill(r, 9.0, th.hover),
                        }
                        let on = self.s.wallpaper == *id;
                        if on {
                            ui.cv.stroke(r.inset(-3.5), 12.0, 3.0, th.accent);
                        }
                        ui.label(Rect::new(r.x, r.bottom() + 5.0, r.w, 18.0), name, &TextStyle::new(12.0, th.text).weight(if on { 600 } else { 400 }), Align::Center);
                        if ui.interact(sienna_kit::ui::hash_id(("w", id)), r).clicked {
                            let id = id.clone();
                            self.put(|s| s.wallpaper = id);
                        }
                    }
                    *y += list.len().div_ceil(cols) as f32 * (ch + 34.0) + 14.0;
                }
            }
            "dock" => {
                head(ui, x, y, "Dock");
                let mut c = Card::new(ui, x, y, w, &[50.0, 50.0, 50.0, 46.0, 46.0]);
                let r = c.row(ui, 50.0, "Size", "");
                let mut v = self.s.dock_size;
                if ui.slider(Rect::new(r.right() - 240.0, r.y, 240.0, 50.0), "ds", &mut v, 34.0, 84.0) {
                    self.put(|s| s.dock_size = v.round());
                }
                let r = c.row(ui, 50.0, "Magnify icons under the pointer", "");
                let mut v = self.s.dock_magnify;
                if ui.toggle(r, "dm", &mut v) {
                    self.put(|s| s.dock_magnify = v);
                }
                let r = c.row(ui, 50.0, "Magnification", "");
                let mut v = self.s.dock_zoom;
                if ui.slider(Rect::new(r.right() - 240.0, r.y, 240.0, 50.0), "dz", &mut v, 1.1, 2.2) {
                    self.put(|s| s.dock_zoom = v);
                }
                for (l, k) in [("Hide the dock until you point at it", 0), ("Show dots under open apps", 1)] {
                    let r = c.row(ui, 46.0, l, "");
                    let mut v = if k == 0 { self.s.dock_autohide } else { self.s.show_running_dots };
                    if ui.toggle(r, l, &mut v) {
                        self.put(|s| if k == 0 { s.dock_autohide = v } else { s.show_running_dots = v });
                    }
                }
                head(ui, x, y, "Clock in the menu bar");
                let mut c = Card::new(ui, x, y, w, &[46.0; 3]);
                for (l, k) in [("Show the date", 0), ("Show seconds", 1), ("24-hour time", 2)] {
                    let r = c.row(ui, 46.0, l, "");
                    let mut v = [self.s.clock_date, self.s.clock_seconds, self.s.clock_24h][k];
                    if ui.toggle(r, l, &mut v) {
                        self.put(|s| match k {
                            0 => s.clock_date = v,
                            1 => s.clock_seconds = v,
                            _ => s.clock_24h = v,
                        });
                    }
                }
            }
            "display" => {
                let modes = screen_modes();
                let mut c = Card::new(ui, x, y, w, &[50.0, 50.0]);
                let r = c.row(ui, 50.0, "Resolution", "");
                let mut names = vec!["Automatic".to_string()];
                names.extend(modes.iter().map(|m| format!("{} × {}", m.0, m.1)));
                let cur = self.s.resolution.map_or("Automatic".to_string(), |m| format!("{} × {}", m.0, m.1));
                let refs: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
                if let Some(i) = ui.popup(Rect::new(r.right() - 170.0, r.y + 12.0, 170.0, 26.0), "res", &cur, &refs) {
                    self.put(|s| s.resolution = if i == 0 { None } else { modes.get(i - 1).copied() });
                }
                let r = c.row(ui, 50.0, "Size of text and windows", "");
                let scales = [1.0f32, 1.25, 1.5, 1.75, 2.0];
                let names: Vec<String> = scales.iter().map(|s| format!("{:.0}%", s * 100.0)).collect();
                let refs: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
                if let Some(i) = ui.popup(Rect::new(r.right() - 170.0, r.y + 12.0, 170.0, 26.0), "scale", &format!("{:.0}%", self.s.scale * 100.0), &refs) {
                    self.put(|s| s.scale = scales[i]);
                }
                let mut c = Card::new(ui, x, y, w, &[50.0, 54.0]);
                let r = c.row(ui, 50.0, "Brightness", "");
                let mut v = self.s.brightness;
                if ui.slider(Rect::new(r.right() - 240.0, r.y, 240.0, 50.0), "br", &mut v, 0.3, 1.0) {
                    self.put(|s| s.brightness = v);
                }
                let r = c.row(ui, 54.0, "Night Shift", "Warmer colours that are easier on the eyes in the evening");
                let mut v = self.s.night_shift;
                if ui.toggle(r, "ns", &mut v) {
                    self.put(|s| s.night_shift = v);
                }
            }
            "sound" => {
                let mut c = Card::new(ui, x, y, w, &[50.0, 46.0, 50.0]);
                let r = c.row(ui, 50.0, "Volume", "");
                let mut v = self.s.volume as f32;
                if ui.slider(Rect::new(r.right() - 260.0, r.y, 260.0, 50.0), "vol", &mut v, 0.0, 100.0) {
                    self.put(|s| {
                        s.volume = v.round() as u32;
                        s.muted = false;
                    });
                }
                let r = c.row(ui, 46.0, "Mute", "");
                let mut v = self.s.muted;
                if ui.toggle(r, "mute", &mut v) {
                    self.put(|s| s.muted = v);
                }
                let r = c.row(ui, 50.0, "Check the sound", "");
                if ui.button(Rect::new(r.right() - 110.0, r.y + 12.0, 110.0, 26.0), "Play a Tone") {
                    self.note = None;
                    self.bg(|send| send(Msg::Done("tone", tone())));
                }
                self.show_note(ui, x, w, y);
                // Speakers and microphones, looked up again now and then as
                // things get plugged in.
                if ui.inp.time - self.ends_at > 2.5 {
                    self.ends_at = ui.inp.time;
                    self.bg(|send| send(Msg::Sound(sound_ends())));
                }
                ui.repaint_in(2.6);
                let ends = self.ends.clone().unwrap_or_default();
                if ends.iter().any(|e| !e.all.is_empty()) {
                    let mut c = Card::new(ui, x, y, w, &[50.0, 50.0]);
                    for (i, (e, label)) in ends.iter().zip(["Play through", "Microphone"]).enumerate() {
                        let r = c.row(ui, 50.0, label, "");
                        let names: Vec<&str> = e.all.iter().map(|a| a.0.as_str()).collect();
                        let now = e.all.iter().find(|a| a.1 == e.now).map_or("None", |a| a.0.as_str());
                        if names.is_empty() {
                            ui.label(r, "None found", &TextStyle::new(13.0, th.text2), Align::Right);
                        } else if let Some(n) = ui.popup(Rect::new(r.right() - 300.0, r.y + 12.0, 300.0, 26.0), ("end", i), now, &names) {
                            let id = e.all[n].1.clone();
                            let op = if i == 0 { "set-default-sink" } else { "set-default-source" };
                            self.bg(move |send| {
                                let _ = sys::output("pactl", &[op, &id]);
                                send(Msg::Sound(sound_ends()));
                            });
                        }
                    }
                }
            }
            "bluetooth" => self.air.blue_ui(ui, x, w, y),
            "network" => {
                self.air.wifi_ui(ui, x, w, y);
                if self.net.is_none() {
                    self.net = Some(vec![]);
                    self.bg(|send| send(Msg::Net(net_info())));
                }
                let rows = self.net.clone().unwrap_or_default();
                if rows.is_empty() {
                    ui.spinner(Rect::new(x + w / 2.0 - 12.0, *y + 20.0, 24.0, 24.0));
                    *y += 70.0;
                } else {
                    let mut c = Card::new(ui, x, y, w, &vec![42.0; rows.len()]);
                    for (k, v) in &rows {
                        let r = c.row(ui, 42.0, k, "");
                        let col = match v.as_str() {
                            "Connected" | "Working" => th.green,
                            "Not connected" | "Not working" => th.red,
                            _ => th.text2,
                        };
                        ui.label(r, v, &TextStyle::new(13.0, col), Align::Right);
                    }
                }
                if ui.button(Rect::new(x + w - 110.0, *y - 6.0, 110.0, 26.0), "Check Again") {
                    self.net = None;
                }
                *y += 34.0;
            }
            "keyboard" => {
                let mut c = Card::new(ui, x, y, w, &[50.0, 50.0, 50.0]);
                let r = c.row(ui, 50.0, "Layout", "");
                let names: Vec<&str> = LAYOUTS.iter().map(|l| l.1).collect();
                let cur = LAYOUTS.iter().find(|l| l.0 == self.s.key_layout).map_or("English (US)", |l| l.1);
                if let Some(i) = ui.popup(Rect::new(r.right() - 200.0, r.y + 12.0, 200.0, 26.0), "kl", cur, &names) {
                    self.put(|s| s.key_layout = LAYOUTS[i].0.into());
                }
                let r = c.row(ui, 50.0, "Key repeat speed", "");
                let mut v = self.s.repeat_rate as f32;
                if ui.slider(Rect::new(r.right() - 220.0, r.y, 220.0, 50.0), "rr", &mut v, 8.0, 60.0) {
                    self.put(|s| s.repeat_rate = v as i32);
                }
                let r = c.row(ui, 50.0, "Delay before repeating", "");
                let mut v = self.s.repeat_delay as f32;
                if ui.slider(Rect::new(r.right() - 220.0, r.y, 220.0, 50.0), "rd", &mut v, 150.0, 900.0) {
                    self.put(|s| s.repeat_delay = v as i32);
                }
                head(ui, x, y, "Shortcuts");
                let keys = [("Search", "Ctrl+Space"), ("Launchpad", "Win, or F4"), ("Mission Control", "F3"), ("Switch apps", "Alt+Tab"), ("Close window", "Alt+F4"), ("Tile a window left or right", "Win+Left, Win+Right"), ("Fill the screen", "Win+Up"), ("Screenshot", "Print Screen"), ("Lock the screen", "Win+L"), ("Force Quit", "Ctrl+Shift+Esc")];
                let mut c = Card::new(ui, x, y, w, &[34.0; 10]);
                for (k, v) in keys {
                    let r = c.row(ui, 34.0, k, "");
                    ui.label(r, v, &TextStyle::new(12.5, th.text2), Align::Right);
                }
            }
            "mouse" => {
                let mut c = Card::new(ui, x, y, w, &[50.0, 50.0, 54.0]);
                let r = c.row(ui, 50.0, "Pointer speed", "");
                let mut v = self.s.pointer_speed;
                if ui.slider(Rect::new(r.right() - 220.0, r.y, 220.0, 50.0), "ps", &mut v, -1.0, 1.0) {
                    self.put(|s| s.pointer_speed = v);
                }
                let r = c.row(ui, 50.0, "Scrolling speed", "");
                let mut v = self.s.scroll_speed;
                if ui.slider(Rect::new(r.right() - 220.0, r.y, 220.0, 50.0), "ss", &mut v, 0.3, 3.0) {
                    self.put(|s| s.scroll_speed = v);
                }
                let r = c.row(ui, 54.0, "Natural scrolling", "The page moves the same way as your fingers");
                let mut v = self.s.natural_scroll;
                if ui.toggle(r, "nat", &mut v) {
                    self.put(|s| s.natural_scroll = v);
                }
            }
            "users" => {
                let mut c = Card::new(ui, x, y, w, &[50.0, 50.0]);
                let r = c.row(ui, 50.0, "Your name", "");
                let mut v = self.s.full_name.clone();
                if ui.field(Rect::new(r.right() - 230.0, r.y + 11.0, 230.0, 28.0), "fn", &mut v, "Name").changed {
                    self.put(|s| s.full_name = v);
                }
                let r = c.row(ui, 50.0, "Lock after", "");
                let mins = [0u32, 1, 2, 5, 10, 15, 30, 60];
                let names: Vec<String> = mins.iter().map(|m| if *m == 0 { "Never".into() } else { format!("{m} minute{}", if *m == 1 { "" } else { "s" }) }).collect();
                let refs: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
                let cur = names[mins.iter().position(|m| *m == self.s.lock_minutes).unwrap_or(0)].clone();
                if let Some(i) = ui.popup(Rect::new(r.right() - 150.0, r.y + 12.0, 150.0, 26.0), "lm", &cur, &refs) {
                    self.put(|s| s.lock_minutes = mins[i]);
                }
                head(ui, x, y, if self.has_pw { "Change your password" } else { "Set a password" });
                let rows = if self.has_pw { 4 } else { 3 };
                let mut c = Card::new(ui, x, y, w, &vec![48.0; rows]);
                for (i, l) in ["Current password", "New password", "New password again"].iter().enumerate() {
                    if i == 0 && !self.has_pw {
                        continue;
                    }
                    let r = c.row(ui, 48.0, l, "");
                    ui.password(Rect::new(r.right() - 230.0, r.y + 10.0, 230.0, 28.0), ("pw", i), &mut self.pw[i], "");
                }
                let r = c.row(ui, 48.0, "", "");
                let ok = self.pw[1] == self.pw[2] && !self.pw[1].is_empty() && self.busy.is_none();
                if !self.pw[2].is_empty() && self.pw[1] != self.pw[2] {
                    ui.label(r, "The new passwords don't match yet", &TextStyle::new(12.5, th.orange), Align::Left);
                }
                if ui.button_look(Rect::new(r.right() - 130.0, r.y + 11.0, 130.0, 26.0), "Save Password", Look::Primary, ok) {
                    let user = std::env::var("USER").unwrap_or_else(|_| "sienna".into());
                    let req = json!({"op": "password", "user": user, "old": self.pw[0], "new": self.pw[1]});
                    self.helper("password", req);
                    self.pw = Default::default();
                }
                self.show_note(ui, x, w, y);
            }
            "date" => {
                if self.zones.is_empty() {
                    let t = sys::read("/usr/share/zoneinfo/tzdata.zi").unwrap_or_default();
                    let mut v: Vec<String> = sys::read("/usr/share/zoneinfo/zone1970.tab").unwrap_or_default().lines().filter(|l| !l.starts_with('#')).filter_map(|l| l.split('\t').nth(2)).map(String::from).collect();
                    v.extend(t.lines().filter(|l| l.starts_with("L ")).filter_map(|l| l.split(' ').nth(2)).filter(|z| z.contains('/') && !z.starts_with("Etc") && !z.starts_with("US/")).map(String::from));
                    v.push("UTC".into());
                    v.sort();
                    v.dedup();
                    self.zones = v;
                    self.zone = std::fs::read_link("/etc/localtime").ok().and_then(|p| p.to_string_lossy().split("zoneinfo/").nth(1).map(String::from)).unwrap_or_else(|| "UTC".into());
                }
                let now = chrono::Local::now();
                ui.repaint_in(1.0);
                let mut c = Card::new(ui, x, y, w, &[50.0, 50.0]);
                let r = c.row(ui, 50.0, "Now", "");
                ui.label(r, &now.format("%A, %-d %B %Y, %H:%M:%S").to_string(), &TextStyle::new(13.0, th.text2).tabular(), Align::Right);
                let r = c.row(ui, 50.0, "Time zone", "");
                ui.label(r, &self.zone.replace('_', " "), &TextStyle::new(13.0, th.text2), Align::Right);
                head(ui, x, y, "Choose your time zone");
                ui.search(Rect::new(x, *y, 260.0, 28.0), "zq", &mut self.zq, "Search cities");
                *y += 38.0;
                let q = self.zq.to_lowercase().replace(' ', "_");
                let list: Vec<String> = self.zones.iter().filter(|z| q.is_empty() || z.to_lowercase().contains(&q)).cloned().collect();
                let r = Rect::new(x, *y, w, 260.0);
                ui.group(r);
                let mut pick = None;
                ui.rows(r.inset(4.0), "zones", list.len(), 28.0, |ui, i, r| {
                    let on = list[i] == self.zone;
                    if on {
                        ui.cv.fill(r, 6.0, th.accent);
                    }
                    ui.label(r.inset_xy(10.0, 0.0), &list[i].replace('_', " "), &TextStyle::new(13.0, if on { Color::WHITE } else { th.text }), Align::Left);
                    if ui.interact(sienna_kit::ui::hash_id(("z", i)), r).clicked {
                        pick = Some(list[i].clone());
                    }
                });
                *y += 276.0;
                if let Some(z) = pick {
                    self.helper("timezone", json!({"op": "timezone", "zone": z}));
                }
                self.show_note(ui, x, w, y);
            }
            "storage" => {
                if self.sizes.is_none() {
                    self.sizes = Some(vec![]);
                    self.bg(|send| send(Msg::Sizes(sizes())));
                }
                let s = self.sizes.clone().unwrap_or_default();
                // Apps first, then the two kinds of things people have themselves.
                let (apps, own) = s.split_at(s.len().min(1));
                let (main, home) = (space("/"), space(&files::home().to_string_lossy()));
                if own_drive() {
                    drive_card(ui, x, w, y, "Your files and games", home, own, "Other");
                    drive_card(ui, x, w, y, "Sienna and apps", main, apps, "System");
                } else {
                    drive_card(ui, x, w, y, "Sienna", main, &s, "System");
                }
                for f in ["/run/sienna/more-note", "/run/sienna/files-missing"] {
                    if let Some(t) = sys::read(f) {
                        let h = ui.cv.paragraph(Rect::new(x + 4.0, *y, w - 8.0, 60.0), &t, &TextStyle::new(12.5, th.text2), Align::Left);
                        *y += h + 8.0;
                    }
                }
                if s.is_empty() {
                    ui.repaint_in(0.3);
                }

            }
            "update" => {
                self.news_card(ui, x, w, y);
                head(ui, x, y, "Apps and system");
                let r = Rect::new(x, *y, w, 96.0);
                ui.group(r);
                let s = ui.cv.scale;
                ui.cv.image(&icons::icon("sienna-store", (52.0 * s) as u32), Rect::new(r.x + 20.0, r.y + 22.0, 52.0, 52.0), 0.0, 1.0);
                let (t, d) = match (&self.updates, self.busy) {
                    (_, Some("update")) => ("Updating…".into(), self.log.last().cloned().unwrap_or_else(|| "Starting".into())),
                    (_, Some("refresh")) => ("Looking for updates…".into(), self.log.last().cloned().unwrap_or_default()),
                    (None, _) => ("Your apps".into(), "Look for newer versions of these.".into()),
                    (Some(Err(e)), _) => ("Couldn't check for updates".into(), e.clone()),
                    (Some(Ok(v)), _) if v.is_empty() => ("Up to date".to_string(), "Every app is on its newest version.".to_string()),
                    (Some(Ok(v)), _) => (format!("{} update{} ready", v.len(), if v.len() == 1 { "" } else { "s" }), "Includes the system and apps from the App Store.".into()),
                };
                ui.label(Rect::new(r.x + 94.0, r.y + 26.0, w - 260.0, 22.0), &t, &TextStyle::new(15.0, th.text).semibold(), Align::Left);
                ui.label(Rect::new(r.x + 94.0, r.y + 49.0, w - 260.0, 20.0), &d, &TextStyle::new(12.5, th.text2), Align::Left);
                let b = Rect::new(r.right() - 146.0, r.y + 34.0, 130.0, 28.0);
                if matches!(self.busy, Some("update" | "refresh")) {
                    ui.spinner(Rect::new(b.cx() - 11.0, b.cy() - 11.0, 22.0, 22.0));
                } else if self.busy.is_some() {
                    ui.button_look(b, "Check Now", Look::Normal, false); // One thing at a time.
                } else if self.updates.as_ref().is_some_and(|u| u.as_ref().is_ok_and(|v| !v.is_empty())) {
                    if ui.primary(b, "Update Now") {
                        self.helper("update", json!({"op": "update"}));
                    }
                } else if ui.button(b, "Check Now") {
                    self.updates = None;
                    self.helper("refresh", json!({"op": "refresh"}));
                }
                *y += 112.0;
                if let Some(Ok(v)) = &self.updates {
                    if !v.is_empty() {
                        let v = v.clone();
                        let r = Rect::new(x, *y, w, (v.len() as f32 * 28.0 + 8.0).min(320.0));
                        ui.group(r);
                        ui.rows(r.inset(4.0), "ups", v.len(), 28.0, |ui, i, r| {
                            let (n, ver) = v[i].split_once(' ').unwrap_or((&v[i], ""));
                            ui.label(r.inset_xy(10.0, 0.0), n, &TextStyle::new(12.5, th.text), Align::Left);
                            ui.label(r.inset_xy(10.0, 0.0), ver, &TextStyle::new(12.0, th.text2), Align::Right);
                        });
                        *y += r.h + 16.0;
                    }
                }
                self.show_note(ui, x, w, y);
            }
            _ => {
                let s = ui.cv.scale;
                ui.cv.image(&icons::icon("sienna-logo", (110.0 * s) as u32), Rect::new(x + w / 2.0 - 55.0, *y - 6.0, 110.0, 110.0), 0.0, 1.0);
                ui.label(Rect::new(x, *y + 108.0, w, 34.0), "Sienna", &TextStyle::new(26.0, th.text).bold(), Align::Center);
                ui.label(Rect::new(x, *y + 140.0, w, 20.0), &format!("Version {}", sienna_kit::VERSION), &TextStyle::new(13.0, th.text2), Align::Center);
                *y += 180.0;
                let rows = about();
                let mut c = Card::new(ui, x, y, w, &vec![40.0; rows.len()]);
                for (k, v) in rows {
                    let r = c.row(ui, 40.0, &k, "");
                    ui.label(Rect::new(r.x + 130.0, r.y, r.w - 130.0, r.h), &v, &TextStyle::new(13.0, th.text2), Align::Right);
                }
                ui.cv.paragraph(Rect::new(x + 4.0, *y - 4.0, w - 8.0, 60.0), "The desktop, window manager and built-in apps are written in Rust. Underneath are the Linux kernel, the Arch Linux package collection, and Wine, which runs Windows programs.", &TextStyle::new(12.0, th.text2).line_height(1.45), Align::Left);
                *y += 60.0;
            }
        }
    }
    /// Newer versions of Sienna itself.
    fn news_card(&mut self, ui: &mut Ui, x: f32, w: f32, y: &mut f32) {
        let th = ui.th;
        if self.news.is_none() && self.busy.is_none() {
            self.busy = Some("look");
            let f = self.news_file.clone();
            self.bg(move |send| send(Msg::News(update::look(f.as_deref()))));
        }
        let news = self.news.as_ref().and_then(|n| n.as_ref().ok()).cloned().unwrap_or_default();
        let r = Rect::new(x, *y, w, 96.0);
        ui.group(r);
        let s = ui.cv.scale;
        ui.cv.image(&icons::icon("sienna-logo", (64.0 * s) as u32), Rect::new(r.x + 14.0, r.y + 16.0, 64.0, 64.0), 0.0, 1.0);
        let last = || self.log.last().cloned().unwrap_or_else(|| "Starting…".into());
        let here = format!("Sienna {}", if news.have.is_empty() { sienna_kit::VERSION } else { &news.have });
        let (t, d) = match (&self.fresh, self.busy, &self.news, &news.new) {
            (Some(v), ..) => (format!("Sienna {v} is installed"), "It has to reopen to use it. That closes your apps.".into()),
            (_, Some("renew"), ..) => ("Updating Sienna…".into(), last()),
            (_, Some("go-back"), ..) => ("Going back…".into(), last()),
            (_, Some("look"), ..) => (here, "Looking for a new version…".into()),
            (_, _, Some(Err(e)), _) => (here, e.clone()),
            (.., Some(n)) => (format!("Sienna {} is ready", n.version), n.details()),
            _ => (here, news.bad.clone().unwrap_or_else(|| "This is the newest version.".into())),
        };
        let tw = w - 250.0;
        ui.label(Rect::new(r.x + 94.0, r.y + 26.0, tw, 22.0), &t, &TextStyle::new(15.0, th.text).semibold(), Align::Left);
        ui.label(Rect::new(r.x + 94.0, r.y + 49.0, tw, 20.0), &d, &TextStyle::new(12.5, th.text2), Align::Left);
        let b = Rect::new(r.right() - 146.0, r.y + 34.0, 130.0, 28.0);
        if self.fresh.is_some() {
            if ui.primary(b, "Reopen Now") {
                self.helper("reopen", json!({"op": "reopen"}));
            }
        } else if matches!(self.busy, Some("look" | "renew" | "go-back" | "reopen")) {
            ui.spinner(Rect::new(b.cx() - 11.0, b.cy() - 11.0, 22.0, 22.0));
        } else if news.new.is_some() {
            if ui.button_look(b, "Update Now", Look::Primary, self.busy.is_none()) {
                self.note = None;
                self.log.clear();
                let f = self.news_file.clone();
                self.helper("renew", json!({"op": "renew", "file": f}));
            }
        } else if ui.button_look(b, "Check Again", Look::Normal, self.busy.is_none()) {
            self.news = None;
            self.news_file = None;
        }
        *y += 96.0 + 14.0;
        if let Some(n) = news.new.as_ref().filter(|n| !n.notes.is_empty()) {
            let st = TextStyle::new(12.5, th.text).line_height(1.4);
            let hs: Vec<f32> = n.notes.iter().map(|l| sienna_kit::text::wrapped(l, &st, w - 52.0, Align::Left, 1.0).height + 7.0).collect();
            let r = Rect::new(x, *y, w, hs.iter().sum::<f32>() + 46.0);
            ui.group(r);
            ui.label(Rect::new(r.x + 16.0, r.y + 10.0, w - 32.0, 20.0), "What's new", &TextStyle::new(12.5, th.text2).semibold(), Align::Left);
            let mut ny = r.y + 36.0;
            for (l, h) in n.notes.iter().zip(&hs) {
                ui.cv.circle(r.x + 21.0, ny + 8.5, 2.2, th.accent);
                ui.cv.paragraph(Rect::new(r.x + 34.0, ny, w - 52.0, *h), l, &st, Align::Left);
                ny += h;
            }
            *y += r.h + 14.0;
        }
        if let Some(v) = news.back.as_ref().filter(|_| self.fresh.is_none() && self.busy.is_none()) {
            let t = if self.ask_back { format!("Go back to Sienna {v}? Your files and apps stay as they are.") } else { "Something not right with this version?".into() };
            ui.label(Rect::new(x + 4.0, *y, w - 230.0, 26.0), &t, &TextStyle::new(12.0, th.text2), Align::Left);
            let b = Rect::new(x + w - 146.0, *y, 130.0, 26.0);
            if self.ask_back {
                if ui.button_look(b, "Go Back", Look::Danger, true) {
                    self.ask_back = false;
                    self.log.clear();
                    self.helper("go-back", json!({"op": "go-back"}));
                }
                if ui.button(Rect::new(b.x - 78.0, *y, 70.0, 26.0), "Cancel") {
                    self.ask_back = false;
                }
            } else if ui.button_look(b, &format!("Go Back to {v}"), Look::Plain, true) {
                self.ask_back = true;
            }
            *y += 36.0;
        }
        *y += 8.0;
    }
    fn show_note(&self, ui: &mut Ui, x: f32, w: f32, y: &mut f32) {
        if let Some((ok, m)) = &self.note {
            let c = if *ok { ui.th.green } else { ui.th.red };
            let h = ui.cv.paragraph(Rect::new(x + 4.0, *y - 6.0, w - 8.0, 80.0), m, &TextStyle::new(12.5, c), Align::Left);
            *y += h + 8.0;
        }
    }
}

fn screen_modes() -> Vec<(u16, u16)> {
    let mut v = vec![];
    for e in std::fs::read_dir("/sys/class/drm").into_iter().flatten().flatten() {
        let p = e.path();
        if sys::read(&p.join("status").to_string_lossy()).as_deref() == Some("connected") {
            for l in sys::read(&p.join("modes").to_string_lossy()).unwrap_or_default().lines() {
                if let Some((w, h)) = l.split_once('x').and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?))) {
                    if w >= 1024 && h >= 700 && !v.contains(&(w, h)) {
                        v.push((w, h));
                    }
                }
            }
        }
    }
    v.sort_by_key(|m: &(u16, u16)| std::cmp::Reverse(m.0 as u32 * m.1 as u32));
    v
}

fn net_info() -> Vec<(String, String)> {
    let mut v = vec![];
    let j: serde_json::Value = sys::output("ip", &["-j", "addr"]).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    let dev = j.as_array().into_iter().flatten().find(|d| d["ifname"] != "lo" && d["addr_info"].as_array().is_some_and(|a| a.iter().any(|x| x["family"] == "inet")));
    v.push(("Status".into(), if dev.is_some() { "Connected".into() } else { "Not connected".into() }));
    if let Some(d) = dev {
        let n = d["ifname"].as_str().unwrap_or("");
        let wifi = std::path::Path::new(&format!("/sys/class/net/{n}/wireless")).exists();
        v.push(("Type".into(), if wifi { "Wi-Fi" } else { "Wired" }.into()));
        if let Some(a) = d["addr_info"].as_array().and_then(|a| a.iter().find(|x| x["family"] == "inet")).and_then(|x| x["local"].as_str()) {
            v.push(("Address".into(), a.into()));
        }
    }
    if let Some(r) = sys::output("ip", &["-j", "route", "show", "default"]).and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()).and_then(|j| j[0]["gateway"].as_str().map(String::from)) {
        v.push(("Router".into(), r));
    }
    let dns = sys::read("/etc/resolv.conf").unwrap_or_default().lines().filter_map(|l| l.strip_prefix("nameserver ")).collect::<Vec<_>>().join(", ");
    if !dns.is_empty() {
        v.push(("DNS".into(), dns));
    }
    use std::net::ToSocketAddrs;
    let ok = "archlinux.org:443".to_socket_addrs().ok().and_then(|mut a| a.next()).is_some_and(|a| std::net::TcpStream::connect_timeout(&a, std::time::Duration::from_secs(4)).is_ok());
    v.push(("Internet".into(), if ok { "Working" } else { "Not working" }.into()));
    v
}

/// One drive: a bar with what's on it, and what the colours mean.
fn drive_card(ui: &mut Ui, x: f32, w: f32, y: &mut f32, name: &str, (all, free): (u64, u64), known: &[(String, u64, u32)], rest: &str) {
    let th = ui.th;
    let used = all.saturating_sub(free);
    let r = Rect::new(x, *y, w, 118.0);
    ui.group(r);
    ui.label(Rect::new(r.x + 16.0, r.y + 12.0, w - 32.0, 22.0), name, &TextStyle::new(14.0, th.text).semibold(), Align::Left);
    ui.label(Rect::new(r.x + 16.0, r.y + 12.0, w - 32.0, 22.0), &format!("{} free of {}", files::human_size(free), files::human_size(all)), &TextStyle::new(12.5, th.text2), Align::Right);
    let bar = Rect::new(r.x + 16.0, r.y + 44.0, w - 32.0, 22.0);
    ui.cv.fill(bar, 6.0, th.hover);
    let sum: u64 = known.iter().map(|s| s.1).sum();
    let mut parts = known.to_vec();
    parts.push((rest.into(), used.saturating_sub(sum), 0x8e8e93));
    let (mut bx, mut lx) = (bar.x, bar.x);
    for (n, (name, v, c)) in parts.iter().enumerate() {
        let bw = bar.w * (*v as f64 / all.max(1) as f64) as f32;
        if bw > 0.5 {
            let rad = if n == 0 { sienna_kit::Radii::left(6.0) } else { 0.0.into() };
            ui.cv.fill(Rect::new(bx, bar.y, bw - 1.0, bar.h), rad, Color::hex(*c));
        }
        bx += bw;
        ui.cv.circle(lx + 5.0, r.y + 90.0, 4.0, Color::hex(*c));
        let t = format!("{name} {}", files::human_size(*v));
        lx += ui.cv.text(Rect::new(lx + 14.0, r.y + 80.0, 190.0, 20.0), &t, &TextStyle::new(11.5, th.text2), Align::Left) + 32.0;
    }
    *y += 136.0;
}

/// Whether people's files are on a drive of their own.
fn own_drive() -> bool {
    let dev = |p: &str| rustix::fs::stat(p).map(|s| s.st_dev).ok();
    dev("/home") != dev("/")
}

fn disk() -> (u64, u64) {
    let (a, b) = (space("/"), space("/home"));
    if own_drive() { (a.0 + b.0, a.1 + b.1) } else { a }
}
fn space(p: &str) -> (u64, u64) {
    match rustix::fs::statvfs(p) {
        Ok(s) => (s.f_blocks * s.f_frsize, s.f_bavail * s.f_frsize),
        Err(_) => (0, 0),
    }
}

fn sizes() -> Vec<(String, u64, u32)> {
    let du = |p: &str| sys::output("sh", &["-c", "du -sxB1 \"$0\" 2>/dev/null | cut -f1; true", p]).and_then(|s| s.trim().parse().ok()).unwrap_or(0u64);
    let home = files::home();
    let wine = du(&home.join(".wine").to_string_lossy());
    let all = du(&home.to_string_lossy());
    vec![
        ("Apps".into(), sys::output("sh", &["-c", "LC_ALL=C pacman -Qi 2>/dev/null | awk '/^Installed Size/{k=($5==\"KiB\")?1024:($5==\"MiB\")?1048576:($5==\"GiB\")?1073741824:1; s+=$4*k} END{printf \"%.0f\", s}'"]).and_then(|s| s.trim().parse().ok()).unwrap_or(0), 0x007aff),
        ("Your files".into(), all.saturating_sub(wine), 0xff9500),
        ("Windows apps".into(), wine, 0x30b0c7),
    ]
}

fn about() -> Vec<(String, String)> {
    let cpu = sys::read("/proc/cpuinfo").and_then(|s| s.lines().find(|l| l.starts_with("model name")).and_then(|l| l.split(": ").nth(1)).map(String::from)).unwrap_or_default();
    let mem = sys::read("/proc/meminfo").and_then(|s| s.lines().next().and_then(|l| l.split_whitespace().nth(1)).and_then(|k| k.parse::<f64>().ok())).unwrap_or(0.0);
    let up = sys::read("/proc/uptime").and_then(|s| s.split('.').next().and_then(|v| v.parse::<u64>().ok())).unwrap_or(0);
    vec![
        ("Processor".into(), cpu),
        ("Memory".into(), format!("{:.1} GB", mem / 1048576.0)),
        ("Disk".into(), files::human_size(disk().0)),
        ("Computer name".into(), sys::read("/etc/hostname").unwrap_or_default()),
        ("Kernel".into(), sys::read("/proc/sys/kernel/osrelease").map(|k| format!("Linux {k}")).unwrap_or_default()),
        ("Windows support".into(), sys::output("wine", &["--version"]).map(|s| s.trim().replace("wine-", "Wine ")).unwrap_or_else(|| "Not installed".into())),
        ("Running for".into(), if up > 3600 { format!("{} h {} min", up / 3600, up / 60 % 60) } else { format!("{} min", up / 60) }),
    ]
}

/// Plays a short two-note chime.
fn tone() -> Result<(), String> {
    use std::num::NonZero;
    let dev = rodio::DeviceSinkBuilder::open_default_sink().map_err(|e| format!("No sound output was found: {e}"))?;
    let mut v = vec![];
    for i in 0..52_000 {
        let t = i as f32 / 48_000.0;
        let n = |f: f32, at: f32| if t > at { (std::f32::consts::TAU * f * (t - at)).sin() * (-(t - at) * 5.0).exp() } else { 0.0 };
        let s = (n(659.3, 0.0) + n(987.8, 0.16)) * 0.35;
        v.extend([s, s]);
    }
    let p = rodio::Player::connect_new(dev.mixer());
    p.append(rodio::buffer::SamplesBuffer::new(NonZero::new(2u16).unwrap(), NonZero::new(48_000u32).unwrap(), v));
    p.sleep_until_end();
    Ok(())
}

impl client::App for Set {
    fn frost(&self, _: f32, h: f32) -> Option<Rect> {
        Some(Rect::new(0.0, 0.0, SIDE, h))
    }
    fn ui(&mut self, ui: &mut Ui) {
        // Nothing behind the Wi-Fi password question reacts while it's open.
        let open = self.air.asking();
        ui.enable(!open, |ui| self.window(ui));
        self.air.dialog(ui);
    }
}

impl Set {
    fn window(&mut self, ui: &mut Ui) {
        self.air.update();
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Wall(k, i) => {
                    self.walls.insert(k, Rc::new(i));
                }
                Msg::Net(v) => self.net = Some(v),
                Msg::Line(l) => self.log.push(l),
                Msg::Updates(u) => self.updates = Some(u),
                Msg::News(n) => {
                    self.busy = self.busy.filter(|b| *b != "look");
                    self.news = Some(n);
                }
                Msg::Sizes(s) => self.sizes = Some(s),
                Msg::Sound(e) => self.ends = Some(e),
                Msg::Done(what, r) => {
                    if self.busy == Some(what) {
                        self.busy = None;
                    }
                    match (what, r) {
                        ("refresh", Ok(())) => self.bg(|send| {
                            let v = sys::output("pacman", &["-Qu"]).unwrap_or_default();
                            send(Msg::Updates(Ok(v.lines().map(String::from).collect())))
                        }),
                        ("refresh", Err(e)) => self.updates = Some(Err(e)),
                        ("update", Ok(())) => {
                            self.updates = Some(Ok(vec![]));
                            self.note = Some((true, "All done. Restart to use the new system files.".into()));
                        }
                        ("renew", Ok(())) => {
                            self.fresh = self.news.as_ref().and_then(|n| n.as_ref().ok()).and_then(|n| n.new.as_ref()).map(|n| n.version.clone());
                        }
                        ("go-back", Ok(())) => {
                            self.fresh = self.news.as_ref().and_then(|n| n.as_ref().ok()).and_then(|n| n.back.clone());
                        }
                        ("password", Ok(())) => {
                            self.has_pw = true;
                            self.note = Some((true, "Your password is saved.".into()));
                        }
                        ("timezone", Ok(())) => {
                            self.zones.clear();
                            self.note = Some((true, "Time zone changed.".into()));
                        }
                        (_, Ok(())) => {}
                        (_, Err(e)) => self.note = Some((false, e)),
                    }
                }
            }
        }
        // Follow changes made elsewhere, such as in Control Center.
        let m = Settings::mtime();
        if m != self.seen {
            self.seen = m;
            self.s = Settings::load();
        }
        let b = ui.bounds();
        let th = ui.th;
        let main = Rect::new(SIDE, 0.0, b.w - SIDE, b.h);
        ui.cv.rect(main, th.window);
        let side = Rect::new(0.0, 0.0, SIDE, b.h);
        ui.cv.rect(side, th.sidebar);
        ui.vline(SIDE, 0.0, b.h);
        ui.search(Rect::new(12.0, 48.0, SIDE - 24.0, 28.0), "q", &mut self.q, "Search");
        let q = self.q.to_lowercase();
        // Who you are, at the top
        let who = Rect::new(10.0, 86.0, SIDE - 20.0, 52.0);
        let resp = ui.interact(sienna_kit::ui::hash_id("who"), who);
        let users = PANES.iter().position(|p| p.0 == "users").unwrap();
        if resp.hovered {
            ui.cv.fill(who, 8.0, th.hover);
        }
        if resp.pressed {
            self.pane = users;
        }
        let av = Rect::new(who.x + 7.0, who.y + 7.0, 38.0, 38.0);
        ui.cv.fill(av, 19.0, sienna_kit::Paint::vertical(Color::hex(0xffb067), Color::hex(0xa5371f)));
        let ini: String = self.s.full_name.split_whitespace().filter_map(|w| w.chars().next()).take(2).collect();
        ui.label(av, &ini.to_uppercase(), &TextStyle::new(15.0, Color::WHITE).semibold(), Align::Center);
        ui.label(Rect::new(who.x + 53.0, who.y + 8.0, who.w - 58.0, 19.0), &self.s.full_name, &TextStyle::new(13.0, th.text).semibold(), Align::Left);
        ui.label(Rect::new(who.x + 53.0, who.y + 26.0, who.w - 58.0, 16.0), "Your account", &TextStyle::new(11.5, th.text2), Align::Left);
        let list: Vec<usize> = (0..PANES.len()).filter(|i| q.is_empty() || PANES[*i].1.to_lowercase().contains(&q)).collect();
        ui.rows(Rect::new(10.0, 146.0, SIDE - 20.0, b.h - 150.0), "panes", list.len(), 32.0, |ui, n, r| {
            let i = list[n];
            let (_, name, sym, col) = PANES[i];
            let on = self.pane == i;
            let resp = ui.interact(sienna_kit::ui::hash_id(("p", i)), r);
            if on {
                ui.cv.fill(r, 6.5, if ui.inp.active { th.accent } else { th.select_dim });
            } else if resp.hovered {
                ui.cv.fill(r, 6.5, th.hover);
            }
            let k = Rect::new(r.x + 7.0, r.cy() - 11.0, 22.0, 22.0);
            let c = Color::hex(col);
            ui.cv.fill(k, 5.5, sienna_kit::Paint::vertical(c.mix(Color::WHITE, 0.18), c));
            ui.cv.symbol(sym, k.centered(14.0, 14.0), Color::WHITE, 1.25);
            ui.label(Rect::new(r.x + 37.0, r.y, r.w - 40.0, r.h), name, &TextStyle::new(13.0, if on && ui.inp.active { Color::WHITE } else { th.text }), Align::Left);
            if resp.pressed {
                self.pane = i;
                self.note = None;
                ui.scroll_jump("pane", 0.0);
                ui.unfocus();
            }
        });
        ui.label(Rect::new(SIDE + 24.0, 0.0, 400.0, 52.0), PANES[self.pane].1, &TextStyle::new(16.0, th.text).semibold(), Align::Left);
        let body = Rect::new(SIDE + 1.0, 52.0, main.w - 1.0, b.h - 52.0);
        // Laid out once to learn the height, which the scroll area needs next time.
        let h = ui.mem_height();
        ui.scroll(body, "pane", h, |ui, v| {
            let w = (v.w - 48.0).min(640.0);
            let x = (v.w - w) / 2.0;
            let mut y = 8.0;
            self.pane_ui(ui, x, w, &mut y);
            ui.set_mem_height(y + 10.0);
        });
        ui.drag_area(Rect::new(0.0, 0.0, b.w, 46.0));
        if std::mem::take(&mut self.changing) {
            ui.repaint_in(0.05);
        }
    }
}

pub fn run(args: Vec<String>) -> Res {
    let pane = args.first().and_then(|a| PANES.iter().position(|p| p.0 == a)).unwrap_or(0);
    let mut o = client::WindowOptions::new("sienna-settings", "System Settings", 820, 620);
    o.min = (660, 420);
    o.lights = (20, 23);
    let user = std::env::var("USER").unwrap_or_else(|_| "sienna".into());
    let has_pw = !std::process::Command::new("unix_chkpwd").arg(user).arg("nullok").stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success());
    client::run(o, |waker| {
        let (tx, rx) = channel();
        Set { air: crate::wireless::Wireless::start(waker.clone()), pane, s: Settings::load(), seen: Settings::mtime(), q: String::new(), walls: HashMap::new(), asked: false, net: None, updates: None, news: None, news_file: args.get(1).cloned(), fresh: None, ask_back: false, log: vec![], busy: None, note: None, pw: Default::default(), has_pw, sizes: None, ends: None, ends_at: -9.0, zones: vec![], zone: String::new(), zq: String::new(), tx, rx, waker, changing: false }
    })
}
