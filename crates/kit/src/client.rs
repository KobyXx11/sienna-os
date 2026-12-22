//! Runs an app in a window: connects to the desktop over Wayland, collects
//! input, asks the app to draw, and shows the result.

use crate::files::{self, LIST, OURS};
use crate::gfx::{Canvas, Color, Image, Rect};
use crate::menu::{find_shortcut, Menu};
use crate::protocol::client::{sienna_shell_v1::SiennaShellV1, sienna_window_v1, sienna_window_v1::SiennaWindowV1};
use crate::theme::{Settings, Theme};
use crate::ui::{Cmd, Cursor, Input, Key, Memory, Mods, Sym, Ui};
use smithay_client_toolkit as sctk;

use sctk::{
    compositor::{CompositorHandler, CompositorState, FrameCallbackData, Region},
    data_device_manager::{
        data_device::{DataDevice, DataDeviceHandler},
        data_offer::{DataOfferHandler, DragOffer},
        data_source::{CopyPasteSource, DataSourceHandler, DragSource},
        DataDeviceManagerState, WritePipe,
    },
    delegate_registry,
    dispatch2::Dispatch2,
    output::{OutputHandler, OutputState},
    reexports::{
        calloop::{self, EventLoop},
        calloop_wayland_source::WaylandSource,
        protocols::wp::cursor_shape::v1::client::wp_cursor_shape_device_v1::{Shape, WpCursorShapeDeviceV1},
    },
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers, RepeatInfo},
        pointer::{cursor_shape::CursorShapeManager, PointerEvent, PointerEventKind, PointerHandler},
        Capability, SeatHandler, SeatState,
    },
    shell::{
        xdg::{
            window::{Window, WindowConfigure, WindowDecorations, WindowHandler},
            XdgShell, XdgSurface,
        },
        WaylandSurface,
    },
    shm::{slot::SlotPool, Shm, ShmHandler},
};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};
use wayland_client::{
    globals::registry_queue_init,
    protocol::{
        wl_data_device::WlDataDevice, wl_data_device_manager::DndAction, wl_data_source::WlDataSource, wl_keyboard, wl_output, wl_pointer,
        wl_seat, wl_shm, wl_surface,
    },
    Connection, QueueHandle,
};

/// Lets a background thread ask the window to redraw.
#[derive(Clone)]
pub struct Waker(calloop::ping::Ping);
impl Waker {
    pub fn wake(&self) {
        self.0.ping();
    }
}

pub struct WindowOptions {
    pub app_id: String,
    pub title: String,
    pub size: (u32, u32),
    pub min: (u32, u32),
    pub resizable: bool,
    /// Centre of the red button; the other two follow to its right.
    pub lights: (i32, i32),
}

impl WindowOptions {
    pub fn new(app_id: &str, title: &str, w: u32, h: u32) -> Self {
        Self { app_id: app_id.into(), title: title.into(), size: (w, h), min: (w.min(420), h.min(260)), resizable: true, lights: (20, 20) }
    }
}

/// What a window does with files that are dropped on it.
#[derive(Clone, Copy, PartialEq)]
pub enum Drops {
    /// Nothing: they can't be let go here.
    No,
    /// The app looks at `Input::dropped` itself.
    Own,
    /// Each opens in a new window of this app.
    Open(&'static str),
}

pub trait App {
    fn ui(&mut self, ui: &mut Ui);
    fn drops(&self) -> Drops {
        Drops::No
    }
    fn menus(&self) -> Vec<Menu> {
        vec![]
    }
    /// The see-through part of the window (usually the sidebar).
    fn frost(&self, _w: f32, _h: f32) -> Option<Rect> {
        None
    }
    /// Called when the user closes the window. Return false to stay open.
    fn closing(&mut self) -> bool {
        true
    }
    /// Terminals want every key themselves; others get menu shortcuts handled.
    fn raw_keys(&self) -> bool {
        false
    }
}

struct Udata;

struct State<A: App> {
    registry: RegistryState,
    seats: SeatState,
    outputs: OutputState,
    shm: Shm,
    pool: SlotPool,
    window: Window,
    sienna: Option<SiennaWindowV1>,
    shell: Option<SiennaShellV1>,
    dnd: Option<DataDeviceManagerState>,
    device: Option<DataDevice>,
    source: Option<(CopyPasteSource, String)>,
    /// Files being dragged out of this window, and the picture that goes along.
    drag: Option<(DragSource, Vec<PathBuf>, wl_surface::WlSurface)>,
    /// Files just let go here; the list is on its way.
    landing: Option<DragOffer>,
    landed: (Sender<Vec<String>>, Receiver<Vec<String>>),
    seat: Option<wl_seat::WlSeat>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,
    compositor: CompositorState,
    solid: Option<((u32, u32), Option<Rect>)>,
    shapes: Option<CursorShapeManager>,
    shape_dev: Option<WpCursorShapeDeviceV1>,
    shape: Option<Cursor>,
    enter_serial: u32,
    serial: u32,
    press_serial: u32,

