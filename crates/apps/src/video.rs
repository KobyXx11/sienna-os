//! Videos: a player written in Rust. FFmpeg turns the file into pictures and
//! sound; this app keeps them in step and draws them.

use crate::{sys, Res};
use rodio::{DeviceSinkBuilder, MixerDeviceSink, Player, Source};
use sienna_kit::{client, icons, Align, Cmd, Color, Image, Menu, MenuItem as M, Rect, Sym, TextStyle, Ui};
use std::io::Read;
use std::num::NonZero;
use std::path::PathBuf;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::rc::Rc;
use std::sync::mpsc::{sync_channel, Receiver, TryRecvError};
use std::time::{Duration, Instant};

/// Sound arriving from FFmpeg as 16-bit stereo.
struct Pcm {
    out: ChildStdout,
    buf: Vec<u8>,
    at: usize,
    end: usize,
}
impl Iterator for Pcm {
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        if self.at + 2 > self.end {
            let left = self.end - self.at;
            self.buf.copy_within(self.at..self.end, 0);
            let n = self.out.read(&mut self.buf[left..]).ok().filter(|n| *n > 0)?;
            (self.at, self.end) = (0, left + n);
            if self.end < 2 {
                return None;
            }
        }
        let v = i16::from_le_bytes([self.buf[self.at], self.buf[self.at + 1]]);
        self.at += 2;
        Some(v as f32 / 32768.0)
    }
}
impl Source for Pcm {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> NonZero<u16> {
        NonZero::new(2).unwrap()
    }
    fn sample_rate(&self) -> NonZero<u32> {
        NonZero::new(48_000).unwrap()
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

struct Video {
    path: Option<PathBuf>,
    list: Vec<PathBuf>,
    w: usize,
    h: usize,
    fps: f64,
    len: f64,
    sound: bool,
    dev: Option<MixerDeviceSink>,
    player: Option<Player>,
    kids: Vec<Child>,
    frames: Option<Receiver<(f64, Image)>>,
    next: Option<(f64, Image)>,
    pic: Option<Rc<Image>>,
    base: f64,
    clock: Option<Instant>,
    kept: f64,
    paused: bool,
    over: bool,
    vol: f32,
    seek: Option<f32>,
    moved: ((f32, f32), f64),
    err: Option<String>,
    waker: client::Waker,
}

impl Video {
    fn load(&mut self, p: PathBuf) {
        let j: serde_json::Value = sys::output("ffprobe", &["-v", "error", "-show_entries", "stream=codec_type,width,height,avg_frame_rate:format=duration", "-of", "json", &p.to_string_lossy()]).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        let st = j["streams"].as_array().cloned().unwrap_or_default();
        self.err = None;
        let Some(v) = st.iter().find(|s| s["codec_type"] == "video") else {
            self.err = Some("This file has no picture Sienna can show.".into());
            return;
        };
        let (w, h) = (v["width"].as_f64().unwrap_or(640.0), v["height"].as_f64().unwrap_or(360.0));
        // Big videos are shown at up to 1280 wide, which a VM can keep up with.
        let k = (1280.0 / w).min(720.0 / h).min(1.0);
        self.w = ((w * k) as usize / 2 * 2).max(2);
        self.h = ((h * k) as usize / 2 * 2).max(2);
        self.fps = v["avg_frame_rate"].as_str().and_then(|r| r.split_once('/')).and_then(|(a, b)| Some(a.parse::<f64>().ok()? / b.parse::<f64>().ok()?)).filter(|f| f.is_finite() && *f > 0.0).unwrap_or(25.0).min(30.0);
        self.len = j["format"]["duration"].as_str().and_then(|d| d.parse().ok()).unwrap_or(0.0);
        self.sound = st.iter().any(|s| s["codec_type"] == "audio");
        self.path = Some(p);
        self.start(0.0);
    }
    fn stop(&mut self) {
        self.player = None;
        self.frames = None;
        self.next = None;
        for mut k in self.kids.drain(..) {
            let _ = k.kill();
            let _ = k.wait();
        }
    }
    fn start(&mut self, at: f64) {
        self.stop();
        let Some(p) = self.path.clone() else { return };
        let ff = |args: &[&str]| Command::new("ffmpeg").args(["-v", "error", "-nostdin", "-ss", &format!("{at:.3}"), "-i"]).arg(&p).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn();
        let (w, h, fps) = (self.w, self.h, self.fps);
        match ff(&["-an", "-sn", "-vf", &format!("scale={w}:{h},fps={fps}"), "-f", "rawvideo", "-pix_fmt", "bgra", "-"]) {
            Ok(mut c) => {
                let mut o = c.stdout.take().unwrap();
                let (tx, rx) = sync_channel(4);
                let wk = self.waker.clone();
                std::thread::spawn(move || {
                    let mut b = vec![0u8; w * h * 4];
                    let mut n = 0u64;
                    while o.read_exact(&mut b).is_ok() {
                        let px = b.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], 255])).collect();
                        if tx.send((at + n as f64 / fps, Image { w, h, px })).is_err() {
                            return;
                        }
                        n += 1;
                        if n == 1 {
                            wk.wake();
                        }
                    }
                });
                self.frames = Some(rx);
                self.kids.push(c);
            }
            Err(e) => self.err = Some(format!("The video tools couldn't start: {e}")),
        }
        if self.sound {
            if self.dev.is_none() {
                self.dev = DeviceSinkBuilder::open_default_sink().ok();
            }
            if let (Some(d), Ok(mut c)) = (&self.dev, ff(&["-vn", "-sn", "-f", "s16le", "-ac", "2", "-ar", "48000", "-"])) {
                let pl = Player::connect_new(d.mixer());
                pl.set_volume(self.vol);
                pl.append(Pcm { out: c.stdout.take().unwrap(), buf: vec![0; 16 * 1024], at: 0, end: 0 });
                if self.paused {
                    pl.pause();
                }
                self.kids.push(c);
                self.player = Some(pl);
            }
        }
        self.base = at;
        self.kept = 0.0;
        self.clock = (!self.paused).then(Instant::now);
        self.over = false;
    }
    /// Where we are, going by the sound when there is any.
    fn pos(&self) -> f64 {
        match &self.player {
            Some(p) if !p.empty() => self.base + p.get_pos().as_secs_f64(),
            _ => self.base + self.kept + self.clock.map_or(0.0, |c| c.elapsed().as_secs_f64()),
        }
    }
    fn toggle(&mut self) {
        if self.over {
            self.paused = false;
            return self.start(0.0);
        }
        self.paused = !self.paused;
        if let Some(p) = &self.player {
            if self.paused { p.pause() } else { p.play() }
        }
        if self.paused {
            self.kept += self.clock.take().map_or(0.0, |c| c.elapsed().as_secs_f64());
        } else {
            self.clock = Some(Instant::now());
        }
    }
    fn act(&mut self, a: &str, ui: &mut Ui) {
        match a {
            "play" => self.toggle(),
            "fwd" => self.start((self.pos() + 10.0).min((self.len - 0.5).max(0.0))),
            "back" => self.start((self.pos() - 10.0).max(0.0)),
            "full" => ui.cmd(Cmd::Fullscreen),
            "list" => {
                self.stop();
                self.path = None;
                self.pic = None;
            }
            _ => {}
        }
    }
}
impl Drop for Video {
    fn drop(&mut self) {
        self.stop();
    }
}

