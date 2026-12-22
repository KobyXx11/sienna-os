//! Music: plays the songs in your Music folder. Decoding is all Rust.

use crate::Res;
use rodio::{Decoder, DeviceSinkBuilder, MixerDeviceSink, Player as Out, Source};
use sienna_kit::{client, files, icons, Align, Color, Menu, MenuItem as M, Rect, Sym, TextStyle, Ui};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Default, Clone)]
struct Now {
    pos: f64,
    len: f64,
    paused: bool,
}

struct Player {
    dev: MixerDeviceSink,
    out: Option<Out>,
    len: f64,
    vol: f32,
}

impl Player {
    fn start() -> Result<Self, String> {
        let dev = DeviceSinkBuilder::open_default_sink().map_err(|e| format!("No sound output was found: {e}"))?;
        Ok(Self { dev, out: None, len: 0.0, vol: 1.0 })
    }
    fn load(&mut self, p: &Path) -> Result<(), String> {
        self.out = None;
        let f = std::fs::File::open(p).map_err(|e| e.to_string())?;
        let d = Decoder::try_from(f).map_err(|_| "This song's format isn't supported.".to_string())?;
        self.len = d.total_duration().map_or(0.0, |d| d.as_secs_f64());
        let o = Out::connect_new(self.dev.mixer());
        o.set_volume(self.vol);
        o.append(d);
        self.out = Some(o);
        Ok(())
    }
    fn now(&self) -> Now {
        let Some(o) = &self.out else { return Now::default() };
        Now { pos: o.get_pos().as_secs_f64(), len: self.len, paused: o.is_paused() }
    }
    fn ended(&self) -> bool {
        self.out.as_ref().is_some_and(|o| o.empty())
    }
}

/// Title and artist written inside a song file.
fn read_tags(p: &Path) -> Option<(String, String)> {
    use symphonia::core::{formats::FormatOptions, io::MediaSourceStream, meta::{MetadataOptions, MetadataRevision, StandardTagKey as K}, probe::Hint};
    let mut hint = Hint::new();
    if let Some(e) = p.extension().and_then(|e| e.to_str()) {
        hint.with_extension(e);
    }
    let src = MediaSourceStream::new(Box::new(std::fs::File::open(p).ok()?), Default::default());
    let mut r = symphonia::default::get_probe().format(&hint, src, &FormatOptions::default(), &MetadataOptions::default()).ok()?;
    let (mut title, mut artist) = (String::new(), String::new());
    let mut look = |m: &MetadataRevision| {
        for t in m.tags() {
            match t.std_key {
                Some(K::TrackTitle) if title.is_empty() => title = t.value.to_string(),
                Some(K::Artist) if artist.is_empty() => artist = t.value.to_string(),
                _ => {}
            }
        }
    };
    if let Some(m) = r.metadata.get().as_ref().and_then(|m| m.current()) {
        look(m);
    }
    if let Some(m) = r.format.metadata().current() {
        look(m);
    }
    (!title.trim().is_empty() || !artist.trim().is_empty()).then(|| (title.trim().to_string(), artist.trim().to_string()))
}

type Tags = std::collections::HashMap<PathBuf, (String, String)>;

struct Music {
    tags: Tags,
    /// Tags arrive from a background thread, since there can be thousands of songs.
    more: Option<std::sync::mpsc::Receiver<(PathBuf, (String, String))>>,
    songs: Vec<PathBuf>,
    cur: Option<usize>,
    sel: Option<usize>,
    p: Result<Player, String>,
    q: String,
    vol: f32,
    shuffle: bool,
    seek: Option<f32>,
    bad: Option<String>,
}

fn collect(d: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() && depth < 6 {
            collect(&p, depth + 1, out);
        } else if icons::for_file(&p, false) == "file-audio" {
            out.push(p);
        }
    }
}