    app: A,
    inp: Input,
    mem: Memory,
    settings: Settings,
    settings_at: Option<std::time::SystemTime>,
    menus_sent: String,
    menus: Vec<Menu>,
    frost_sent: Option<Rect>,
    size: (u32, u32),
    want: (u32, u32),
    scale: i32,
    configured: bool,
    waiting: bool,
    dirty: bool,
    wake_at: Option<Instant>,
    start: Instant,
    last_click: (Instant, (f32, f32), u32),
    repeat: Option<(KeyEvent, Instant)>,
    repeat_info: (u64, u64),
    pasted: (Sender<String>, Receiver<String>),
    waker: Waker,
    px: Vec<u32>,
    shown: Vec<u32>,
    exit: bool,
}

/// Opens the window and runs until it's closed.
pub fn run<A: App + 'static>(opts: WindowOptions, make: impl FnOnce(Waker) -> A) -> Result<(), Box<dyn std::error::Error>> {
    let conn = Connection::connect_to_env()?;
    let (globals, queue) = registry_queue_init(&conn)?;
    let qh: QueueHandle<State<A>> = queue.handle();
    let mut lp: EventLoop<State<A>> = EventLoop::try_new()?;
    WaylandSource::new(conn.clone(), queue).insert(lp.handle()).map_err(|e| e.error)?;
    let (ping, src) = calloop::ping::make_ping()?;
    lp.handle().insert_source(src, |_, _, s: &mut State<A>| s.dirty = true).map_err(|e| e.error)?;
    let waker = Waker(ping);

    let compositor = CompositorState::bind(&globals, &qh)?;
    let xdg = XdgShell::bind(&globals, &qh)?;
    let shm = Shm::bind(&globals, &qh)?;
    let surface = compositor.create_surface(&qh);
    let shell: Option<SiennaShellV1> = globals.bind(&qh, 1..=1, Udata).ok();
    let sienna = shell.as_ref().map(|s| s.get_window(&surface, &qh, Udata));
    let window = xdg.create_window(surface, WindowDecorations::RequestClient, &qh);
    window.set_title(opts.title.clone());
    window.set_app_id(opts.app_id.clone());
    window.set_min_size(Some(opts.min));
    if !opts.resizable {
        window.set_min_size(Some(opts.size));
        window.set_max_size(Some(opts.size));
    }
    if let Some(s) = &sienna {
        s.set_lights(opts.lights.0, opts.lights.1);
    }
    window.commit();
    let pool = SlotPool::new((opts.size.0 * opts.size.1 * 4 * 2) as usize, &shm)?;

    let mut st = State {
        registry: RegistryState::new(&globals),
        seats: SeatState::new(&globals, &qh),
        outputs: OutputState::new(&globals, &qh),
        shm,
        pool,
        window,
        sienna,
        shell,
        dnd: DataDeviceManagerState::bind(&globals, &qh).ok(),
        device: None,
        source: None,
        drag: None,
        landing: None,
        landed: channel(),
        seat: None,
        keyboard: None,
        pointer: None,
        compositor,
        solid: None,
        shapes: CursorShapeManager::bind(&globals, &qh).ok(),
        shape_dev: None,
        shape: None,
        enter_serial: 0,
        serial: 0,
        press_serial: 0,
        app: make(waker.clone()),
        inp: Input { mouse: (-1.0, -1.0), ..Default::default() },
        mem: Memory::default(),
        settings: Settings::load(),
        settings_at: Settings::mtime(),
        menus_sent: String::new(),
        menus: vec![],
        frost_sent: None,
        size: opts.size,
        want: opts.size,
        scale: 1,
        configured: false,
        waiting: false,
        dirty: true,
        wake_at: None,
        start: Instant::now(),
        last_click: (Instant::now() - Duration::from_secs(9), (0.0, 0.0), 0),
        repeat: None,
        repeat_info: (320, 31),
        pasted: channel(),
        waker,
        px: vec![],
        shown: vec![],
        exit: false,
    };

