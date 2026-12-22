//! The menu bar: Sienna menu, the front app's menus, and status icons.

use super::{Act, MenuOwner, Panel, BAR_H};
use crate::state::Sienna;
use sienna_kit::{text, Align, Color, Menu, MenuItem as M, Rect, TextStyle};

#[derive(Default)]
pub struct Bar {
    pub panel: Panel,
    pub dirty: bool,
    /// Menu titles and where they are.
    titles: Vec<(Rect, usize)>,
    pub clock: String,
}

impl Sienna {
    pub fn front_app(&self) -> Option<(u64, String, String)> {
        let w = self.focus.and_then(|f| self.win(f)).filter(|w| w.visible())?;
        Some((w.id, w.name(), w.group()))
    }

    /// Every menu in the bar, left to right.
    pub fn bar_menus(&self) -> Vec<Menu> {
        let mut out = vec![Menu::new(
            "",
            vec![
                M::new("about", "About Sienna"),
                M::sep(),
                M::new("settings", "System Settings…"),
                M::new("store", "App Store…"),
                M::sep(),
                M::key("running", "Running Apps…", "Ctrl+Shift+Esc"),
                M::sep(),
                M::new("sleep", "Sleep"),
                M::new("restart", "Restart…"),
                M::new("off", "Shut Down…"),
                M::sep(),
                M::key("lock", "Lock Screen", "Win+L"),
                M::new("logout", "Log Out…"),
            ],
        )];
        if crate::system::on_pc() {
            // Running directly on the PC, next to Windows.
            let i = &mut out[0].items;
            if let Some(n) = i.iter().position(|m| m.id == "restart") {
                i.insert(n, M::new("windows", "Swap to Windows…"));
            }
        }
        let Some((id, name, group)) = self.front_app() else {
            out.push(Menu::new(
                "Files",
                vec![M::new("launch:sienna-files", "New Files Window"), M::sep(), M::new("trash.empty", "Empty Bin…"), M::sep(), M::new("settings", "System Settings…")],
            ));
            out.push(Menu::new(
                "Go",
                vec![
                    M::new("go:", "Home").icon("house"),
                    M::new("go:Desktop", "Desktop").icon("desktop"),
                    M::new("go:Documents", "Documents").icon("doc"),
                    M::new("go:Downloads", "Downloads").icon("download"),
                    M::new("go:Pictures", "Pictures").icon("photo"),
                    M::new("go:Music", "Music").icon("note"),
                ],
            ));
            out.push(Menu::new("Window", vec![M::key("mission", "Mission Control", "F3"), M::key("pad", "Launchpad", "F4")]));
            return out;
        };
        out.push(Menu::new(
            &name,
            vec![
                M::new("app.about", &format!("About {name}")),
                M::sep(),
                M::key("app.hide", &format!("Hide {name}"), "Win+H"),
                M::new("app.hide-others", "Hide Others"),
                M::new("app.show-all", "Show All"),
                M::sep(),
                M::key("app.quit", &format!("Quit {name}"), "Win+Q"),
            ],
        ));
        let w = self.win(id).unwrap();
        if w.menus.is_empty() {
            out.push(Menu::new("File", vec![M::new("app.new", "New Window"), M::sep(), M::key("win.close", "Close Window", "Win+W")]));
            if self.sienna_handle(id).is_none() {
                out.push(Menu::edit());
            }
        } else {
            out.extend(w.menus.iter().cloned());
        }
        let mut wm = vec![
            M::key("win.min", "Minimise", "Win+M"),
            M::key("win.zoom", if w.maximized || w.tiled { "Restore Size" } else { "Fill Screen" }, "Win+Up"),
            M::key("win.full", if w.fullscreen { "Exit Full Screen" } else { "Enter Full Screen" }, "Win+Ctrl+F"),
            M::sep(),
            M::key("win.left", "Tile Left", "Win+Left"),
            M::key("win.right", "Tile Right", "Win+Right"),
            M::sep(),
            M::key("mission", "Mission Control", "F3"),
        ];
        let mine: Vec<_> = self.wins.iter().filter(|x| x.mapped && !x.gone && x.group() == group).collect();
        if !mine.is_empty() {
            wm.push(M::sep());
            for x in mine {
                let t = if x.title.is_empty() { name.clone() } else { x.title.clone() };
                let t: String = if t.chars().count() > 48 { t.chars().take(46).collect::<String>() + "…" } else { t };
                wm.push(M::new(&format!("win.focus:{}", x.id), &t).check(x.id == id));
            }
        }
        out.push(Menu::new("Window", wm));
        out
    }