fn name(p: &Path) -> String {
    p.file_stem().unwrap_or_default().to_string_lossy().replace('_', " ")
}
fn mmss(t: f64) -> String {
    format!("{}:{:02}", t as u64 / 60, t as u64 % 60)
}

impl Music {
    fn title(&self, p: &Path) -> String {
        self.tags.get(p).map(|t| t.0.clone()).filter(|t| !t.is_empty()).unwrap_or_else(|| name(p))
    }
    /// The artist, or the folder for songs that don't say.
    fn by(&self, p: &Path) -> String {
        self.tags.get(p).map(|t| t.1.clone()).filter(|t| !t.is_empty()).unwrap_or_else(|| p.parent().and_then(|p| p.file_name()).unwrap_or_default().to_string_lossy().into_owned())
    }
    fn play(&mut self, i: usize) {
        if i >= self.songs.len() {
            return;
        }
        self.cur = Some(i);
        self.sel = Some(i);
        let f = self.songs[i].clone();
        if let Ok(p) = &mut self.p {
            self.bad = p.load(&f).err();
        }
    }
    fn step(&mut self, d: i32) {
        let n = self.songs.len() as i32;
        if n == 0 {
            return;
        }
        let i = if self.shuffle && d > 0 {
            let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|t| t.subsec_nanos()).unwrap_or(0);
            (t % n as u32) as i32
        } else {
            (self.cur.map_or(-1, |c| c as i32) + d).rem_euclid(n)
        };
        self.play(i as usize);
    }
    fn toggle(&mut self) {
        if self.cur.is_none() {
            return self.play(self.sel.unwrap_or(0));
        }
        if let Ok(p) = &mut self.p {
            if let Some(o) = &p.out {
                if o.is_paused() { o.play() } else { o.pause() }
            }
        }
    }
}