    let mut last_settings_check = Instant::now();
    while !st.exit {
        let now = Instant::now();
        let mut wait = Duration::from_millis(1000);
        if st.dirty && !st.waiting && st.configured {
            wait = Duration::ZERO;
        }
        if let Some(t) = st.wake_at {
            wait = wait.min(t.saturating_duration_since(now));
        }
        if let Some((_, t)) = &st.repeat {
            wait = wait.min(t.saturating_duration_since(now));
        }
        lp.dispatch(Some(wait), &mut st)?;

        let now = Instant::now();
        if st.wake_at.is_some_and(|t| t <= now) {
            st.wake_at = None;
            st.dirty = true;
        }
        if st.repeat.as_ref().is_some_and(|r| r.1 <= now) {
            let (ev, _) = st.repeat.clone().unwrap();
            st.repeat = Some((ev.clone(), now + Duration::from_millis(st.repeat_info.1)));
            st.key(ev);
        }
        while let Ok(t) = st.pasted.1.try_recv() {
            st.inp.paste = Some(t);
            st.dirty = true;
        }
        while let Ok(v) = st.landed.1.try_recv() {
            st.land(v);
        }
        if now - last_settings_check > Duration::from_millis(400) {
            last_settings_check = now;
            let m = Settings::mtime();
            if m != st.settings_at {
                st.settings_at = m;
                st.settings = Settings::load();
                st.dirty = true;
            }
        }
        if st.dirty && !st.waiting && st.configured && !st.exit {
            st.draw(&qh);
        }
    }
    Ok(())
}