fn mmss(t: f64) -> String {
    let t = t.max(0.0) as u64;
    if t >= 3600 { format!("{}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60) } else { format!("{}:{:02}", t / 60, t % 60) }
}

impl client::App for Video {
    fn drops(&self) -> client::Drops {
        client::Drops::Open("video")
    }
    fn menus(&self) -> Vec<Menu> {
        let on = self.path.is_some();
        vec![Menu::new("Playback", vec![M::new("play", if self.paused { "Play" } else { "Pause" }).enable(on), M::key("fwd", "Forward 10 Seconds", "Ctrl+Right").enable(on), M::key("back", "Back 10 Seconds", "Ctrl+Left").enable(on), M::sep(), M::key("full", "Full Screen", "Ctrl+F").enable(on), M::new("list", "All Videos")])]
    }
    fn ui(&mut self, ui: &mut Ui) {
        for a in ui.take_menu() {
            self.act(&a, ui);
        }
        let b = ui.bounds();
        ui.cv.rect(b, Color::hex(0x0c0c0e));
        let white = |a: f32| Color::white(a);
        let bar = Rect::new(0.0, 0.0, b.w, 46.0);
        if self.path.is_none() {
            ui.label(bar, "Videos", &TextStyle::new(13.5, white(0.85)).semibold(), Align::Center);
            let mut go = None;
            let list = Rect::new(12.0, 54.0, b.w - 24.0, b.h - 60.0);
            let s = ui.cv.scale;
            ui.rows(list, "v", self.list.len(), 52.0, |ui, i, r| {
                let resp = ui.interact(sienna_kit::ui::hash_id(("v", i)), r);
                if resp.hovered {
                    ui.cv.fill(r, 8.0, white(0.10));
                }
                ui.cv.image(&icons::icon("file-video", (38.0 * s) as u32), Rect::new(r.x + 8.0, r.y + 7.0, 38.0, 38.0), 0.0, 1.0);
                ui.label(Rect::new(r.x + 58.0, r.y, r.w - 70.0, r.h), &self.list[i].file_name().unwrap_or_default().to_string_lossy(), &TextStyle::new(14.0, white(0.9)), Align::Left);
                if resp.clicked {
                    go = Some(self.list[i].clone());
                }
            });
            if self.list.is_empty() {
                ui.label(Rect::new(0.0, b.cy() - 14.0, b.w, 26.0), "No videos yet", &TextStyle::new(18.0, white(0.7)).semibold(), Align::Center);
                ui.label(Rect::new(0.0, b.cy() + 14.0, b.w, 22.0), "Videos you put in the Videos folder show up here.", &TextStyle::new(13.0, white(0.5)), Align::Center);
            }
            if let Some(e) = &self.err {
                ui.label(Rect::new(0.0, b.h - 40.0, b.w, 24.0), e, &TextStyle::new(13.0, Color::hex(0xff6b67)), Align::Center);
            }
            ui.drag_area(bar);
            if let Some(p) = go {
                self.load(p);
            }
            return;
        }
        let now = self.pos();
        // Show the newest picture that's due; skip any that are late.
        let mut ended = false;
        loop {
            if self.next.is_none() {
                match self.frames.as_ref().map(|f| f.try_recv()) {
                    Some(Ok(f)) => self.next = Some(f),
                    Some(Err(TryRecvError::Disconnected)) => ended = true,
                    _ => {}
                }
            }
            match &self.next {
                Some((t, _)) if *t <= now + 0.008 || self.pic.is_none() => self.pic = self.next.take().map(|f| Rc::new(f.1)),
                _ => break,
            }
        }
        if ended && !self.over && self.next.is_none() && self.player.as_ref().is_none_or(|p| p.empty()) {
            self.over = true;
            self.kept += self.clock.take().map_or(0.0, |c| c.elapsed().as_secs_f64());
        }
        if !self.paused && !self.over {
            ui.repaint_in((self.next.as_ref().map_or(0.01, |n| n.0 - now)).clamp(0.004, 0.05));
        }
        if let Some(p) = &self.pic {
            let k = (b.w / p.w as f32).min(b.h / p.h as f32);
            ui.cv.image(p, b.centered(p.w as f32 * k, p.h as f32 * k), 0.0, 1.0);
        }
        for (s, a) in [(Sym::Char(' '), "play"), (Sym::Right, "fwd"), (Sym::Left, "back"), (Sym::Char('f'), "full")] {
            if ui.key_sym(s) {
                self.act(a, ui);
            }
        }
        // Controls fade out when the mouse rests.
        if ui.inp.mouse != self.moved.0 {
            self.moved = (ui.inp.mouse, ui.inp.time);
        }
        let idle = ui.inp.time - self.moved.1;
        if idle < 2.5 || self.paused || self.over || self.seek.is_some() {
            let c = Rect::new((b.w / 2.0 - 280.0).max(12.0), b.h - 78.0, 560.0f32.min(b.w - 24.0), 60.0);
            ui.cv.fill(c, 14.0, Color::rgba(0.11, 0.11, 0.13, 0.86));
            ui.cv.stroke(c, 14.0, 0.8, white(0.14));
            for (x, s, a) in [(c.x + 28.0, "prev", "back"), (c.x + 64.0, if self.paused || self.over { "play" } else { "pause" }, "play"), (c.x + 100.0, "next", "fwd")] {
                let r = Rect::new(x - 16.0, c.cy() - 16.0, 32.0, 32.0);
                let resp = ui.interact(sienna_kit::ui::hash_id(("p", a)), r);
                if resp.hovered {
                    ui.cv.fill(r, 16.0, white(0.14));
                }
                ui.cv.symbol(s, r.centered(19.0, 19.0), white(0.95), 1.0);
                if resp.clicked {
                    self.act(a, ui);
                }
            }
            let mut v = self.seek.unwrap_or((now / self.len.max(0.1)) as f32);
            let sl = Rect::new(c.x + 178.0, c.cy() - 11.0, (c.w - 370.0).max(60.0), 22.0);
            if ui.slider(sl, "seek", &mut v, 0.0, 1.0) {
                self.seek = Some(v);
            }
            let st = TextStyle::new(11.5, white(0.75)).tabular();
            ui.label(Rect::new(sl.x - 56.0, sl.y, 48.0, 22.0), &mmss(v as f64 * self.len), &st, Align::Right);
            ui.label(Rect::new(sl.right() + 8.0, sl.y, 48.0, 22.0), &mmss(self.len), &st, Align::Left);
            if let (Some(k), false) = (self.seek, ui.inp.down[0]) {
                self.seek = None;
                self.start(k as f64 * self.len);
            }
            ui.cv.symbol("speaker-low", Rect::new(c.right() - 128.0, c.cy() - 8.0, 16.0, 16.0), white(0.8), 1.1);
            if ui.slider(Rect::new(c.right() - 106.0, c.cy() - 11.0, 88.0, 22.0), "vol", &mut self.vol, 0.0, 1.0) {
                if let Some(p) = &self.player {
                    p.set_volume(self.vol);
                }
            }
            ui.repaint_in((2.6 - idle).max(0.05));
        }
        let resp = ui.interact(sienna_kit::ui::hash_id("pic"), Rect::new(0.0, 46.0, b.w, b.h - 46.0));
        if resp.double {
            ui.cmd(Cmd::Fullscreen);
        }
        ui.drag_area(bar);
    }
}

pub fn run(args: Vec<String>) -> Res {
    let mut list = vec![];
    let mut dirs = vec![sienna_kit::files::home().join("Videos")];
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                dirs.push(p);
            } else if icons::for_file(&p, false) == "file-video" {
                list.push(p);
            }
        }
    }
    list.sort();
    let mut o = client::WindowOptions::new("sienna-video", "Videos", 900, 560);
    o.min = (480, 300);
    o.lights = (20, 23);
    client::run(o, |waker| {
        let mut v = Video { path: None, list, w: 0, h: 0, fps: 25.0, len: 0.0, sound: false, dev: None, player: None, kids: vec![], frames: None, next: None, pic: None, base: 0.0, clock: None, kept: 0.0, paused: false, over: false, vol: 1.0, seek: None, moved: ((0.0, 0.0), 0.0), err: None, waker };
        if let Some(p) = args.first().map(PathBuf::from).filter(|p| p.is_file()) {
            v.load(p);
        }
        v
    })
}