impl client::App for Music {
    fn drops(&self) -> client::Drops {
        client::Drops::Open("music")
    }
    fn menus(&self) -> Vec<Menu> {
        vec![Menu::new("Controls", vec![M::key("play", "Play or Pause", "Ctrl+P"), M::key("next", "Next", "Ctrl+Right"), M::key("prev", "Previous", "Ctrl+Left"), M::sep(), M::new("shuffle", "Shuffle").check(self.shuffle), M::sep(), M::new("folder", "Show Music Folder")])]
    }
    fn ui(&mut self, ui: &mut Ui) {
        for a in ui.take_menu() {
            match a.as_str() {
                "play" => self.toggle(),
                "next" => self.step(1),
                "prev" => self.step(-1),
                "shuffle" => self.shuffle = !self.shuffle,
                "folder" => {
                    let _ = sienna_kit::apps::spawn_str(&["sienna-apps", "files", &files::home().join("Music").to_string_lossy()]);
                }
                _ => {}
            }
        }
        if !ui.is_focused("q") && ui.key(|k| k.sym == Sym::Char(' ')).is_some() {
            self.toggle();
        }
        if let Some(rx) = self.more.take() {
            loop {
                match rx.try_recv() {
                    Ok((p, t)) => {
                        self.tags.insert(p, t);
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => {
                        self.more = Some(rx);
                        ui.repaint_in(0.2);
                        break;
                    }
                    Err(_) => break,
                }
            }
        }
        let now = self.p.as_ref().map(|p| p.now()).unwrap_or_default();
        if self.p.as_ref().is_ok_and(|p| p.ended()) && self.bad.is_none() {
            self.step(1);
        }
        if self.cur.is_some() && !now.paused {
            ui.repaint_in(0.25);
        }
        let b = ui.bounds();
        let th = ui.th;
        ui.cv.rect(b, th.content);
        let bar = Rect::new(0.0, 0.0, b.w, 84.0);
        crate::sys::toolbar(ui, bar);
        // Controls
        let playing = self.cur.is_some() && !now.paused;
        for (x, s, a, big) in [(98.0, "prev", -1, false), (138.0, if playing { "pause" } else { "play" }, 0, true), (178.0, "next", 1, false)] {
            let r = Rect::new(x - 17.0, 25.0, 34.0, 34.0);
            let resp = ui.interact(sienna_kit::ui::hash_id(("c", a)), r);
            if resp.hovered {
                ui.cv.fill(r, 17.0, if resp.held { th.press } else { th.hover });
            }
            let k = if big { 25.0 } else { 19.0 };
            ui.cv.symbol(s, r.centered(k, k), th.text.fade(0.85), 1.0);
            if resp.clicked {
                if a == 0 { self.toggle() } else { self.step(a) }
            }
        }
        // What's playing
        let mid = Rect::new(212.0, 12.0, b.w - 212.0 - 150.0, 60.0);
        ui.cv.fill(mid, 9.0, th.hover);
        if let Some(i) = self.cur {
            let art = Rect::new(mid.x + 6.0, mid.y + 6.0, 48.0, 48.0);
            let h = sienna_kit::ui::hash_id(&self.songs[i]);
            let hue = |s: u64| Color::hex([0xff6b88, 0xffa24c, 0x5ac8fa, 0xbf5af2, 0x34c759, 0x5e5ce6][(s % 6) as usize]);
            ui.cv.fill(art, 6.0, sienna_kit::Paint::diagonal(hue(h), hue(h / 7 + 2).mix(Color::BLACK, 0.25)));
            ui.cv.symbol("note", art.centered(24.0, 24.0), Color::white(0.92), 1.2);
            let t = self.title(&self.songs[i]);
            let tw = mid.w - 72.0;
            let album = self.by(&self.songs[i]);
            ui.label(Rect::new(mid.x + 62.0, mid.y + 5.0, tw, 19.0), &t, &TextStyle::new(13.0, th.text).semibold(), Align::Left);
            ui.label(Rect::new(mid.x + 62.0, mid.y + 22.0, tw, 16.0), self.bad.as_deref().unwrap_or(&album), &TextStyle::new(11.5, th.text2), Align::Left);
            let mut v = self.seek.unwrap_or(if now.len > 0.0 { (now.pos / now.len) as f32 } else { 0.0 });
            let s = Rect::new(mid.x + 98.0, mid.y + 40.0, tw - 74.0, 14.0);
            if ui.slider(s, "seek", &mut v, 0.0, 1.0) {
                self.seek = Some(v);
            }
            if let (Some(k), true) = (self.seek, !ui.inp.down[0]) {
                self.seek = None;
                if let Ok(p) = &mut self.p {
                    if let Some(o) = &p.out {
                        let _ = o.try_seek(Duration::from_secs_f64(k as f64 * now.len));
                    }
                }
            }
            let st = TextStyle::new(10.5, th.text2).tabular();
            ui.label(Rect::new(mid.x + 60.0, s.y, 34.0, 14.0), &mmss(v as f64 * now.len), &st, Align::Right);
            ui.label(Rect::new(s.right() + 4.0, s.y, 34.0, 14.0), &mmss(now.len), &st, Align::Left);
        } else {
            ui.cv.symbol("note", mid.centered(26.0, 26.0), th.text3, 1.0);
        }
        ui.cv.symbol("speaker-low", Rect::new(b.w - 138.0, 35.0, 16.0, 16.0), th.text2, 1.1);
        if ui.slider(Rect::new(b.w - 116.0, 32.0, 98.0, 22.0), "vol", &mut self.vol, 0.0, 100.0) {
            let v = self.vol;
            if let Ok(p) = &mut self.p {
                p.vol = v / 100.0;
                if let Some(o) = &p.out {
                    o.set_volume(p.vol);
                }
            }
        }
        ui.drag_area(bar);
        ui.search(Rect::new(16.0, 96.0, 240.0, 28.0), "q", &mut self.q, "Search songs");
        let q = self.q.to_lowercase();
        let shown: Vec<usize> = (0..self.songs.len()).filter(|i| q.is_empty() || format!("{} {}", self.title(&self.songs[*i]), self.by(&self.songs[*i])).to_lowercase().contains(&q)).collect();
        ui.label(Rect::new(0.0, 96.0, b.w - 18.0, 28.0), &if shown.len() == 1 { "1 song".to_string() } else { format!("{} songs", shown.len()) }, &TextStyle::new(12.0, th.text2), Align::Right);
        let list = Rect::new(8.0, 134.0, b.w - 16.0, b.h - 142.0);
        let mut go = None;
        ui.rows(list, "songs", shown.len(), 40.0, |ui, n, r| {
            let i = shown[n];
            let on = self.sel == Some(i);
            if on {
                ui.cv.fill(r, 6.0, th.accent);
            } else if n % 2 == 1 {
                ui.cv.fill(r, 6.0, th.content_alt);
            }
            let (c, c2) = if on { (Color::WHITE, Color::white(0.8)) } else { (th.text, th.text2) };
            if self.cur == Some(i) {
                ui.cv.symbol(if playing { "speaker-low" } else { "pause" }, Rect::new(r.x + 10.0, r.cy() - 8.0, 16.0, 16.0), if on { c } else { th.accent }, 1.2);
            } else {
                ui.label(Rect::new(r.x, r.y, 34.0, r.h), &(n + 1).to_string(), &TextStyle::new(12.0, c2).tabular(), Align::Center);
            }
            ui.label(Rect::new(r.x + 42.0, r.y, r.w * 0.55, r.h), &self.title(&self.songs[i]), &TextStyle::new(13.5, c), Align::Left);
            let d = self.by(&self.songs[i]);
            ui.label(Rect::new(r.x + r.w * 0.62, r.y, r.w * 0.36, r.h), &d, &TextStyle::new(12.5, c2), Align::Left);
            let resp = ui.interact(sienna_kit::ui::hash_id(("s", i)), r);
            if resp.pressed {
                self.sel = Some(i);
            }
            if resp.double {
                go = Some(i);
            }
        });
        if let Some(i) = go {
            self.play(i);
        }
        let msg = match &self.p {
            Err(e) => Some(("Music can't play right now", e.clone())),
            Ok(_) if self.songs.is_empty() => Some(("No songs yet", "Songs you put in the Music folder show up here.".to_string())),
            _ => None,
        };
        if let Some((a, c)) = msg {
            ui.label(Rect::new(0.0, b.cy(), b.w, 26.0), a, &TextStyle::new(18.0, th.text2).semibold(), Align::Center);
            ui.label(Rect::new(0.0, b.cy() + 28.0, b.w, 22.0), &c, &TextStyle::new(13.0, th.text2), Align::Center);
        }
    }
}

pub fn run(args: Vec<String>) -> Res {
    let mut songs = vec![];
    collect(&files::home().join("Music"), 0, &mut songs);
    songs.sort();
    let first = args.first().map(PathBuf::from).filter(|p| p.is_file());
    if let Some(p) = &first {
        if !songs.contains(p) {
            songs.insert(0, p.clone());
        }
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let list = songs.clone();
    std::thread::spawn(move || {
        for p in list {
            if let Some(t) = read_tags(&p) {
                if tx.send((p, t)).is_err() {
                    return;
                }
            }
        }
    });
    let mut o = client::WindowOptions::new("sienna-music", "Music", 860, 560);
    o.min = (660, 340);
    o.lights = (20, 42);
    client::run(o, |_| {
        let p = Player::start();
        let mut m = Music { tags: Tags::new(), more: Some(rx), songs, cur: None, sel: None, p, q: String::new(), vol: 100.0, shuffle: false, seek: None, bad: None };
        if let Some(i) = first.and_then(|f| m.songs.iter().position(|s| *s == f)) {
            m.play(i);
        }
        m
    })
}