impl<A: App + 'static> State<A> {
    fn draw(&mut self, qh: &QueueHandle<Self>) {
        self.dirty = false;
        let (w, h) = self.size;
        let s = self.scale.max(1) as u32;
        let (pw, ph) = ((w * s) as usize, (h * s) as usize);
        if self.px.len() != pw * ph {
            self.px = vec![0; pw * ph];
            self.shown = vec![];
        }
        self.inp.time = self.start.elapsed().as_secs_f64();
        let had_input = self.inp.pressed.iter().chain(&self.inp.released).any(|b| *b)
            || !self.inp.keys.is_empty()
            || !self.inp.menu.is_empty()
            || self.inp.paste.is_some()
            || self.mem.menu_result.is_some();
        let had_result = self.mem.menu_result.is_some();
        if let Drops::Open(app) = self.app.drops() {
            for f in std::mem::take(&mut self.inp.dropped).iter().take(8) {
                let _ = crate::apps::spawn_str(&["sienna-apps", app, f]);
            }
        }
        self.mem.begin();
        let th = Theme::of(&self.settings);
        {
            let mut cv = Canvas::new(&mut self.px, pw, ph, s as f32);
            cv.clear(Color::CLEAR);
            let mut ui = Ui::new(&mut cv, &mut self.inp, &mut self.mem, th, (w as f32, h as f32));
            self.app.ui(&mut ui);
        }
        self.mem.end(&self.inp);
        if had_result {
            self.mem.menu_result = None;
        }
        self.inp.pressed = [false; 3];
        self.inp.released = [false; 3];
        self.inp.scroll = (0.0, 0.0);
        self.inp.keys.clear();
        self.inp.menu.clear();
        self.inp.paste = None;
        if !self.inp.dropped.is_empty() {
            self.inp.dropped.clear();
            self.inp.mouse = (-1.0, -1.0);
            self.dirty = true;
        }
        if had_input {
            // Something may have changed after it was drawn; draw once more.
            self.dirty = true;
        }
        if let Some(t) = self.mem.repaint_in {
            if t <= 0.0 {
                self.dirty = true;
            } else {
                let at = Instant::now() + Duration::from_secs_f64(t);
                self.wake_at = Some(self.wake_at.map_or(at, |w| w.min(at)));
            }
        }
        self.run_cmds(qh);
        self.sync_shell();
        self.sync_cursor();

        // Only send the rows and columns that changed.
        let full = self.shown.len() != self.px.len();
        let mut area = (0usize, 0usize, pw, ph);
        if !full {
            let rows = |y: usize| self.px[y * pw..(y + 1) * pw] != self.shown[y * pw..(y + 1) * pw];
            let Some(y0) = (0..ph).find(|y| rows(*y)) else {
                return;
            };
            let y1 = (y0..ph).rev().find(|y| rows(*y)).unwrap_or(y0) + 1;
            let (mut x0, mut x1) = (pw, 0);
            for y in y0..y1 {
                let (a, b) = (&self.px[y * pw..(y + 1) * pw], &self.shown[y * pw..(y + 1) * pw]);
                if let Some(x) = a[..x0].iter().zip(&b[..x0]).position(|(p, q)| p != q) {
                    x0 = x;
                }
                if let Some(x) = a[x1..].iter().zip(&b[x1..]).rposition(|(p, q)| p != q) {
                    x1 += x + 1;
                }
            }
            area = (x0, y0, x1.max(x0 + 1), y1);
        }
        let Ok((buf, data)) = self.pool.create_buffer(pw as i32, ph as i32, (pw * 4) as i32, wl_shm::Format::Argb8888) else {
            return;
        };
        let bytes = unsafe { std::slice::from_raw_parts(self.px.as_ptr() as *const u8, self.px.len() * 4) };
        data[..bytes.len()].copy_from_slice(bytes);
        std::mem::swap(&mut self.px, &mut self.shown);
        if self.px.len() != self.shown.len() {
            self.px = vec![0; self.shown.len()];
        }
        let sf = self.window.wl_surface();
        if self.solid != Some(((w, h), self.frost_sent)) {
            self.solid = Some(((w, h), self.frost_sent));
            if let Ok(r) = Region::new(&self.compositor) {
                r.add(0, 0, w as i32, h as i32);
                if let Some(f) = self.frost_sent {
                    r.subtract(f.x as i32, f.y as i32, f.w.ceil() as i32 + 1, f.h.ceil() as i32);
                }
                sf.set_opaque_region(Some(r.wl_region()));
            }
        }
        sf.set_buffer_scale(s as i32);
        sf.damage_buffer(area.0 as i32, area.1 as i32, (area.2 - area.0) as i32, (area.3 - area.1) as i32);
        sf.frame(qh, FrameCallbackData(sf.clone()));
        self.window.xdg_surface().set_window_geometry(0, 0, w as i32, h as i32);
        if buf.attach_to(sf).is_ok() {
            self.window.commit();
            self.waiting = true;
        }
    }

    fn run_cmds(&mut self, qh: &QueueHandle<Self>) {
        for c in std::mem::take(&mut self.mem.cmds) {
            match c {
                Cmd::MoveWindow => {
                    if let Some(seat) = &self.seat {
                        self.window.move_(seat, self.serial);
                        // The desktop keeps the mouse until the move is over.
                        self.inp.down[0] = false;
                        self.mem.active = None;
                    }
                }
                Cmd::Zoom => self.window.set_maximized(),
                Cmd::Minimize => self.window.set_minimized(),
                Cmd::Fullscreen => self.window.set_fullscreen(None),
                Cmd::Close => self.exit = self.app.closing(),
                Cmd::Title(t) => self.window.set_title(t),
                Cmd::Copy(t) => {
                    if let (Some(m), Some(d)) = (&self.dnd, &self.device) {
                        let src = m.create_copy_paste_source(qh, ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain", "STRING", "TEXT"]);
                        src.set_selection(d, self.serial);
                        self.source = Some((src, t));
                    }
                }
                Cmd::Paste => {
                    let Some(offer) = self.device.as_ref().and_then(|d| d.data().selection_offer()) else { continue };
                    let mime = offer.with_mime_types(|m| {
                        ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain", "STRING"].iter().find(|w| m.iter().any(|x| x == *w)).map(|s| s.to_string())
                    });
                    let Some(mime) = mime else { continue };
                    if let Ok(mut pipe) = offer.receive(mime) {
                        let (tx, wake) = (self.pasted.0.clone(), self.waker.clone());
                        std::thread::spawn(move || {
                            let mut b = vec![];
                            if set_blocking(&pipe).is_ok() && pipe.read_to_end(&mut b).is_ok() {
                                let _ = tx.send(String::from_utf8_lossy(&b).into_owned());
                                wake.wake();
                            }
                        });
                    }
                }
                Cmd::Menu { owner, x, y, min_w, items } => {
                    if let Some(s) = &self.sienna {
                        self.mem.menu_open = Some(owner);
                        send_json(s, &serde_json::to_string(&items).unwrap_or_default());
                        s.popup_menu(x as i32, y as i32, min_w as i32);
                    }
                }
                Cmd::Drag { files, picture, hold } => self.start_drag(qh, files, &picture, hold),
                Cmd::Notify { title, body, icon } => {
                    if let Some(s) = &self.shell {
                        s.notify(title, body, icon);
                    }
                }
            }
        }
    }

    fn start_drag(&mut self, qh: &QueueHandle<Self>, list: Vec<PathBuf>, pic: &Image, hold: (f32, f32)) {
        let (Some(m), Some(d)) = (&self.dnd, &self.device) else { return };
        let src = m.create_drag_and_drop_source(qh, [LIST, OURS], DndAction::Copy | DndAction::Move);
        let icon = self.compositor.create_surface(qh);
        src.start_drag(d, self.window.wl_surface(), Some(&icon), self.press_serial);
        if let Ok((buf, data)) = self.pool.create_buffer(pic.w as i32, pic.h as i32, (pic.w * 4) as i32, wl_shm::Format::Argb8888) {
            data[..pic.w * pic.h * 4].copy_from_slice(pic.bytes());
            icon.set_buffer_scale(self.scale.max(1));
            if wayland_client::Proxy::version(&icon) >= 5 {
                icon.offset(-hold.0 as i32, -hold.1 as i32);
            }
            if buf.attach_to(&icon).is_ok() {
                icon.damage_buffer(0, 0, pic.w as i32, pic.h as i32);
                icon.commit();
            }
        }
        self.end_drag();
        self.inp.carrying = list.clone();
        self.drag = Some((src, list, icon));
        // From here on the desktop follows the mouse.
        self.inp.down = [false; 3];
        self.mem.active = None;
    }
    fn end_drag(&mut self) {
        self.inp.carrying.clear();
        if let Some((_, _, icon)) = self.drag.take() {
            icon.destroy();
        }
    }

    /// The files that were let go over this window are known.
    fn land(&mut self, v: Vec<String>) {
        if let Some(o) = self.landing.take() {
            self.inp.drop_copy = !o.selected_action.contains(DndAction::Move);
            self.inp.mouse = (o.x as f32, o.y as f32);
            o.finish();
            o.destroy();
        }
        self.inp.dropped = v;
        self.dirty = true;
    }
    fn drag_offer(&self) -> Option<DragOffer> {
        self.device.as_ref().and_then(|d| d.data().drag_offer())
    }
    /// Says that files are welcome. The desktop has the last word on moving or
    /// copying, as it knows which keys are held down.
    fn welcome(&mut self) {
        let Some(o) = self.drag_offer() else { return };
        let (ok, ours) = o.with_mime_types(|m| (m.iter().any(|x| x == LIST), m.iter().any(|x| x == OURS)));
        let ok = ok && self.app.drops() != Drops::No;
        o.accept_mime_type(o.serial, ok.then(|| LIST.into()));
        if ok {
            o.set_actions(DndAction::Copy | DndAction::Move, if ours { DndAction::Move } else { DndAction::Copy });
        }
        self.inp.dragging = ok;
        self.inp.mouse = (o.x as f32, o.y as f32);
        self.dirty = true;
    }

    /// Tells the desktop about our menu bar and see-through areas when they change.
    fn sync_shell(&mut self) {
        let Some(s) = &self.sienna else { return };
        let menus = self.app.menus();
        if menus != self.menus || self.menus_sent.is_empty() {
            let j = serde_json::to_string(&menus).unwrap_or_default();
            if j != self.menus_sent {
                send_json(s, &j);
                s.set_menubar();
                self.menus_sent = j;
            }
            self.menus = menus;
        }
        let f = self.app.frost(self.size.0 as f32, self.size.1 as f32);
        if f != self.frost_sent {
            let r = f.unwrap_or_default();
            s.set_frost(r.x as i32, r.y as i32, r.w.ceil() as i32, r.h.ceil() as i32);
            self.frost_sent = f;
        }
    }

    fn sync_cursor(&mut self) {
        let c = self.mem.cursor;
        if self.shape == Some(c) {
            return;
        }
        if let Some(d) = &self.shape_dev {
            let s = match c {
                Cursor::Arrow => Shape::Default,
                Cursor::Text => Shape::Text,
                Cursor::Hand => Shape::Pointer,
                Cursor::ResizeH => Shape::EwResize,
                Cursor::ResizeV => Shape::NsResize,
                Cursor::Cross => Shape::Crosshair,
                Cursor::Grab => Shape::Grab,
                Cursor::Wait => Shape::Wait,
            };
            d.set_shape(self.enter_serial, s);
            self.shape = Some(c);
        }
    }

    fn key(&mut self, ev: KeyEvent) {
        let k = to_key(&ev, self.inp.mods);
        if !self.app.raw_keys() {
            if let Some(combo) = combo(&k) {
                if let Some(i) = find_shortcut(&self.menus, &combo) {
                    // Text fields handle these themselves, with the usual keys.
                    let own = matches!(i.id.as_str(), "edit.cut" | "edit.copy" | "edit.paste" | "edit.undo" | "edit.redo" | "edit.select-all");
                    if !own {
                        let id = i.id.clone();
                        self.inp.menu.push(id);
                        self.dirty = true;
                        return;
                    }
                }
            }
        }
        self.inp.keys.push(k);
        self.dirty = true;
    }

    /// A menu bar action. Editing commands turn into the matching key press.
    fn menu_action(&mut self, id: String) {
        let edit = match id.as_str() {
            "edit.undo" => Some(('z', false)),
            "edit.redo" => Some(('z', true)),
            "edit.cut" => Some(('x', false)),
            "edit.copy" => Some(('c', false)),
            "edit.paste" => Some(('v', false)),
            "edit.select-all" => Some(('a', false)),
            _ => None,
        };
        match edit {
            Some((c, shift)) if !self.app.raw_keys() => {
                self.inp.keys.push(Key { sym: Sym::Char(c), text: None, mods: Mods { ctrl: true, shift, ..Default::default() } })
            }
            _ => self.inp.menu.push(id),
        }
        self.dirty = true;
    }
}