    pub fn open_bar_menu(&mut self, i: usize) {
        let n = self.ui.bar.titles.len();
        if n == 0 {
            return;
        }
        let i = if i == usize::MAX { n - 1 } else { i % n };
        let Some(m) = self.bar_menus().into_iter().nth(i) else { return };
        let r = self.ui.bar.titles[i].0;
        self.open_menu(MenuOwner::Bar(i), r.x, BAR_H, 0.0, m.items);
    }

    pub fn paint_bar(&mut self, acts: &mut Vec<Act>) {
        let now = clock_text(&self.settings);
        if now != self.ui.bar.clock {
            self.ui.bar.clock = now.clone();
            self.ui.bar.panel.dirty = true;
            // The calendar and clock icons in the dock change with the time.
            self.ui.dock.dirty = true;
        }
        if std::mem::take(&mut self.ui.bar.dirty) {
            self.ui.bar.panel.dirty = true;
        }
        self.ui.bar.panel.rect = Rect::new(0.0, 0.0, self.size.0, BAR_H);
        if !self.ui.bar.panel.due() {
            return;
        }
        let menus = self.bar_menus();
        let open = match &self.ui.menus {
            Some(m) => match m.owner {
                MenuOwner::Bar(i) => Some(i),
                _ => None,
            },
            None => None,
        };
        let th = self.theme();
        let (scale, time) = (self.scale, self.time());
        let (muted, vol, dnd) = (self.settings.muted, self.settings.volume, self.settings.do_not_disturb);
        let net = crate::system::network();
        let battery = crate::system::battery();
        let unread = self.ui.notes.unread;
        let back = self.in_background().len();
        // White or black text, whichever reads better on the wallpaper.
        let light_text = th.dark || self.ui.desk.top_luma < 0.42;
        let fg = if light_text { Color::white(0.96) } else { Color::black(0.86) };
        let mut titles = vec![];
        let mut want = None;
        let mut p = std::mem::take(&mut self.ui.bar.panel);
        p.paint(th, scale, time, |ui| {
            let b = ui.bounds();
            let tint = if th.dark { Color::black(0.30) } else if light_text { Color::black(0.10) } else { Color::white(0.34) };
            ui.cv.rect(b, tint);
            let hl = if light_text { Color::white(0.20) } else { Color::black(0.10) };
            let mut x = 8.0;
            for (i, m) in menus.iter().enumerate() {
                let st = TextStyle::new(13.5, fg).weight(if i == 1 { 700 } else { 500 });
                let w = if i == 0 { 34.0 } else { text::width(&m.title, &st) + 20.0 };
                if x + w > b.w * 0.62 {
                    break;
                }
                let r = Rect::new(x, 2.0, w, BAR_H - 4.0);
                if open == Some(i) {
                    ui.cv.fill(r, 5.0, hl);
                }
                if i == 0 {
                    ui.cv.symbol("logo", r.centered(18.0, 18.0), fg, 1.0);
                } else {
                    ui.cv.text(r, &m.title, &st, Align::Center);
                }
                let hit = Rect::new(x, 0.0, w, BAR_H);
                if ui.hovering(hit) {
                    if ui.inp.pressed[0] {
                        want = Some(if open == Some(i) { None } else { Some(i) });
                    } else if open.is_some() && open != Some(i) {
                        want = Some(Some(i));
                    }
                }
                titles.push((r, i));
                x += w;
            }

            // Status area, right to left.
            let mut x = b.w - 10.0;
            let st = TextStyle::new(13.5, fg).weight(500).tabular();
            let w = text::width(&now, &st) + 14.0;
            let r = Rect::new(x - w, 2.0, w, BAR_H - 4.0);
            let mut item = |ui: &mut sienna_kit::Ui, r: Rect| -> bool {
                let h = ui.hovering(Rect::new(r.x, 0.0, r.w, BAR_H));
                if h {
                    ui.cv.fill(r, 5.0, hl.fade(0.7));
                }
                h && ui.inp.pressed[0]
            };
            if item(ui, r) {
                acts.push(Act::Run(vec!["@center".into()]));
            }
            ui.cv.text(r, &now, &st, Align::Center);
            if unread > 0 {
                ui.cv.circle(r.x + 2.0, 8.0, 3.0, th.accent);
            }
            x -= w + 4.0;
            let mut icon = |ui: &mut sienna_kit::Ui, name: &str, act: &str, x: &mut f32| {
                let r = Rect::new(*x - 30.0, 2.0, 30.0, BAR_H - 4.0);
                if item(ui, r) {
                    acts.push(Act::Run(vec![act.into()]));
                }
                ui.cv.symbol(name, r.centered(17.0, 17.0), fg, 1.15);
                *x -= 32.0;
            };
            // Two sliders stand for Control Center.
            let rx = x;
            icon(ui, "", "@control", &mut x);
            for (i, k) in [0.72f32, 0.28].iter().enumerate() {
                let y = 10.4 + i as f32 * 7.2;
                ui.cv.stroke(Rect::new(rx - 23.5, y - 2.9, 17.0, 5.8), 2.9, 1.3, fg);
                ui.cv.circle(rx - 23.5 + 17.0 * k, y, 2.3, fg);
            }
            icon(ui, "search", "@search", &mut x);
            if let Some((pct, charging)) = battery {
                let r = Rect::new(x - 32.0, 2.0, 32.0, BAR_H - 4.0);
                let bb = r.centered(23.0, 11.0);
                ui.cv.stroke(bb, 3.2, 1.1, fg.fade(0.75));
                ui.cv.fill(Rect::new(bb.right() + 1.0, bb.cy() - 2.0, 1.6, 4.0), 0.8, fg.fade(0.75));
                let c = if charging { th.green } else if pct < 15 { th.red } else { fg };
                ui.cv.fill(Rect::new(bb.x + 2.0, bb.y + 2.0, (bb.w - 4.0) * pct as f32 / 100.0, bb.h - 4.0), 1.8, c);
                x -= 36.0;
            }
            icon(ui, match net { crate::system::Net::Wifi => "wifi", crate::system::Net::Wired => "globe", crate::system::Net::Off => "xmark" }, "@network", &mut x);
            icon(ui, if muted || vol == 0 { "speaker-off" } else if vol < 40 { "speaker-low" } else { "speaker" }, "@control", &mut x);
            if dnd {
                icon(ui, "moon", "@control", &mut x);
            }
            // Only there while something runs without a window.
            if back > 0 {
                let rx = x;
                icon(ui, "apps", "@running", &mut x);
                let c = Rect::new(rx - 14.0, 3.0, 13.0, 13.0);
                ui.cv.circle(c.cx(), c.cy(), 6.5, th.accent);
                ui.cv.text(c, &back.min(9).to_string(), &TextStyle::new(9.5, Color::WHITE).bold(), Align::Center);
            }
        });
        self.ui.bar.panel = p;
        self.ui.bar.titles = titles;
        match want {
            Some(Some(i)) => self.open_bar_menu(i),
            Some(None) => self.close_menus(),
            None => {}
        }
        // Status icons use small internal commands; turn them into panels here.
        let mut rest = vec![];
        for a in acts.drain(..) {
            match a {
                Act::Run(c) if c.len() == 1 && c[0].starts_with('@') => match c[0].as_str() {
                    "@center" => self.toggle_center(),
                    "@control" => self.toggle_control(),
                    "@running" => self.toggle_running(),
                    "@search" => rest.push(Act::Search),
                    "@network" => rest.push(Act::Settings("network")),
                    _ => {}
                },
                a => rest.push(a),
            }
        }
        *acts = rest;
    }

