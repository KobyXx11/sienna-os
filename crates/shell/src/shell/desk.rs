//! The desktop itself: wallpaper, files kept on it, and its menu.

use super::{Act, MenuOwner, Panel, BAR_H};
use crate::render::{Gfx, Layer};
use crate::state::Sienna;
use sienna_kit::{icons, text, wallpaper, Align, Color, Image, MenuItem as M, Rect, TextStyle};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};

/// The space each icon gets.
const CELL: (f32, f32) = (96.0, 100.0);
/// A column, counted from the right, and a row.
type Cell = (i32, i32);

pub struct Desk {
    pub panel: Panel,
    pub wall: Layer,
    pub wall_key: String,
    pub top_luma: f32,
    pub files: Vec<PathBuf>,
    pub selected: Vec<PathBuf>,
    /// Where icons were put by hand, by name. The rest fill the gaps.
    places: HashMap<String, Cell>,
    /// The folder that dragged files would go into.
    aim: Option<PathBuf>,
    /// Where a box to select with started, and what was selected before it.
    band: Option<((f32, f32), Vec<PathBuf>)>,
    incoming: Option<(String, Receiver<Image>)>,
    listed: Option<std::time::SystemTime>,
    painted: u64,
}

impl Default for Desk {
    fn default() -> Self {
        Self {
            panel: Panel::default(),
            wall: Layer::default(),
            wall_key: String::new(),
            top_luma: 0.5,
            files: vec![],
            selected: vec![],
            places: std::fs::read_to_string(places_file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default(),
            aim: None,
            band: None,
            incoming: None,
            listed: None,
            painted: 0,
        }
    }
}

impl Desk {
    pub fn aim_at(&mut self, f: Option<PathBuf>) {
        if self.aim != f {
            self.aim = f;
            self.panel.dirty = true;
        }
    }
}

fn places_file() -> PathBuf {
    sienna_kit::theme::config_dir().join("desktop.json")
}
fn name_of(p: &std::path::Path) -> String {
    p.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// Gives every name a cell. The ones with a place get that; the others fill
/// what's free, down from the top right corner.
fn layout(names: &[String], places: &HashMap<String, Cell>, size: Cell) -> Vec<Cell> {
    let mut out: Vec<Option<Cell>> = vec![None; names.len()];
    for (n, o) in names.iter().enumerate() {
        let c = places.get(o).copied().filter(|c| (0..size.0).contains(&c.0) && (0..size.1).contains(&c.1));
        out[n] = c.filter(|c| !out.contains(&Some(*c)));
    }
    let mut free = (0..).flat_map(|c| (0..size.1).map(move |r| (c, r)));
    for n in 0..out.len() {
        if out[n].is_none() {
            out[n] = free.by_ref().find(|c| !out.contains(&Some(*c)));
        }
    }
    out.into_iter().map(|c| c.unwrap_or_default()).collect()
}

/// The free cell closest to the one that's wanted.
fn nearest(want: Cell, taken: &[Cell], size: Cell) -> Cell {
    let all = (0..size.0).flat_map(|c| (0..size.1).map(move |r| (c, r)));
    all.filter(|c| !taken.contains(c)).min_by_key(|c| ((c.0 - want.0).pow(2) + (c.1 - want.1).pow(2), c.0, c.1)).unwrap_or(want)
}

pub fn desktop_dir() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/root".into())).join("Desktop")
}

impl Sienna {
    /// Makes the wallpaper picture when it, the theme or the screen changes.
    /// Drawing happens on another thread so the desktop never stalls.
    pub fn update_wallpaper(&mut self, gfx: &mut Gfx) {
        let (w, h) = ((self.size.0 as f64 * self.scale).round() as usize, (self.size.1 as f64 * self.scale).round() as usize);
        let key = format!("{}|{}|{w}x{h}", self.settings.wallpaper, self.settings.dark);
        let d = &mut self.ui.desk;
        if key != d.wall_key && d.incoming.as_ref().is_none_or(|i| i.0 != key) {
            let (tx, rx) = channel();
            let (id, dark) = (self.settings.wallpaper.clone(), self.settings.dark);
            let first = d.wall.is_empty();
            let job = move || {
                let _ = tx.send(wallpaper::render(&id, w, h, dark));
            };
            if first {
                job();
            } else {
                std::thread::spawn(job);
            }
            d.incoming = Some((key, rx));
        }
        let ready = d.incoming.as_ref().and_then(|(_, rx)| rx.try_recv().ok());
        if let Some(img) = ready {
            d.wall_key = d.incoming.take().unwrap().0;
            let small_w = (w as f64 / crate::render::BLUR_DOWN).ceil() as usize;
            let small_h = (h as f64 / crate::render::BLUR_DOWN).ceil() as usize;
            let mut blur = img.resized(small_w, small_h);
            let strip = Image { w: small_w, h: 4, px: blur.px[..small_w * 4].to_vec() };
            d.top_luma = strip.average().luma();
            Gfx::frost(&mut blur, self.settings.dark);
            gfx.wall_blur.set(blur.resized(w, h));
            d.wall.set(img);
            self.ui.bar.dirty = true;
            self.redraw = true;
        } else if d.incoming.is_some() {
            self.redraw = true;
        }
    }