impl<A: App + 'static> State<A> {
    /// Whoever got the files has them, or nobody did.
    fn drag_over(&mut self, s: &WlDataSource) {
        if self.drag.as_ref().is_some_and(|x| x.0.inner() == s) {
            self.end_drag();
            self.dirty = true;
        }
    }
}

fn set_blocking(p: &impl std::os::fd::AsFd) -> rustix::io::Result<()> {
    let f = rustix::fs::fcntl_getfl(p)?;
    rustix::fs::fcntl_setfl(p, f - rustix::fs::OFlags::NONBLOCK)
}

fn send_json(w: &SiennaWindowV1, j: &str) {
    // One Wayland message holds at most 4096 bytes.
    let mut rest = j;
    loop {
        let mut n = rest.len().min(3000);
        while !rest.is_char_boundary(n) {
            n -= 1;
        }
        let (a, b) = rest.split_at(n);
        w.menu_data(a.to_string());
        if b.is_empty() {
            break;
        }
        rest = b;
    }
}

fn combo(k: &Key) -> Option<String> {
    let name = match k.sym {
        Sym::Char(' ') => "Space".into(),
        Sym::Char(c) => c.to_uppercase().to_string(),
        Sym::Enter => "Enter".into(),
        Sym::Backspace => "Backspace".into(),
        Sym::Delete => "Delete".into(),
        Sym::Up => "Up".into(),
        Sym::Down => "Down".into(),
        Sym::Left => "Left".into(),
        Sym::Right => "Right".into(),
        Sym::F(n) => format!("F{n}"),
        _ => return None,
    };
    let ctrl = k.mods.ctrl || k.mods.logo;
    if !ctrl && !k.mods.alt && !matches!(k.sym, Sym::F(_) | Sym::Delete) {
        return None;
    }
    let mut s = String::new();
    if ctrl {
        s += "Ctrl+";
    }
    if k.mods.alt {
        s += "Alt+";
    }
    if k.mods.shift && !matches!(k.sym, Sym::Char('+')) {
        s += "Shift+";
    }
    Some(s + &name)
}

