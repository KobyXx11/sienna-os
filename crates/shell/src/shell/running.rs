//! Everything that's running, with and without a window, and closing it.
//!
//! Apps are started with a mark (`SIENNA_APP`) that all their helper programs
//! inherit. That tells which processes belong to an app, also after its last
//! window is closed.

use super::{card, Act, Panel, BAR_H};
use crate::state::Sienna;
use crate::system::BusMsg;
use sienna_kit::{files::human_size, icons, Align, Color, Look, Rect, TextStyle};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// An app's processes.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Procs {
    pub id: String,
    pub pids: Vec<i32>,
    /// Memory that only it uses, in bytes.
    pub memory: u64,
}

#[derive(Default)]
pub struct Running {
    pub panel: Option<Panel>,
    pub apps: Vec<Procs>,
    looked: Option<Instant>,
    /// Apps on their way out, since when.
    closing: HashMap<String, Instant>,
}

/// Wine's own services, which any Windows program brings along. They leave by
/// themselves a little after the last program.
const WINE: &[&str] = &["wineserver", "services.exe", "winedevice.exe", "plugplay.exe", "svchost.exe", "explorer.exe", "rpcss.exe", "conhost.exe", "start.exe", "wineboot.exe", "winemenubuilder.exe", "tabtip.exe", "wine", "wine64", "wine-preloader", "wine64-preloader"];

struct Proc {
    pid: i32,
    parent: i32,
    mark: Option<String>,
    memory: u64,
    service: bool,
}

/// The program's own name out of a command line, Linux or Windows.
fn base(cmd: &[u8]) -> String {
    let first = cmd.split(|b| *b == 0).next().unwrap_or(&[]);
    String::from_utf8_lossy(first).rsplit(['/', '\\']).next().unwrap_or("").to_lowercase()
}

/// Every app that has a process of this user's.
fn scan() -> Vec<Procs> {
    let me = unsafe { libc::getuid() };
    let page = 4096;
    let mut all: Vec<Proc> = vec![];
    for e in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        use std::os::unix::fs::MetadataExt;
        let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<i32>().ok()) else { continue };
        let p = e.path();
        if !std::fs::metadata(&p).is_ok_and(|m| m.uid() == me || m.uid() == 0) {
            continue;
        }
        let Ok(stat) = std::fs::read_to_string(p.join("stat")) else { continue };
        // The name is in brackets and can have anything in it, even brackets.
        let mut rest = stat.rsplit_once(')').map_or("", |x| x.1).split_whitespace();
        let (state, parent) = (rest.next().unwrap_or("Z"), rest.next().and_then(|v| v.parse().ok()).unwrap_or(0));
        if state == "Z" {
            continue;
        }
        let env = std::fs::read(p.join("environ")).ok();
        let mark = env.as_ref().and_then(|e| e.split(|b| *b == 0).find_map(|v| v.strip_prefix(b"SIENNA_APP=".as_slice()))).map(|v| String::from_utf8_lossy(v).into_owned());
        let cmd = std::fs::read(p.join("cmdline")).unwrap_or_default();
        let statm: Vec<u64> = std::fs::read_to_string(p.join("statm")).unwrap_or_default().split_whitespace().filter_map(|v| v.parse().ok()).collect();
        let memory = statm.get(1).unwrap_or(&0).saturating_sub(*statm.get(2).unwrap_or(&0)) * page;
        all.push(Proc { pid, parent, mark, memory, service: WINE.contains(&base(&cmd).as_str()) });
    }
    group(&all)
}