    fn desk_size(&self) -> Cell {
        let n = |len: f32, one: f32| ((len / one).floor() as i32).max(1);
        (n(self.size.0 - 20.0, CELL.0), n(self.size.1 - BAR_H - 110.0, CELL.1))
    }
    fn cell_rect(&self, c: Cell) -> Rect {
        Rect::new(self.size.0 - 10.0 - (c.0 + 1) as f32 * CELL.0, BAR_H + 10.0 + c.1 as f32 * CELL.1, CELL.0, CELL.1)
    }
    fn cell_at(&self, x: f32, y: f32) -> Cell {
        let size = self.desk_size();
        let (c, r) = ((self.size.0 - 10.0 - x) / CELL.0, (y - BAR_H - 10.0) / CELL.1);
        ((c.floor() as i32).clamp(0, size.0 - 1), (r.floor() as i32).clamp(0, size.1 - 1))
    }
    fn desk_layout(&self) -> Vec<Cell> {
        let d = &self.ui.desk;
        layout(&d.files.iter().map(|f| name_of(f)).collect::<Vec<_>>(), &d.places, self.desk_size())
    }
    fn desk_cells(&self) -> Vec<(Rect, PathBuf)> {
        self.desk_layout().into_iter().zip(&self.ui.desk.files).map(|(c, f)| (self.cell_rect(c), f.clone())).collect()
    }

    /// The folder on the desktop at a point, if there is one.
    pub fn desk_folder(&self, x: f32, y: f32) -> Option<PathBuf> {
        self.desk_cells().into_iter().find(|(r, f)| hot(*r).contains(x, y) && f.is_dir()).map(|c| c.1)
    }

    /// Puts icons that were dragged where they were let go, and leaves the
    /// others exactly where they are.
    pub fn arrange(&mut self, moved: &[PathBuf]) {
        let (cells, size) = (self.desk_layout(), self.desk_size());
        let at = |f: &PathBuf| self.ui.desk.files.iter().position(|g| g == f).map(|i| cells[i]);
        let Some(first) = moved.first().and_then(at) else { return };
        let to = self.cell_at(self.ptr.0, self.ptr.1);
        let step = (to.0 - first.0, to.1 - first.1);
        let mut places: HashMap<String, Cell> = self.ui.desk.files.iter().zip(&cells).filter(|(f, _)| !moved.contains(f)).map(|(f, c)| (name_of(f), *c)).collect();
        for f in moved {
            let Some(c) = at(f) else { continue };
            let taken: Vec<Cell> = places.values().copied().collect();
            places.insert(name_of(f), nearest((c.0 + step.0, c.1 + step.1), &taken, size));
        }
        self.keep_places(places);
    }

    /// Files from elsewhere are about to arrive: they go where they were let go.
    pub fn make_room(&mut self, coming: &[PathBuf]) {
        let (cells, size) = (self.desk_layout(), self.desk_size());
        let mut places: HashMap<String, Cell> = self.ui.desk.files.iter().zip(&cells).map(|(f, c)| (name_of(f), *c)).collect();
        let mut to = self.cell_at(self.ptr.0, self.ptr.1);
        for f in coming {
            let taken: Vec<Cell> = places.values().copied().collect();
            to = nearest(to, &taken, size);
            places.insert(name_of(&sienna_kit::files::free_name(&desktop_dir(), &name_of(f))), to);
        }
        self.keep_places(places);
    }