fn to_key(ev: &KeyEvent, mods: Mods) -> Key {
    let sym = match ev.keysym {
        Keysym::Return | Keysym::KP_Enter => Sym::Enter,
        Keysym::Escape => Sym::Escape,
        Keysym::BackSpace => Sym::Backspace,
        Keysym::Delete | Keysym::KP_Delete => Sym::Delete,
        Keysym::Insert => Sym::Insert,
        Keysym::Tab | Keysym::ISO_Left_Tab => Sym::Tab,
        Keysym::Left | Keysym::KP_Left => Sym::Left,
        Keysym::Right | Keysym::KP_Right => Sym::Right,
        Keysym::Up | Keysym::KP_Up => Sym::Up,
        Keysym::Down | Keysym::KP_Down => Sym::Down,
        Keysym::Home | Keysym::KP_Home => Sym::Home,
        Keysym::End | Keysym::KP_End => Sym::End,
        Keysym::Page_Up | Keysym::KP_Page_Up => Sym::PageUp,
        Keysym::Page_Down | Keysym::KP_Page_Down => Sym::PageDown,
        k => {
            let raw = k.raw();
            if (Keysym::F1.raw()..=Keysym::F12.raw()).contains(&raw) {
                Sym::F((raw - Keysym::F1.raw() + 1) as u8)
            } else {
                k.key_char().map_or(Sym::Other, Sym::Char)
            }
        }
    };
    let text = ev.utf8.clone().filter(|t| !t.is_empty() && !t.chars().any(|c| c.is_control()));
    Key { sym, text, mods }
}

// ------------------------------------------------- Wayland event handling

impl<A: App + 'static> CompositorHandler for State<A> {
    fn scale_factor_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, n: i32) {
        if n != self.scale {
            self.scale = n;
            self.dirty = true;
        }
    }
    fn transform_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: wl_output::Transform) {}
    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {
        self.waiting = false;
    }
    fn surface_enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
    fn surface_leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
}

