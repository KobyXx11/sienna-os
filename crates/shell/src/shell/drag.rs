//! Dragging: files from the desktop or from an app, and apps out of Launchpad.
//! Windows get files through Wayland's usual messages. The places the desktop
//! draws itself (its icons, the Dock and the Bin) are looked after here.

use super::{desk::desktop_dir, dock::Kind, PanelId};
use crate::input::{Hit, LEFT};
use crate::render::{Elem, Layer};
use crate::state::{next_serial, Sienna};
use crate::system::BusMsg;
use sienna_kit::files::{self, LIST, OURS};
use sienna_kit::{apps, Image};
use smithay::{
    backend::input::ButtonState,
    input::pointer::{CursorIcon, GrabStartData, MotionEvent},
    reexports::calloop::timer::{TimeoutAction, Timer},
    reexports::wayland_server::protocol::{wl_data_device_manager::DndAction, wl_data_source::WlDataSource},
    wayland::selection::data_device::{start_dnd, with_source_metadata, SourceMetadata},
};
use std::io::Read;
use std::os::fd::AsFd;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

/// A picture that goes along with the pointer.
pub struct Ghost {
    layer: Layer,
    hold: (f32, f32),
}

impl Ghost {
    pub fn new(img: Image, hold: (f32, f32)) -> Self {
        let mut layer = Layer::default();
        layer.set(img);
        Self { layer, hold }
    }
    pub fn element(&self, at: (f32, f32), scale: f64) -> Option<Elem> {
        self.layer.element(at.0 - self.hold.0, at.1 - self.hold.1, scale, 0.86).map(Elem::Tex)
    }
}

/// Somewhere on the desktop that takes files.
#[derive(Clone, PartialEq, Debug)]
pub enum Spot {
    Desktop,
    Folder(PathBuf),
    Bin,
    App(String),
}

#[derive(Default)]
pub struct FileDrag {
    files: Vec<PathBuf>,
    /// An app's list arrives a moment after the drag starts.
    coming: Option<Receiver<Vec<PathBuf>>>,
    /// It started in Sienna, so files are meant to move. Others mean a copy.
    ours: bool,
    /// It started with an icon on the desktop.
    from_desk: bool,
}

impl FileDrag {
    fn arrive(&mut self, wait: Duration) {
        if let Some(v) = self.coming.as_ref().and_then(|c| c.recv_timeout(wait).ok()) {
            self.files = v;
            self.coming = None;
        }
    }
}

