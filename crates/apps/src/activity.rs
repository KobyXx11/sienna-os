//! Activity Monitor: what's using the processor and memory.

use crate::{sys, Res};
use sienna_kit::{client, files::human_size, Align, Color, Look, Menu, MenuItem as M, Rect, TextStyle, Ui};
use std::collections::{HashMap, VecDeque};

#[derive(Clone)]
struct Proc {
    pid: i32,
    name: String,
    user: String,
    cpu: f32,
    mem: u64,
    threads: u32,
}

#[derive(Default)]
struct Totals {
    cpu: VecDeque<f32>,
    mem_used: u64,
    mem_all: u64,
    mem: VecDeque<f32>,
    rx: VecDeque<f32>,
    tx: VecDeque<f32>,
    rd: VecDeque<f32>,
    wr: VecDeque<f32>,
}

struct Act {
    procs: Vec<Proc>,
    old: HashMap<i32, u64>,
    old_cpu: (u64, u64),
    old_net: (u64, u64),
    old_disk: (u64, u64),
    at: f64,
    t: Totals,
    tab: usize,
    sort: usize,
    sel: Option<i32>,
    q: String,
    ask: Option<Proc>,
    users: HashMap<u32, String>,
    err: Option<String>,
}

fn push(q: &mut VecDeque<f32>, v: f32) {
    q.push_back(v);
    if q.len() > 90 {
        q.pop_front();
    }
}