impl<A: App + 'static> OutputHandler for State<A> {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl<A: App + 'static> WindowHandler for State<A> {
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Window) {
        self.exit = self.app.closing();
        self.dirty = true;
    }
    fn configure(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Window, c: WindowConfigure, _: u32) {
        let w = c.new_size.0.map_or(self.want.0, |v| v.get());
        let h = c.new_size.1.map_or(self.want.1, |v| v.get());
        if !c.is_maximized() && !c.is_fullscreen() && !c.is_tiled() {
            self.want = (w, h);
        }
        self.size = (w.max(60), h.max(40));
        self.inp.active = c.is_activated();
        if !self.inp.active {
            self.repeat = None;
        }
        self.configured = true;
        self.dirty = true;
        // Don't wait for an old frame while the window is being resized.
        self.waiting = false;
    }
}

impl<A: App + 'static> SeatHandler for State<A> {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seats
    }
    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
    fn new_capability(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: wl_seat::WlSeat, cap: Capability) {
        if cap == Capability::Keyboard && self.keyboard.is_none() {
            self.keyboard = self.seats.get_keyboard(qh, &seat, None).ok();
        }
        if cap == Capability::Pointer && self.pointer.is_none() {
            self.pointer = self.seats.get_pointer(qh, &seat).ok();
            if let (Some(m), Some(p)) = (&self.shapes, &self.pointer) {
                self.shape_dev = Some(m.get_shape_device(p, qh));
            }
        }
        if self.device.is_none() {
            self.device = self.dnd.as_ref().map(|d| d.get_data_device(qh, &seat));
        }
        self.seat = Some(seat);
    }
    fn remove_capability(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat, cap: Capability) {
        if cap == Capability::Keyboard {
            if let Some(k) = self.keyboard.take() {
                k.release();
            }
        }
        if cap == Capability::Pointer {
            self.shape_dev = None;
            if let Some(p) = self.pointer.take() {
                p.release();
            }
        }
    }
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl<A: App + 'static> KeyboardHandler for State<A> {
    fn enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: &wl_surface::WlSurface, serial: u32, _: &[u32], _: &[Keysym]) {
        self.serial = serial;
        self.dirty = true;
    }
    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: &wl_surface::WlSurface, _: u32) {
        self.repeat = None;
        self.inp.mods = Mods::default();
        self.dirty = true;
    }
    fn press_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, serial: u32, ev: KeyEvent) {
        self.serial = serial;
        if !ev.keysym.is_modifier_key() {
            self.repeat = Some((ev.clone(), Instant::now() + Duration::from_millis(self.repeat_info.0)));
        }
        self.key(ev);
    }
    fn repeat_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, ev: KeyEvent) {
        self.key(ev);
    }
    fn release_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, ev: KeyEvent) {
        if self.repeat.as_ref().is_some_and(|r| r.0.raw_code == ev.raw_code) {
            self.repeat = None;
        }
    }
    fn update_modifiers(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, m: Modifiers, _: RawModifiers, _: u32) {
        self.inp.mods = Mods { ctrl: m.ctrl, shift: m.shift, alt: m.alt, logo: m.logo };
        self.dirty = true;
    }
    fn update_repeat_info(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, info: RepeatInfo) {
        if let RepeatInfo::Repeat { rate, delay } = info {
            self.repeat_info = (delay as u64, 1000 / rate.get().max(1) as u64);
        }
    }
}

impl<A: App + 'static> PointerHandler for State<A> {
    fn pointer_frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_pointer::WlPointer, evs: &[PointerEvent]) {
        for e in evs {
            let pos = (e.position.0 as f32, e.position.1 as f32);
            match &e.kind {
                PointerEventKind::Enter { serial } => {
                    self.enter_serial = *serial;
                    self.shape = None;
                    self.inp.mouse = pos;
                }
                PointerEventKind::Leave { .. } => {
                    self.inp.mouse = (-1.0, -1.0);
                    self.inp.down = [false; 3];
                }
                PointerEventKind::Motion { .. } => self.inp.mouse = pos,
                PointerEventKind::Press { button, serial, .. } => {
                    self.serial = *serial;
                    self.press_serial = *serial;
                    self.inp.mouse = pos;
                    let b = match button {
                        0x110 => 0,
                        0x111 => 1,
                        _ => 2,
                    };
                    if b == 0 {
                        let (t, p, n) = self.last_click;
                        let near = (p.0 - pos.0).abs() < 5.0 && (p.1 - pos.1).abs() < 5.0;
                        let n = if near && t.elapsed() < Duration::from_millis(420) { n + 1 } else { 1 };
                        self.last_click = (Instant::now(), pos, n);
                        self.inp.clicks = n;
                    }
                    self.inp.down[b] = true;
                    self.inp.pressed[b] = true;
                }
                PointerEventKind::Release { button, .. } => {
                    self.inp.mouse = pos;
                    let b = match button {
                        0x110 => 0,
                        0x111 => 1,
                        _ => 2,
                    };
                    self.inp.down[b] = false;
                    self.inp.released[b] = true;
                }
                PointerEventKind::Axis { horizontal, vertical, .. } => {
                    let f = |a: &sctk::seat::pointer::AxisScroll| {
                        if a.value120 != 0 {
                            a.value120 as f32 / 120.0 * 56.0
                        } else {
                            a.absolute as f32 * if a.discrete != 0 { 3.7 } else { 1.0 }
                        }
                    };
                    self.inp.scroll.0 += f(horizontal);
                    self.inp.scroll.1 += f(vertical);
                }
            }
        }
        self.dirty = true;
    }
}