impl Sienna {
    /// An app has picked something up. If that's files, it's asked for their
    /// names now: the desktop needs them if they end up in one of its places.
    pub fn app_drag(&mut self, source: Option<&WlDataSource>) {
        let Some(s) = source else { return };
        let has = with_source_metadata(s, |m| [LIST, OURS].map(|w| m.mime_types.iter().any(|t| t == w)));
        let Ok([true, ours]) = has else { return };
        let Ok((r, w)) = std::io::pipe() else { return };
        s.send(LIST.into(), w.as_fd());
        drop(w);
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let mut b = vec![];
            let _ = r.take(4 << 20).read_to_end(&mut b);
            let _ = tx.send(files::from_list(&String::from_utf8_lossy(&b)));
        });
        self.ui.files = Some(FileDrag { coming: Some(rx), ours, ..Default::default() });
    }

    /// Icons on the desktop were picked up, the one under the pointer first.
    pub fn desk_drag(&mut self, files: Vec<PathBuf>, picture: Image, hold: (f32, f32)) {
        // The press went to the desktop. From here on the pointer carries files.
        self.drag = None;
        let p = &mut self.ui.desk.panel;
        p.inp.down = [false; 3];
        p.mem.active = None;
        self.ui.ghost = Some(Ghost::new(picture, hold));
        self.ui.sending = files.clone();
        self.ui.files = Some(FileDrag { files, ours: true, from_desk: true, coming: None });
        let start = GrabStartData { focus: None, button: LEFT, location: (self.ptr.0 as f64, self.ptr.1 as f64).into() };
        let what = SourceMetadata { mime_types: vec![LIST.into(), OURS.into()], dnd_action: DndAction::Copy | DndAction::Move };
        let (dh, seat) = (self.dh.clone(), self.seat.clone());
        start_dnd(&dh, &seat, self, next_serial(), Some(start), None, what);
        self.on_motion(self.ptr.0, self.ptr.1);
    }

    /// Ctrl copies, Shift moves. Otherwise it depends on where files are from.
    pub fn drag_copies(&self, usual: bool) -> bool {
        let m = self.mods();
        if m.ctrl { true } else if m.shift { false } else { usual }
    }

    fn spot_under(&self, d: &FileDrag) -> Option<Spot> {
        let (x, y) = self.ptr;
        match self.hit(x, y) {
            Hit::Panel(PanelId::Dock) => match self.ui.dock.spot(x, y)?.1 {
                Kind::Trash => Some(Spot::Bin),
                Kind::App(a) => self.apps.iter().any(|i| i.id == a && apps::takes_files(i)).then_some(Spot::App(a)),
                _ => None,
            },
            Hit::Desktop => Some(self.desk_folder(x, y).filter(|f| !d.files.contains(f)).map_or(Spot::Desktop, Spot::Folder)),
            _ => None,
        }
    }

    /// The pointer moved with files. Shows where they would go.
    pub fn drag_over(&mut self) {
        let Some(mut d) = self.ui.files.take() else { return };
        d.arrive(Duration::ZERO);
        let over = self.spot_under(&d);
        self.ui.dock.aim(match &over {
            Some(Spot::Bin) => Some(Kind::Trash),
            Some(Spot::App(a)) => Some(Kind::App(a.clone())),
            _ => None,
        });
        self.ui.desk.aim_at(if let Some(Spot::Folder(f)) = &over { Some(f.clone()) } else { None });
        self.shell_cursor = Some(match over {
            Some(Spot::Folder(_) | Spot::Desktop) if self.drag_copies(!d.ours) => CursorIcon::Copy,
            None if matches!(self.hit(self.ptr.0, self.ptr.1), Hit::Panel(PanelId::Dock)) => CursorIcon::NoDrop,
            _ => CursorIcon::Default,
        });
        self.ui.files = Some(d);
    }

    /// The button was let go. If that was over one of the desktop's own places,
    /// this puts the files there; over a window, the window gets them.
    pub fn drop_files(&mut self) {
        self.ui.ghost = None;
        let Some(mut d) = self.ui.files.take() else { return };
        self.ui.dock.aim(None);
        self.ui.desk.aim_at(None);
        self.queue_redraw();
        let Some(spot) = self.spot_under(&d) else { return };
        d.arrive(Duration::from_millis(500));
        if d.files.is_empty() {
            return;
        }
        let copy = self.drag_copies(!d.ours);
        match spot {
            Spot::App(a) if a == "sienna-files" => {
                for f in d.files.iter().take(8) {
                    self.open(&f.to_string_lossy());
                }
            }
            Spot::App(a) => self.launch(&a, &d.files.iter().map(|f| f.to_string_lossy().into_owned()).collect::<Vec<_>>()),
            Spot::Bin => self.put(d.files, files::trash_dir().join("files"), false),
            Spot::Folder(f) => self.put(d.files, f, copy),
            Spot::Desktop => {
                let dir = desktop_dir();
                if !copy && d.files.iter().all(|f| f.parent() == Some(&dir)) {
                    if d.from_desk {
                        self.arrange(&d.files);
                    }
                    return;
                }
                self.make_room(&d.files);
                self.put(d.files, dir, copy);
            }
        }
    }

    /// Files from Windows have arrived. Lets go of them where that was meant.
    pub fn outside_drop(&mut self, files: Vec<PathBuf>, x: f32, y: f32) {
        let k = self.scale as f32;
        let free = self.ui.lock.is_none() && self.drag.is_none() && self.ui.files.is_none() && !self.pointer.is_grabbed();
        if free {
            self.on_motion(x / k, y / k);
        }
        let mut d = FileDrag { files, ours: true, ..Default::default() };
        let spot = if free { self.spot_under(&d) } else { None };
        if matches!(spot, Some(Spot::Desktop | Spot::Folder(_) | Spot::Bin)) {
            self.ui.files = Some(d);
            return self.drop_files();
        }
        // Everything else opens them where they are, so that has to be a place
        // to find them again. A Files window moves them on from there.
        let to = files::home().join("Downloads");
        let _ = std::fs::create_dir_all(&to);
        let moved: Result<Vec<PathBuf>, String> = d.files.iter().map(|f| files::put(f, &to, false)).collect();
        match moved {
            Ok(v) => d.files = v,
            Err(e) => {
                self.notify("Those files couldn't be saved", &e, "sienna-files", "");
                return;
            }
        }
        let n = d.files.len();
        if !free || spot.is_none() && !matches!(self.hit(self.ptr.0, self.ptr.1), Hit::Surface(..)) {
            return self.tell_downloads(n);
        }
        if spot.is_some() {
            self.ui.files = Some(d);
            return self.drop_files();
        }
        self.ui.sending = d.files.clone();
        self.ui.outside_refused = false;
        let start = GrabStartData { focus: None, button: LEFT, location: (self.ptr.0 as f64, self.ptr.1 as f64).into() };
        let what = SourceMetadata { mime_types: vec![LIST.into(), OURS.into()], dnd_action: DndAction::Copy | DndAction::Move };
        let (dh, seat) = (self.dh.clone(), self.seat.clone());
        start_dnd(&dh, &seat, self, next_serial(), Some(start), None, what);
        self.ui.files = Some(d);
        self.on_motion(self.ptr.0, self.ptr.1);
        // The app needs a moment to say whether it wants them.
        let wait = Timer::from_duration(Duration::from_millis(350));
        let _ = self.lh.clone().insert_source(wait, move |_, _, st| {
            st.ui.files = None;
            st.pass_button(LEFT, ButtonState::Released);
            if std::mem::take(&mut st.ui.outside_refused) {
                st.tell_downloads(n);
            }
            TimeoutAction::Drop
        });
    }
    fn tell_downloads(&mut self, n: usize) {
        let t = if n == 1 { "One item from Windows.".into() } else { format!("{n} items from Windows.") };
        let at = files::home().join("Downloads").to_string_lossy().into_owned();
        self.notify("Saved in Downloads", &format!("{t} Click to open the folder."), "sienna-files", &at);
    }

    /// Lets go without putting anything anywhere.
    pub fn cancel_drag(&mut self) -> bool {
        if self.ui.files.take().is_none() {
            return false;
        }
        self.ui.ghost = None;
        self.ui.dock.aim(None);
        self.ui.desk.aim_at(None);
        let p = self.pointer.clone();
        let (serial, time) = (next_serial(), self.millis());
        // Away from every window first, or the one below would get the files.
        p.motion(self, None, &MotionEvent { location: (self.ptr.0 as f64, self.ptr.1 as f64).into(), serial, time });
        p.unset_grab(self, serial, time);
        self.queue_redraw();
        true
    }

    /// Moves or copies on the side, so the desktop never waits for big files.
    pub fn put(&mut self, v: Vec<PathBuf>, to: PathBuf, copy: bool) {
        let Some(tell) = self.tell.clone() else { return };
        std::thread::spawn(move || {
            let bad: Vec<String> = v.iter().filter_map(|f| files::put(f, &to, copy).err()).collect();
            if let Some(e) = bad.first() {
                let title = if copy { "That couldn't be copied" } else { "That couldn't be moved" };
                let _ = tell.send(BusMsg::Note { title: title.into(), body: e.clone(), icon: "sienna-files".into() });
            }
            let _ = tell.send(BusMsg::Refresh);
        });
    }
}