impl Act {
    fn sample(&mut self, now: f64) {
        let dt = (now - self.at).max(0.2) as f32;
        let first = self.at == 0.0;
        self.at = now;
        let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) } as f32;
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as u64;
        let stat = sys::read("/proc/stat").unwrap_or_default();
        let v: Vec<u64> = stat.lines().next().unwrap_or("").split_whitespace().skip(1).filter_map(|x| x.parse().ok()).collect();
        let (all, idle) = (v.iter().take(8).sum::<u64>(), v.get(3).unwrap_or(&0) + v.get(4).unwrap_or(&0));
        let (da, di) = (all.saturating_sub(self.old_cpu.0), idle.saturating_sub(self.old_cpu.1));
        self.old_cpu = (all, idle);
        let mi = sys::read("/proc/meminfo").unwrap_or_default();
        let get = |k: &str| mi.lines().find(|l| l.starts_with(k)).and_then(|l| l.split_whitespace().nth(1)).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0) * 1024;
        self.t.mem_all = get("MemTotal:");
        self.t.mem_used = self.t.mem_all.saturating_sub(get("MemAvailable:"));
        let net = sys::read("/proc/net/dev").unwrap_or_default();
        let (mut rx, mut tx) = (0u64, 0u64);
        for l in net.lines().skip(2) {
            let Some((n, r)) = l.split_once(':') else { continue };
            if n.trim() == "lo" {
                continue;
            }
            let f: Vec<u64> = r.split_whitespace().filter_map(|x| x.parse().ok()).collect();
            rx += f.first().unwrap_or(&0);
            tx += f.get(8).unwrap_or(&0);
        }
        let (mut rd, mut wr) = (0u64, 0u64);
        for l in sys::read("/proc/diskstats").unwrap_or_default().lines() {
            let f: Vec<&str> = l.split_whitespace().collect();
            let n = f.get(2).copied().unwrap_or("");
            if std::path::Path::new(&format!("/sys/block/{n}/device")).exists() {
                rd += f.get(5).and_then(|x| x.parse::<u64>().ok()).unwrap_or(0) * 512;
                wr += f.get(9).and_then(|x| x.parse::<u64>().ok()).unwrap_or(0) * 512;
            }
        }
        if !first {
            push(&mut self.t.cpu, 1.0 - di as f32 / da.max(1) as f32);
            push(&mut self.t.mem, self.t.mem_used as f32 / self.t.mem_all.max(1) as f32);
            push(&mut self.t.rx, rx.saturating_sub(self.old_net.0) as f32 / dt);
            push(&mut self.t.tx, tx.saturating_sub(self.old_net.1) as f32 / dt);
            push(&mut self.t.rd, rd.saturating_sub(self.old_disk.0) as f32 / dt);
            push(&mut self.t.wr, wr.saturating_sub(self.old_disk.1) as f32 / dt);
        }
        self.old_net = (rx, tx);
        self.old_disk = (rd, wr);
        let mut old = HashMap::new();
        self.procs.clear();
        for e in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
            let Ok(pid) = e.file_name().to_string_lossy().parse::<i32>() else { continue };
            let Some(s) = sys::read(&format!("/proc/{pid}/stat")) else { continue };
            let Some(end) = s.rfind(')') else { continue };
            let f: Vec<&str> = s[end + 1..].split_whitespace().collect();
            let n = |i: usize| f.get(i).and_then(|x| x.parse::<u64>().ok()).unwrap_or(0);
            let ticks = n(11) + n(12);
            let mem = n(21) * page;
            if mem == 0 {
                continue; // part of the kernel
            }
            let cmd = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
            let mut parts = cmd.split(|b| *b == 0).map(|b| String::from_utf8_lossy(b).into_owned());
            let a0 = parts.next().unwrap_or_default();
            let mut name = a0.split(' ').next().unwrap_or("").rsplit(['/', '\\']).next().unwrap_or("").to_string();
            if name == "sienna-apps" {
                name = format!("Sienna {}", parts.next().unwrap_or_default());
            }
            if name.is_empty() {
                name = s[s.find('(').unwrap_or(0) + 1..end].to_string();
            }
            use std::os::unix::fs::MetadataExt;
            let uid = e.metadata().map(|m| m.uid()).unwrap_or(0);
            let was = self.old.get(&pid).copied();
            old.insert(pid, ticks);
            self.procs.push(Proc {
                pid,
                name,
                user: self.users.get(&uid).cloned().unwrap_or_else(|| uid.to_string()),
                cpu: was.map_or(0.0, |w| ticks.saturating_sub(w) as f32 / hz / dt * 100.0),
                mem,
                threads: n(17) as u32,
            });
        }
        self.old = old;
    }
    fn chart(&self, ui: &mut Ui, r: Rect, title: &str, val: &str, q: &VecDeque<f32>, max: Option<f32>, c: Color) {
        let th = ui.th;
        ui.group(r);
        ui.label(Rect::new(r.x + 12.0, r.y + 6.0, r.w - 24.0, 18.0), title, &TextStyle::new(11.5, th.text2).medium(), Align::Left);
        ui.label(Rect::new(r.x + 12.0, r.y + 6.0, r.w - 24.0, 18.0), val, &TextStyle::new(12.5, th.text).semibold().tabular(), Align::Right);
        let g = Rect::new(r.x + 10.0, r.y + 30.0, r.w - 20.0, r.h - 40.0);
        let m = max.unwrap_or_else(|| q.iter().copied().fold(1024.0, f32::max) * 1.15);
        let pts: Vec<(f32, f32)> = q.iter().enumerate().map(|(i, v)| (g.right() - (q.len() - 1 - i) as f32 * g.w / 89.0, g.bottom() - (v / m).clamp(0.0, 1.0) * g.h)).collect();
        ui.cv.rect(Rect::new(g.x, g.bottom(), g.w, 1.0), th.line);
        if pts.len() > 1 {
            let mut pb = tiny_skia::PathBuilder::new();
            pb.move_to(pts[0].0, g.bottom());
            for p in &pts {
                pb.line_to(p.0, p.1);
            }
            pb.line_to(g.right(), g.bottom());
            pb.close();
            if let Some(p) = pb.finish() {
                ui.cv.fill_path(&p, c.fade(0.20));
            }
            ui.cv.polyline(&pts, 1.8, c);
        }
    }
}