fn group(all: &[Proc]) -> Vec<Procs> {
    let at: HashMap<i32, &Proc> = all.iter().map(|p| (p.pid, p)).collect();
    let mut out: Vec<Procs> = vec![];
    let mut busy: Vec<String> = vec![];
    for p in all {
        // Locked-down helpers don't show their mark, but their parents do.
        let (mut q, mut steps) = (p, 0);
        while q.mark.is_none() && steps < 12 {
            let Some(up) = at.get(&q.parent).filter(|_| q.parent > 1) else { break };
            q = up;
            steps += 1;
        }
        let Some(id) = q.mark.clone().filter(|m| !m.is_empty()) else { continue };
        if !p.service && !busy.contains(&id) {
            busy.push(id.clone());
        }
        let g = match out.iter_mut().find(|g| g.id == id) {
            Some(g) => g,
            None => {
                out.push(Procs { id, ..Default::default() });
                out.last_mut().unwrap()
            }
        };
        g.memory += p.memory;
        if !p.service {
            g.pids.push(p.pid);
        }
    }
    out.retain(|g| busy.contains(&g.id));
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

/// Asks programs to stop, and after a while makes them.
fn end(pids: Vec<i32>, tell: Option<smithay::reexports::calloop::channel::Sender<BusMsg>>) {
    std::thread::spawn(move || {
        let alive = |p: &i32| std::fs::read_to_string(format!("/proc/{p}/stat")).is_ok_and(|s| s.rsplit_once(')').is_some_and(|x| !x.1.trim_start().starts_with('Z')));
        for sig in [libc::SIGTERM, libc::SIGKILL] {
            for p in pids.iter().filter(|p| alive(p)) {
                unsafe { libc::kill(*p, sig) };
            }
            let t = Instant::now();
            while pids.iter().any(alive) && t.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        if let Some(t) = tell {
            let _ = t.send(BusMsg::Running(scan()));
        }
    });
}

/// One line in the list.
struct Row {
    id: String,
    name: String,
    icon: String,
    windows: usize,
    memory: u64,
    closing: Option<Instant>,
}

const W: f32 = 330.0;
const ROW: f32 = 46.0;

impl Sienna {
    /// Looks at what's running, on the side. Often while the list is open.
    pub fn check_running(&mut self) {
        let every = if self.ui.running.panel.is_some() || !self.ui.running.closing.is_empty() { 1000 } else { 5000 };
        if self.ui.running.looked.is_some_and(|t| t.elapsed() < Duration::from_millis(every)) {
            return self.finish_closing();
        }
        self.ui.running.looked = Some(Instant::now());
        if let Some(tell) = self.tell.clone() {
            std::thread::spawn(move || {
                let _ = tell.send(BusMsg::Running(scan()));
            });
        }
        self.finish_closing();
    }

    pub fn running_now(&mut self, apps: Vec<Procs>) {
        let ids = |v: &[Procs]| v.iter().map(|p| p.id.clone()).collect::<Vec<_>>();
        let changed = ids(&self.ui.running.apps) != ids(&apps);
        self.ui.running.apps = apps;
        if changed {
            self.ui.dock.items_dirty = true;
            self.ui.dock.dirty = true;
            self.ui.bar.dirty = true;
        }
        if let Some(p) = &mut self.ui.running.panel {
            p.dirty = true;
        }
        if changed || self.ui.running.panel.is_some() {
            self.redraw = true;
        }
    }

    fn has_window(&self, id: &str) -> bool {
        self.wins.iter().any(|w| w.mapped && !w.gone && w.group() == id)
    }

    /// Apps that go on without a window. Sienna's own never do that for long.
    pub fn in_background(&self) -> Vec<Procs> {
        self.ui.running.apps.iter().filter(|p| !p.id.starts_with("sienna-") && p.id != "claude" && !self.has_window(&p.id)).cloned().collect()
    }

    /// Closes an app for good: its windows first, so it can save things or ask,
    /// and then whatever stays behind without one.
    pub fn quit_app(&mut self, group: &str) {
        let ids: Vec<u64> = self.wins.iter().filter(|w| w.mapped && !w.gone && w.group() == group).map(|w| w.id).collect();
        for i in ids {
            self.close_window(i);
        }
        self.ui.running.closing.insert(group.into(), Instant::now());
        self.ui.running.looked = None;
        self.queue_redraw();
    }

    fn finish_closing(&mut self) {
        if self.ui.running.closing.is_empty() {
            return;
        }
        let mut done = vec![];
        let mut stop = vec![];
        for (id, since) in &self.ui.running.closing {
            let t = since.elapsed().as_secs_f32();
            let p = self.ui.running.apps.iter().find(|p| p.id == *id);
            match (self.has_window(id), p) {
                // Perhaps it's asking whether to save something. After a while
                // the list offers to force it.
                (true, _) if t > 40.0 => done.push(id.clone()),
                (true, _) => {}
                (false, None) if t > 1.5 => done.push(id.clone()),
                (false, Some(p)) if t > 1.5 => {
                    stop.extend(p.pids.iter().copied());
                    done.push(id.clone());
                }
                _ => {}
            }
        }
        for d in &done {
            self.ui.running.closing.remove(d);
        }
        if !stop.is_empty() {
            end(stop, self.tell.clone());
        }
        if !done.is_empty() {
            self.ui.running.looked = None;
            if let Some(p) = &mut self.ui.running.panel {
                p.dirty = true;
            }
        }
    }

    /// Stops an app that doesn't answer. What wasn't saved is lost.
    pub fn force_quit(&mut self, id: &str) {
        use smithay::reexports::wayland_server::Resource;
        let mut pids: Vec<i32> = self.ui.running.apps.iter().filter(|p| p.id == id).flat_map(|p| p.pids.clone()).collect();
        for w in self.wins.iter().filter(|w| w.mapped && w.group() == id) {
            let pid = w.toplevel.wl_surface().client().and_then(|c| c.get_credentials(&self.dh).ok()).map(|c| c.pid);
            // Old-style (X11) windows all come through one program that others need too.
            let shared = |p: i32| std::fs::read(format!("/proc/{p}/cmdline")).is_ok_and(|c| base(&c).starts_with("xwayland"));
            pids.extend(pid.filter(|p| !pids.contains(p) && !shared(*p)));
        }
        self.ui.running.closing.remove(id);
        for p in &pids {
            unsafe { libc::kill(*p, libc::SIGKILL) };
        }
        end(pids, self.tell.clone());
        self.queue_redraw();
    }

    pub fn toggle_running(&mut self) {
        if self.ui.running.panel.take().is_none() {
            self.close_menus();
            self.ui.control = None;
            self.ui.notes.center = None;
            self.ui.running.panel = Some(Panel::at(Rect::new(self.size.0 - W - 10.0, BAR_H + 7.0, W, 200.0)));
            self.ui.running.looked = None;
            self.check_running();
        }
        self.ui.bar.dirty = true;
        self.queue_redraw();
    }

    fn running_rows(&self) -> (Vec<Row>, Vec<Row>) {
        let mut open: Vec<Row> = vec![];
        for w in self.wins.iter().filter(|w| w.mapped && !w.gone && !w.question()) {
            let id = w.group();
            if let Some(r) = open.iter_mut().find(|r| r.id == id) {
                r.windows += 1;
                continue;
            }
            let memory = self.ui.running.apps.iter().find(|p| p.id == id).map_or(0, |p| p.memory);
            open.push(Row { name: w.name(), icon: w.icon(), windows: 1, memory, closing: self.ui.running.closing.get(&id).copied(), id });
        }
        let back = self
            .in_background()
            .into_iter()
            .map(|p| {
                let a = self.apps.iter().find(|a| a.id == p.id);
                // Programs opened straight from their file: "exe:Setup.exe".
                let file = p.id.strip_prefix("exe:");
                Row {
                    name: a.map(|a| a.name.clone()).or(file.map(String::from)).unwrap_or_else(|| p.id.clone()),
                    icon: a.map(|a| a.icon.clone()).filter(|i| !i.is_empty()).unwrap_or_else(|| if file.is_some() { "sienna-winapps".into() } else { "file-app".into() }),
                    windows: 0,
                    memory: p.memory,
                    closing: self.ui.running.closing.get(&p.id).copied(),
                    id: p.id,
                }
            })
            .collect();
        (open, back)
    }

    pub fn paint_running(&mut self, acts: &mut Vec<Act>) {
        let Some(mut p) = self.ui.running.panel.take() else { return };
        if !p.due() {
            self.ui.running.panel = Some(p);
            return;
        }
        let th = self.theme();
        let (scale, time) = (self.scale, self.time());
        let (open, back) = self.running_rows();
        let list = |v: &[Row]| 28.0 + if v.is_empty() { 26.0 } else { v.len() as f32 * ROW };
        let inner = list(&open) + 8.0 + list(&back);
        let h = (50.0 + inner + 56.0).min(self.size.1 - BAR_H - 110.0);
        p.rect.h = h;
        p.paint(th, scale, time, |ui| {
            let b = ui.bounds();
            card(ui.cv, &th, b, 20.0);
            ui.cv.text(Rect::new(18.0, 12.0, b.w - 36.0, 26.0), "Running Apps", &TextStyle::new(16.0, th.text).semibold(), Align::Left);
            let body = Rect::new(8.0, 46.0, b.w - 16.0, h - 46.0 - 52.0);
            ui.scroll(body, "running", inner, |ui, v| {
                let mut y = 0.0;
                for (title, rows, none) in [("Open", &open, "No windows are open."), ("In the background", &back, "Nothing is running without a window.")] {
                    ui.cv.text(Rect::new(10.0, y, v.w - 20.0, 24.0), title, &TextStyle::new(12.0, th.text2).semibold(), Align::Left);
                    y += 28.0;
                    if rows.is_empty() {
                        ui.cv.text(Rect::new(10.0, y - 4.0, v.w - 20.0, 22.0), none, &TextStyle::new(12.5, th.text2), Align::Left);
                        y += 26.0;
                    }
                    for r in rows {
                        let q = Rect::new(0.0, y, v.w, ROW);
                        y += ROW;
                        row(ui, &th, q, r, scale, acts);
                    }
                    y += 8.0;
                }
            });
            let f = Rect::new(18.0, h - 42.0, b.w - 36.0, 28.0);
            if ui.button_look(Rect::new(f.x, f.y, 168.0, f.h), "Close All in Background", Look::Primary, back.iter().any(|r| r.closing.is_none())) {
                acts.extend(back.iter().map(|r| Act::Quit(r.id.clone())));
            }
            if ui.button(Rect::new(f.right() - 118.0, f.y, 118.0, f.h), "Activity Monitor") {
                acts.push(Act::ClosePanels);
                acts.push(Act::Activate("sienna-activity".into()));
            }
        });
        self.ui.running.panel = Some(p);
    }
}

fn row(ui: &mut sienna_kit::Ui, th: &sienna_kit::Theme, q: Rect, r: &Row, scale: f64, acts: &mut Vec<Act>) {
    let stuck = r.closing.is_some_and(|t| t.elapsed().as_secs_f32() > 6.0);
    let b = if stuck { Rect::new(q.right() - 92.0, q.cy() - 13.0, 84.0, 26.0) } else { Rect::new(q.right() - 34.0, q.cy() - 13.0, 26.0, 26.0) };
    // The button comes first, as it's on top of the line.
    if stuck {
        if ui.button_look(b, "Force Quit", Look::Danger, true) {
            acts.push(Act::Force(r.id.clone()));
        }
    } else if r.closing.is_some() {
        ui.spinner(b.centered(18.0, 18.0));
        ui.repaint_in(0.1);
    } else {
        let x = ui.interact(sienna_kit::ui::hash_id(("quit", &r.id)), b);
        ui.cv.circle(b.cx(), b.cy(), 11.0, if x.hovered { th.red } else if th.dark { Color::white(0.14) } else { Color::black(0.09) });
        ui.cv.symbol("xmark", b.inset(8.0), if x.hovered { Color::WHITE } else { th.text }, 2.0);
        if x.clicked {
            acts.push(Act::Quit(r.id.clone()));
        }
    }
    let resp = ui.interact(sienna_kit::ui::hash_id(("run", &r.id)), Rect::new(q.x, q.y, b.x - q.x - 4.0, q.h));
    if resp.hovered {
        ui.cv.fill(Rect::new(q.x, q.y + 1.0, q.w, q.h - 2.0), 10.0, th.hover);
    }
    if resp.clicked && !r.id.starts_with("exe:") {
        acts.push(Act::ClosePanels);
        acts.push(Act::Activate(r.id.clone()));
    }
    ui.cv.image(&icons::icon(&r.icon, (30.0 * scale) as u32), Rect::new(q.x + 10.0, q.cy() - 15.0, 30.0, 30.0), 0.0, 1.0);
    let w = b.x - q.x - 60.0;
    ui.cv.text(Rect::new(q.x + 50.0, q.y + 6.0, w, 18.0), &r.name, &TextStyle::new(13.5, th.text).medium(), Align::Left);
    let mut t = match (stuck, r.closing.is_some(), r.windows) {
        (true, ..) => "Not answering".to_string(),
        (_, true, _) => "Closing…".to_string(),
        (.., 0) => "No window".to_string(),
        (.., 1) => "1 window".to_string(),
        (.., n) => format!("{n} windows"),
    };
    if r.memory > 0 && r.closing.is_none() {
        t += &format!(" · {}", human_size(r.memory));
    }
    ui.cv.text(Rect::new(q.x + 50.0, q.y + 23.0, w, 16.0), &t, &TextStyle::new(11.5, th.text2), Align::Left);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pid: i32, parent: i32, mark: Option<&str>, service: bool) -> Proc {
        Proc { pid, parent, mark: mark.map(String::from), memory: 10, service }
    }

    #[test]
    fn processes_belong_to_the_app_that_started_them() {
        let all = [
            p(10, 1, Some("discord"), false),
            p(11, 10, None, false), // locked down, so its mark can't be read
            p(12, 11, None, false),
            p(20, 1, None, false), // the system's own
            p(30, 1, Some("steam-win"), false),
            p(31, 30, Some("steam-win"), true),
            p(41, 1, Some("closed-win"), true), // only Wine's services are left
            p(50, 51, None, false), // each other's parents: must not hang
            p(51, 50, None, false),
            p(60, 1, Some(""), false),
        ];
        let g = group(&all);
        assert_eq!(g.iter().map(|g| (g.id.as_str(), g.pids.clone(), g.memory)).collect::<Vec<_>>(), [("discord", vec![10, 11, 12], 30), ("steam-win", vec![30], 20)]);
    }

    #[test]
    fn names_of_programs() {
        assert_eq!(base(b"C:\\Program Files (x86)\\Steam\\Steam.exe\0-silent\0"), "steam.exe");
        assert_eq!(base(b"/usr/bin/wineserver\0"), "wineserver");
        assert_eq!(base(b""), "");
    }
}