impl<A: App + 'static> ShmHandler for State<A> {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl<A: App + 'static> DataDeviceHandler for State<A> {
    fn enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice, _: f64, _: f64, _: &wl_surface::WlSurface) {
        self.welcome();
    }
    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {
        self.inp.dragging = false;
        if self.landing.is_none() && self.inp.dropped.is_empty() {
            self.inp.mouse = (-1.0, -1.0);
        }
        self.dirty = true;
    }
    fn motion(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice, _: f64, _: f64) {
        self.welcome();
    }
    fn selection(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {}
    fn drop_performed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {
        let Some(o) = self.drag_offer() else { return };
        self.inp.dragging = false;
        let pipe = o.receive(LIST.into());
        self.landing = Some(o);
        // Files from this very window are known already. Asking ourselves for
        // the list, and waiting for the answer, would never end.
        if let Some((_, v, _)) = &self.drag {
            let v = v.iter().map(|p| p.to_string_lossy().into_owned()).collect();
            return self.land(v);
        }
        let (tx, wake) = (self.landed.0.clone(), self.waker.clone());
        std::thread::spawn(move || {
            let mut b = vec![];
            if let Ok(p) = pipe {
                let _ = set_blocking(&p);
                let _ = p.take(4 << 20).read_to_end(&mut b);
            }
            let v = files::from_list(&String::from_utf8_lossy(&b));
            let _ = tx.send(v.iter().map(|p| p.to_string_lossy().into_owned()).collect());
            wake.wake();
        });
    }
}

impl<A: App + 'static> DataOfferHandler for State<A> {
    fn source_actions(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &mut DragOffer, _: DndAction) {}
    fn selected_action(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &mut DragOffer, _: DndAction) {}
}

impl<A: App + 'static> DataSourceHandler for State<A> {
    fn accept_mime(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource, _: Option<String>) {}
    fn send_request(&mut self, _: &Connection, _: &QueueHandle<Self>, s: &WlDataSource, _: String, mut fd: WritePipe) {
        let copied = self.source.as_ref().filter(|x| x.0.inner() == s).map(|x| x.1.clone());
        let dragged = self.drag.as_ref().filter(|x| x.0.inner() == s).map(|x| files::to_list(&x.1));
        if let Some(t) = copied.or(dragged) {
            std::thread::spawn(move || {
                let _ = set_blocking(&fd);
                let _ = fd.write_all(t.as_bytes());
            });
        }
    }
    fn cancelled(&mut self, _: &Connection, _: &QueueHandle<Self>, s: &WlDataSource) {
        if self.source.as_ref().is_some_and(|x| x.0.inner() == s) {
            self.source = None;
        }
        self.drag_over(s);
    }
    fn dnd_dropped(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource) {}
    fn dnd_finished(&mut self, _: &Connection, _: &QueueHandle<Self>, s: &WlDataSource) {
        self.drag_over(s);
    }
    fn action(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource, _: DndAction) {}
}

impl<A: App + 'static> Dispatch2<SiennaShellV1, State<A>> for Udata {
    fn event(&self, _: &mut State<A>, _: &SiennaShellV1, _: <SiennaShellV1 as wayland_client::Proxy>::Event, _: &Connection, _: &QueueHandle<State<A>>) {}
}
impl<A: App + 'static> Dispatch2<SiennaWindowV1, State<A>> for Udata {
    fn event(&self, st: &mut State<A>, _: &SiennaWindowV1, ev: sienna_window_v1::Event, _: &Connection, _: &QueueHandle<State<A>>) {
        match ev {
            sienna_window_v1::Event::MenuAction { id } => {
                if let Some(o) = st.mem.menu_open.take() {
                    st.mem.menu_result = Some((o, id));
                    st.dirty = true;
                } else {
                    st.menu_action(id);
                }
            }
            sienna_window_v1::Event::MenuClosed => {
                st.mem.menu_open = None;
                st.dirty = true;
            }
        }
    }
}

impl<A: App + 'static> ProvidesRegistryState for State<A> {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState, SeatState];
}

delegate_registry!(@<A: App + 'static> State<A>);
sctk::delegate_dispatch2!(@<A: App + 'static> State<A>);