impl client::App for Act {
    fn menus(&self) -> Vec<Menu> {
        vec![Menu::new("Process", vec![M::new("quit", "Quit Process…").enable(self.sel.is_some())])]
    }
    fn ui(&mut self, ui: &mut Ui) {
        let now = ui.inp.time + 1.0;
        if self.at == 0.0 || now - self.at >= 1.5 {
            self.sample(now);
            if self.t.cpu.is_empty() {
                self.at = now - 1.0;
            }
        }
        ui.repaint_in((1.5 - (now - self.at)).max(0.1));
        for a in ui.take_menu() {
            if a == "quit" {
                self.ask = self.procs.iter().find(|p| Some(p.pid) == self.sel).cloned();
            }
        }
        let b = ui.bounds();
        let th = ui.th;
        let ask = self.ask.is_some();
        ui.enable(!ask, |ui| {
            ui.cv.rect(b, th.window);
            let bar = Rect::new(0.0, 0.0, b.w, 52.0);
            sys::toolbar(ui, bar);
            if ui.segmented(Rect::new(92.0, 12.0, 190.0, 28.0), "tab", &["CPU", "Memory"], &mut self.tab) {
                self.sort = if self.tab == 0 { 1 } else { 2 };
            }
            if ui.icon_toggle(Rect::new(294.0, 12.0, 32.0, 28.0), "xmark", false, self.sel.is_some()) {
                self.ask = self.procs.iter().find(|p| Some(p.pid) == self.sel).cloned();
            }
            ui.search(Rect::new(b.w - 212.0, 12.0, 198.0, 28.0), "q", &mut self.q, "Search");
            ui.drag_area(bar);
            let q = self.q.to_lowercase();
            let mut v: Vec<Proc> = self.procs.iter().filter(|p| q.is_empty() || p.name.to_lowercase().contains(&q) || p.pid.to_string() == q).cloned().collect();
            match self.sort {
                0 => v.sort_by_key(|p| p.name.to_lowercase()),
                2 => v.sort_by_key(|p| std::cmp::Reverse(p.mem)),
                3 => v.sort_by_key(|p| p.pid),
                _ => v.sort_by(|a, b| b.cpu.total_cmp(&a.cpu).then(b.mem.cmp(&a.mem))),
            }
            let foot = 112.0;
            let list = Rect::new(0.0, 52.0, b.w, b.h - 52.0 - foot - 12.0);
            ui.cv.rect(list, th.content);
            let cols = [(0.38, "Name", 0), (0.13, "CPU", 1), (0.16, "Memory", 2), (0.11, "Threads", 9), (0.10, "PID", 3), (0.12, "User", 9)];
            let mut x = 0.0;
            for (w, n, s) in cols {
                let r = Rect::new(x, 52.0, w * b.w, 26.0);
                ui.label(r.inset_xy(14.0, 0.0), n, &TextStyle::new(11.5, if self.sort == s { th.text } else { th.text2 }).medium(), if s == 0 { Align::Left } else { Align::Right });
                if s < 9 && ui.interact(sienna_kit::ui::hash_id(("h", n)), r).clicked {
                    self.sort = s;
                }
                x += w * b.w;
            }
            ui.hline(0.0, 78.0, b.w);
            ui.rows(Rect::new(0.0, 79.0, b.w, list.h - 27.0), "procs", v.len(), 24.0, |ui, i, r| {
                let p = &v[i];
                let on = self.sel == Some(p.pid);
                let k = r.inset_xy(6.0, 0.0);
                if on {
                    ui.cv.fill(k, 5.0, th.accent);
                } else if i % 2 == 1 {
                    ui.cv.fill(k, 5.0, th.content_alt);
                }
                let (c, c2) = if on { (Color::WHITE, Color::white(0.85)) } else { (th.text, th.text2) };
                let mut x = 0.0;
                for (n, (w, _, _)) in cols.iter().enumerate() {
                    let q = Rect::new(x, r.y, w * b.w, r.h).inset_xy(14.0, 0.0);
                    let t = match n {
                        0 => p.name.clone(),
                        1 => format!("{:.1}%", p.cpu),
                        2 => human_size(p.mem),
                        3 => p.threads.to_string(),
                        4 => p.pid.to_string(),
                        _ => p.user.clone(),
                    };
                    ui.label(q, &t, &TextStyle::new(12.5, if n < 3 { c } else { c2 }).tabular(), if n == 0 { Align::Left } else { Align::Right });
                    x += w * b.w;
                }
                if ui.interact(sienna_kit::ui::hash_id(("p", p.pid)), r).pressed {
                    self.sel = Some(p.pid);
                }
            });
            ui.hline(0.0, list.bottom(), b.w);
            let last = |q: &VecDeque<f32>| q.back().copied().unwrap_or(0.0);
            let r = Rect::new(12.0, b.h - foot, b.w - 24.0, foot - 12.0).cols(4, 10.0);
            self.chart(ui, r[0], "Processor", &format!("{:.0}%", last(&self.t.cpu) * 100.0), &self.t.cpu, Some(1.0), th.blue);
            self.chart(ui, r[1], "Memory", &format!("{} of {}", human_size(self.t.mem_used), human_size(self.t.mem_all)), &self.t.mem, Some(1.0), th.green);
            self.chart(ui, r[2], "Download", &format!("{}/s", human_size(last(&self.t.rx) as u64)), &self.t.rx, None, th.purple);
            self.chart(ui, r[3], "Disk", &format!("{}/s", human_size((last(&self.t.rd) + last(&self.t.wr)) as u64)), &self.t.wr, None, th.orange);
        });
        if let Some(p) = self.ask.clone() {
            ui.cv.rect(b, Color::black(0.22));
            let r = b.centered(420.0, 138.0);
            sys::sheet(ui, r);
            ui.label(Rect::new(r.x + 20.0, r.y + 16.0, r.w - 40.0, 24.0), &format!("Quit \"{}\"?", p.name), &TextStyle::new(14.5, th.text).semibold(), Align::Left);
            ui.label(Rect::new(r.x + 20.0, r.y + 42.0, r.w - 40.0, 20.0), "Force Quit stops it at once, and unsaved work is lost.", &TextStyle::new(12.5, th.text2), Align::Left);
            let y = r.bottom() - 44.0;
            let mut kill = None;
            if ui.button_look(Rect::new(r.x + 20.0, y, 100.0, 28.0), "Force Quit", Look::Danger, true) {
                kill = Some(libc::SIGKILL);
            }
            if ui.button(Rect::new(r.right() - 196.0, y, 84.0, 28.0), "Cancel") || ui.key_sym(sienna_kit::Sym::Escape) {
                self.ask = None;
            }
            if ui.primary(Rect::new(r.right() - 104.0, y, 84.0, 28.0), "Quit") {
                kill = Some(libc::SIGTERM);
            }
            if let Some(s) = kill {
                self.ask = None;
                if unsafe { libc::kill(p.pid, s) } != 0 {
                    self.err = Some(format!("\"{}\" belongs to the system, so it can't be quit from here.", p.name));
                    sys::notify("Couldn't quit that", self.err.as_deref().unwrap_or(""), "sienna-activity");
                }
                self.at = 0.1;
            }
        }
    }
}

pub fn run() -> Res {
    let users = sys::read("/etc/passwd").unwrap_or_default().lines().filter_map(|l| { let f: Vec<&str> = l.split(':').collect(); Some((f.get(2)?.parse().ok()?, f[0].to_string())) }).collect();
    let mut o = client::WindowOptions::new("sienna-activity", "Activity Monitor", 820, 580);
    o.min = (680, 380);
    o.lights = (20, 26);
    client::run(o, |_| Act { procs: vec![], old: HashMap::new(), old_cpu: (0, 0), old_net: (0, 0), old_disk: (0, 0), at: 0.0, t: Totals::default(), tab: 0, sort: 1, sel: None, q: String::new(), ask: None, users, err: None })
}