    /// Carries out a menu choice.
    pub fn menu_chosen(&mut self, owner: MenuOwner, id: &str) {
        match owner {
            MenuOwner::Client(_) => {}
            MenuOwner::Window(w) => self.window_action(w, id),
            MenuOwner::Dock(app) => self.dock_menu(&app, id),
            MenuOwner::Pad(app) => match id {
                "open" => self.act(super::Act::Activate(app)),
                "edit" => self.edit_pad(),
                _ => self.dock_menu(&app, id),
            },
            MenuOwner::DockWindow(w) => match id {
                "open" => self.restore(w),
                "close" => self.close_window(w),
                _ => {}
            },
            MenuOwner::Trash => match id {
                "open" => self.launch("sienna-files", &["trash:".into()]),
                "empty" => self.confirm_empty_trash(),
                _ => {}
            },
            MenuOwner::Desktop | MenuOwner::DesktopFile(_) => self.desk_menu(&owner, id),
            MenuOwner::Bar(_) => self.bar_choice(id),
        }
    }

    fn bar_choice(&mut self, id: &str) {
        let front = self.front_app();
        if let Some(app) = id.strip_prefix("launch:") {
            return self.launch(app, &[]);
        }
        if let Some(d) = id.strip_prefix("go:") {
            let home = std::env::var("HOME").unwrap_or_default();
            return self.launch("sienna-files", &[format!("{home}/{d}").trim_end_matches('/').to_string()]);
        }
        if let Some(w) = id.strip_prefix("win.focus:").and_then(|w| w.parse().ok()) {
            return self.focus_window(w);
        }
        match id {
            "about" => self.show_about(),
            "settings" => self.activate_app("sienna-settings"),
            "store" => self.activate_app("sienna-store"),
            "running" => self.toggle_running(),
            "sleep" => self.power("sleep"),
            "lock" => self.lock(),
            "restart" | "off" | "logout" | "windows" => self.confirm_power(match id {
                "restart" => "restart",
                "windows" => "windows",
                "off" => "off",
                _ => "logout",
            }),
            "mission" => self.toggle_mission(),
            "pad" => self.toggle_pad(),
            "trash.empty" => self.confirm_empty_trash(),
            _ => {
                let Some((w, name, group)) = front else { return };
                match id {
                    "app.about" => self.show_app_about(w, &name),
                    "app.hide" => self.hide_app(&group),
                    "app.hide-others" => {
                        let others: Vec<u64> = self.wins.iter().filter(|x| x.visible() && x.group() != group).map(|x| x.id).collect();
                        for o in others {
                            self.minimize(o);
                        }
                    }
                    "app.show-all" => {
                        let min: Vec<u64> = self.wins.iter().filter(|x| x.minimized).map(|x| x.id).collect();
                        for m in min {
                            self.restore(m);
                        }
                    }
                    "app.quit" => self.quit_app(&group),
                    "app.new" => self.launch(&group, &[]),
                    "win.close" => self.close_window(w),
                    "win.min" => self.minimize(w),
                    _ if id.starts_with("win.") => self.window_action(w, &id[4..]),
                    _ => {
                        if let Some(h) = self.sienna_handle(w) {
                            h.menu_action(id.to_string());
                        } else {
                            self.type_shortcut(id);
                        }
                    }
                }
            }
        }
    }

    /// For apps that don't share their menus: press the usual keys for them.
    fn type_shortcut(&mut self, id: &str) {
        use smithay::backend::input::{KeyState, Keycode};
        let (k, shift) = match id {
            "edit.undo" => (52, false),
            "edit.redo" => (52, true),
            "edit.cut" => (53, false),
            "edit.copy" => (54, false),
            "edit.paste" => (55, false),
            "edit.select-all" => (38, false),
            _ => return,
        };
        let mut keys = vec![37u32];
        if shift {
            keys.push(50);
        }
        keys.push(k);
        for c in &keys {
            self.on_key(Keycode::new(*c), KeyState::Pressed);
        }
        for c in keys.iter().rev() {
            self.on_key(Keycode::new(*c), KeyState::Released);
        }
    }
}

pub fn clock_text(s: &sienna_kit::Settings) -> String {
    let now = chrono::Local::now();
    let mut f = String::new();
    if s.clock_date {
        f += "%a %-d %b  ";
    }
    f += match (s.clock_24h, s.clock_seconds) {
        (true, true) => "%H:%M:%S",
        (true, false) => "%H:%M",
        (false, true) => "%-I:%M:%S %p",
        (false, false) => "%-I:%M %p",
    };
    now.format(&f).to_string()
}