    fn keep_places(&mut self, places: HashMap<String, Cell>) {
        let f = places_file();
        let _ = f.parent().map(std::fs::create_dir_all);
        let _ = serde_json::to_string(&places).map(|t| std::fs::write(f, t));
        self.ui.desk.places = places;
        self.ui.desk.panel.dirty = true;
        self.queue_redraw();
    }

    pub fn refresh_desktop(&mut self) {
        let dir = desktop_dir();
        let m = std::fs::metadata(&dir).and_then(|m| m.modified()).ok();
        if m != self.ui.desk.listed {
            self.ui.desk.listed = m;
            let mut v: Vec<PathBuf> = std::fs::read_dir(&dir)
                .map(|d| d.flatten().map(|e| e.path()).filter(|p| !p.file_name().unwrap_or_default().to_string_lossy().starts_with('.')))
                // Windows installers leave the same shortcut twice.
                .map(|d| d.filter(|p| !(p.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk")) && p.with_extension("desktop").exists())).collect())
                .unwrap_or_default();
            v.sort_by_key(|p| (!p.is_dir(), p.file_name().map(|n| n.to_string_lossy().to_lowercase())));
            self.ui.desk.selected.retain(|f| v.contains(f));
            self.ui.desk.files = v;
            self.ui.desk.panel.dirty = true;
            self.queue_redraw();
        }
        let full = std::fs::read_dir(trash_dir().join("files")).is_ok_and(|mut d| d.next().is_some());
        if full != self.ui.dock.trash_full {
            self.ui.dock.trash_full = full;
            self.ui.dock.dirty = true;
            self.ui.dock.items_dirty = true;
            self.queue_redraw();
        }
    }

    pub fn paint_desk(&mut self, acts: &mut Vec<Act>) {
        self.ui.desk.panel.rect = Rect::new(0.0, 0.0, self.size.0, self.size.1);
        if !self.ui.desk.panel.due() {
            return;
        }
        let cells = self.desk_cells();
        // Moving the mouse over the empty desktop doesn't need a repaint.
        let state = {
            let d = &self.ui.desk;
            let v: Vec<_> = cells.iter().map(|(r, f)| (r.x as i32, r.y as i32, f)).collect();
            sienna_kit::ui::hash_id((v, &d.selected, &d.aim, self.settings.dark))
        };
        let i = &self.ui.desk.panel.inp;
        let active = i.pressed.iter().chain(&i.released).any(|b| *b) || i.down[0];
        if !active && !self.ui.desk.panel.layer.is_empty() && self.ui.desk.painted == state {
            self.ui.desk.panel.dirty = false;
            return;
        }
        let th = self.theme();
        let (scale, time) = (self.scale, self.time());
        let mut sel = std::mem::take(&mut self.ui.desk.selected);
        let mut band = self.ui.desk.band.take();
        let aim = self.ui.desk.aim.clone();
        let mut p = std::mem::take(&mut self.ui.desk.panel);
        let (ox, oy) = self.ptr;
        let mods = self.mods();
        let more = mods.ctrl || mods.shift;
        let mut drag = None;
        let placed = !self.ui.desk.places.is_empty();
        p.paint(th, scale, time, |ui| {
            let mut on_file = false;
            if !ui.inp.down[0] && !ui.inp.released[0] {
                band = None;
            }
            if let Some((from, before)) = &band {
                let m = ui.mouse();
                let b = Rect::new(from.0.min(m.0), from.1.min(m.1), (from.0 - m.0).abs(), (from.1 - m.1).abs());
                let inside = |r: &Rect| {
                    let i = hot(*r).intersect(&b);
                    i.w > 0.0 && i.h > 0.0
                };
                sel = cells.iter().filter(|(r, f)| inside(r) != before.contains(f)).map(|c| c.1.clone()).collect();
                if ui.inp.down[0] && b.w.max(b.h) > 3.0 {
                    ui.cv.fill(b, 3.0, th.accent.alpha(0.16));
                    ui.cv.stroke(b, 3.0, 1.0, Color::white(0.65));
                }
            }
            for (r, f) in &cells {
                let resp = ui.interact(sienna_kit::ui::hash_id(("desk", f)), hot(*r));
                on_file |= resp.hovered || resp.held;
                if resp.pressed && more {
                    match sel.iter().position(|s| s == f) {
                        Some(i) => drop(sel.remove(i)),
                        None => sel.push(f.clone()),
                    }
                } else if (resp.pressed || resp.right) && !sel.contains(f) {
                    sel = vec![f.clone()];
                } else if resp.clicked && !more && resp.drag.0.abs().max(resp.drag.1.abs()) < 4.0 {
                    // Several stay selected while they're dragged; a click picks one.
                    sel = vec![f.clone()];
                }
                if resp.held && resp.drag.0.abs().max(resp.drag.1.abs()) > 6.0 {
                    let from = ui.mem.drag_from;
                    drag = Some((f.clone(), (from.0 - r.cx() + 30.0, from.1 - r.y - 4.0)));
                }
                if resp.double {
                    acts.push(Act::Open(f.to_string_lossy().into_owned()));
                }
                if resp.right {
                    let mut items = vec![M::new("open", "Open"), M::new("show", "Show in Files"), M::sep()];
                    if sienna_kit::apps::shortcut(f).is_some_and(|a| a.exec.contains("wine") || a.exec.contains("steam://")) {
                        items.push(M::new("delete", "Delete App…"));
                    }
                    items.push(M::new("trash", "Move to Bin"));
                    acts.push(Act::Menu { owner: MenuOwner::DesktopFile(f.to_string_lossy().into_owned()), x: ox, y: oy, min_w: 0.0, items });
                }
                let on = sel.contains(f);
                let ic = Rect::new(r.cx() - 30.0, r.y + 4.0, 60.0, 60.0);
                if aim.as_ref() == Some(f) {
                    ui.cv.fill(ic.inset(-5.0), 10.0, th.accent.alpha(0.55));
                    ui.cv.stroke(ic.inset(-5.0), 10.0, 1.5, Color::white(0.8));
                } else if on {
                    ui.cv.fill(ic.inset(-3.0), 8.0, Color::black(0.22));
                }
                let app = sienna_kit::apps::shortcut(f);
                let img = icons::icon(&app.as_ref().map_or_else(|| icons::for_file(f, f.is_dir()), |a| a.icon.clone()), (60.0 * scale) as u32);
                ui.cv.image(&img, ic, 0.0, 1.0);
                let name = app.map_or_else(|| f.file_name().unwrap_or_default().to_string_lossy().into_owned(), |a| a.name);
                let st = TextStyle::new(12.0, Color::WHITE).weight(550);
                // Up to two lines, like the space there is.
                let room = r.w - 6.0;
                let line = text::wrapped("Ag", &st, room, Align::Center, 1.0).height;
                let mut shown = name.clone();
                while text::wrapped(&shown, &st, room, Align::Center, 1.0).height > line * 2.2 && shown.chars().count() > 4 {
                    let cut: String = shown.trim_end_matches('…').chars().collect::<Vec<_>>().split_last().map(|(_, v)| v.iter().collect()).unwrap_or_default();
                    shown = cut.trim_end().to_string() + "…";
                }
                let h = text::wrapped(&shown, &st, room, Align::Center, 1.0).height;
                let w = text::width(&shown, &st).min(room);
                let l = Rect::new(r.x + 3.0, r.y + 69.0, room, h);
                if on {
                    ui.cv.fill(Rect::new(r.cx() - w / 2.0 - 5.0, l.y - 1.0, w + 10.0, h + 3.0), 4.0, th.accent);
                } else {
                    ui.cv.paragraph(l.offset(0.0, 1.0), &shown, &st.color(Color::black(0.55)), Align::Center);
                }
                ui.cv.paragraph(l, &shown, &st, Align::Center);
            }
            if !on_file {
                if ui.inp.pressed[0] {
                    if !more {
                        sel.clear();
                    }
                    band = Some((ui.mouse(), sel.clone()));
                }
                if ui.inp.pressed[1] {
                    acts.push(Act::Menu {
                        owner: MenuOwner::Desktop,
                        x: ox,
                        y: oy,
                        min_w: 0.0,
                        items: vec![
                            M::new("folder", "New Folder"),
                            M::new("files", "Open Desktop in Files"),
                            M::new("tidy", "Tidy Up Icons").enable(placed),
                            M::sep(),
                            M::new("wallpaper", "Change Wallpaper…"),
                            M::new("display", "Display Settings…"),
                            M::sep(),
                            M::new("dark", if th.dark { "Light Mode" } else { "Dark Mode" }),
                            M::new("terminal", "Open Terminal"),
                        ],
                    });
                }
            }
        });
        self.ui.desk.panel = p;
        self.ui.desk.selected = sel;
        self.ui.desk.band = band;
        // What's on screen now; a change since then needs another look.
        self.ui.desk.painted = state;
        if let Some((f, hold)) = drag {
            let mut v = vec![f.clone()];
            v.extend(self.ui.desk.selected.iter().filter(|s| **s != f).cloned());
            let names: Vec<String> = v.iter().map(|f| sienna_kit::apps::shortcut(f).map_or_else(|| icons::for_file(f, f.is_dir()), |a| a.icon)).collect();
            self.desk_drag(v, sienna_kit::files::drag_picture(&names, 60.0, scale as f32), hold);
        }
    }

    pub fn desk_menu(&mut self, owner: &MenuOwner, id: &str) {
        let home = std::env::var("HOME").unwrap_or_default();
        if let MenuOwner::DesktopFile(f) = owner {
            // The menu is about everything that's selected.
            let one = PathBuf::from(f);
            let sel = &self.ui.desk.selected;
            let v = if sel.contains(&one) { sel.clone() } else { vec![one] };
            match id {
                "open" => v.iter().take(12).for_each(|f| self.open(&f.to_string_lossy())),
                "show" => self.launch("sienna-files", &[format!("{home}/Desktop")]),
                "delete" => self.delete_app(f),
                "trash" => {
                    for f in &v {
                        if let Err(e) = move_to_trash(f) {
                            self.notify("Couldn't move that to the Bin", &e, "sienna-trash", "");
                        }
                    }
                    self.ui.desk.listed = None;
                    self.refresh_desktop();
                }
                _ => {}
            }
            return;
        }
        match id {
            "folder" => {
                let dir = desktop_dir();
                let mut p = dir.join("New Folder");
                let mut n = 2;
                while p.exists() {
                    p = dir.join(format!("New Folder {n}"));
                    n += 1;
                }
                if let Err(e) = std::fs::create_dir_all(&p) {
                    self.notify("Couldn't make a folder", &e.to_string(), "sienna-files", "");
                }
                self.refresh_desktop();
            }
            "files" => self.launch("sienna-files", &[format!("{home}/Desktop")]),
            "tidy" => self.keep_places(HashMap::new()),
            "wallpaper" => self.launch("sienna-settings", &["wallpaper".into()]),
            "display" => self.launch("sienna-settings", &["display".into()]),
            "dark" => self.set(|s| s.dark = !s.dark),
            "terminal" => self.launch("sienna-terminal", &[]),
            _ => {}
        }
    }
}

/// The part of a cell that reacts: the icon and its name, not the space around.
fn hot(r: Rect) -> Rect {
    Rect::new(r.cx() - 38.0, r.y + 2.0, 76.0, r.h - 6.0)
}

pub fn trash_dir() -> PathBuf {
    let base = std::env::var("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".local/share"));
    base.join("Trash")
}

/// Moves a file to the bin, noting where it came from so it can be put back.
pub fn move_to_trash(p: &std::path::Path) -> Result<(), String> {
    sienna_kit::files::trash(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_get_their_places() {
        let n = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let places: HashMap<String, Cell> = [("b", (3, 1)), ("c", (3, 1)), ("off", (9, 9))].map(|(k, v)| (k.to_string(), v)).into();
        // Two can't share a place, and one off the screen goes to a free one.
        assert_eq!(layout(&n(&["a", "b", "c", "off"]), &places, (5, 2)), [(0, 0), (3, 1), (0, 1), (1, 0)]);
        // More than fit simply go on to the left.
        assert_eq!(layout(&n(&["a", "b", "c"]), &HashMap::new(), (1, 1)), [(0, 0), (1, 0), (2, 0)]);
        assert!(layout(&[], &places, (5, 2)).is_empty());
    }

    #[test]
    fn the_nearest_free_cell() {
        assert_eq!(nearest((2, 2), &[], (5, 5)), (2, 2));
        assert_eq!(nearest((2, 2), &[(2, 2)], (5, 5)), (1, 2));
        assert_eq!(nearest((-4, 9), &[], (5, 5)), (0, 4));
        assert_eq!(nearest((0, 0), &[(0, 0)], (1, 1)), (0, 0)); // Full: better on top than lost.
    }
}
