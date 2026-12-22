//! The desktop's state, and its side of the Wayland protocols that apps speak.

use crate::backend::Backend;
use crate::protocol;
use crate::shell::ShellUi;
use crate::windows::{Deco, Win};
use sienna_kit::{apps::AppInfo, Rect, Settings};
use smithay::{
    backend::{
        renderer::{utils::on_commit_buffer_handler, ImportDma},
    },
    delegate_compositor, delegate_cursor_shape, delegate_data_control, delegate_data_device, delegate_fractional_scale,
    delegate_idle_inhibit, delegate_kde_decoration, delegate_layer_shell, delegate_output, delegate_pointer_constraints,
    delegate_presentation, delegate_primary_selection, delegate_relative_pointer, delegate_seat, delegate_shm,
    delegate_single_pixel_buffer, delegate_text_input_manager, delegate_viewporter, delegate_xdg_activation, delegate_xdg_decoration,
    delegate_xdg_shell,
    desktop::{layer_map_for_output, LayerSurface, PopupKind, PopupManager, WindowSurfaceType},
    input::{
        keyboard::{KeyboardHandle, XkbConfig},
        pointer::{CursorIcon, CursorImageStatus, PointerHandle},
        Seat, SeatHandler, SeatState,
    },
    output::{Mode, Output, PhysicalProperties, Subpixel},
    reexports::{
        calloop::LoopHandle,
        wayland_protocols::xdg::{
            decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as XdgMode, shell::server::xdg_toplevel,
        },
        wayland_protocols_misc::server_decoration::server::org_kde_kwin_server_decoration_manager::Mode as KdeDefault,
        wayland_server::{
            backend::{ClientData, ClientId, DisconnectReason},
            protocol::{wl_buffer::WlBuffer, wl_data_device_manager::DndAction, wl_data_source::WlDataSource, wl_output::WlOutput, wl_seat::WlSeat, wl_surface::WlSurface},
            Client, DisplayHandle, Resource,
        },
    },
    utils::{Clock, Logical, Monotonic, Point, Serial, Transform, SERIAL_COUNTER},
    wayland::{
        buffer::BufferHandler,
        compositor::{
            get_parent, is_sync_subsurface, with_states, CompositorClientState, CompositorHandler, CompositorState, SurfaceAttributes,
        },
        cursor_shape::CursorShapeManagerState,
        fractional_scale::{with_fractional_scale, FractionalScaleHandler, FractionalScaleManagerState},
        idle_inhibit::{IdleInhibitHandler, IdleInhibitManagerState},
        output::{OutputHandler, OutputManagerState},
        pointer_constraints::{with_pointer_constraint, PointerConstraintsHandler, PointerConstraintsState},
        presentation::PresentationState,
        relative_pointer::RelativePointerManagerState,
        selection::{
            data_device::{
                default_action_chooser, set_data_device_focus, ClientDndGrabHandler, DataDeviceHandler, DataDeviceState, ServerDndGrabHandler,
            },
            primary_selection::{set_primary_focus, PrimarySelectionHandler, PrimarySelectionState},
            wlr_data_control::{DataControlHandler, DataControlState},
            SelectionHandler,
        },
        shell::{
            kde::decoration::{KdeDecorationHandler, KdeDecorationState},
            wlr_layer::{Layer, LayerSurface as WlrLayerSurface, WlrLayerShellHandler, WlrLayerShellState},
            xdg::{
                decoration::{XdgDecorationHandler, XdgDecorationState},
                PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState, XdgToplevelSurfaceData,
            },
        },
        shm::{ShmHandler, ShmState},
        single_pixel_buffer::SinglePixelBufferState,
        tablet_manager::TabletSeatHandler,
        text_input::TextInputManagerState,
        viewporter::ViewporterState,
        xdg_activation::{XdgActivationHandler, XdgActivationState, XdgActivationToken, XdgActivationTokenData},
    },
};
use std::time::Instant;

#[derive(Default)]
pub struct ClientState {
    pub compositor: CompositorClientState,
}
impl ClientData for ClientState {
    fn initialized(&self, _: ClientId) {}
    fn disconnected(&self, _: ClientId, _: DisconnectReason) {}
}

/// What the mouse is dragging, when the desktop handles the drag itself.
#[derive(Debug, Clone)]
pub enum Drag {
    Move { win: u64, grab: (f32, f32), started: bool, from: (f32, f32) },
    Resize { win: u64, edges: (i8, i8), start: Rect, from: (f32, f32) },
    Panel(crate::shell::PanelId),
    Light { win: u64, which: usize },
}

pub struct Sienna {
    pub dh: DisplayHandle,
    pub lh: LoopHandle<'static, Sienna>,
    pub start: Instant,
    pub stop: bool,

    pub compositor_state: CompositorState,
    pub xdg_shell_state: XdgShellState,
    pub layer_shell_state: WlrLayerShellState,
    pub shm_state: ShmState,
    pub sharing: crate::rend::Sharing,
    pub seat_state: SeatState<Sienna>,
    pub data_device_state: DataDeviceState,
    pub primary_state: PrimarySelectionState,
    pub data_control_state: DataControlState,
    pub activation_state: XdgActivationState,
    pub kde_state: KdeDecorationState,
    pub popups: PopupManager,
    _keep: Vec<Box<dyn std::any::Any>>,

    pub seat: Seat<Sienna>,
    pub keyboard: KeyboardHandle<Sienna>,
    pub pointer: PointerHandle<Sienna>,
    pub output: Output,

    pub settings: Settings,
    pub settings_at: Option<std::time::SystemTime>,
    pub apps: Vec<AppInfo>,
    /// Screen size in points, and pixels per point.
    pub size: (f32, f32),
    pub scale: f64,

    /// Bottom to top.
    pub wins: Vec<Win>,
    pub focus: Option<u64>,
    pub next_id: u64,
    pub launching: Vec<(String, Instant)>,

    pub ptr: (f32, f32),
    pub cursor: CursorImageStatus,
    pub shell_cursor: Option<CursorIcon>,
    pub cursor_hidden: bool,
    pub drag: Option<Drag>,
    pub dnd_icon: Option<WlSurface>,
    /// How far an app wants its picture from the pointer.
    pub dnd_at: (i32, i32),
    /// For threads that have something to say.
    pub tell: Option<smithay::reexports::calloop::channel::Sender<crate::system::BusMsg>>,
    pub last_press: (Instant, (f32, f32), u32),
    pub last_input: Instant,
    pub inhibitors: Vec<WlSurface>,

    pub ui: ShellUi,
    pub backend: Option<Backend>,
    /// Apps waiting to hear when the frame being shown reached the screen.
    pub feedback: Option<smithay::desktop::utils::OutputPresentationFeedback>,
    pub frames_shown: u64,
    /// What was found under a pointer that hasn't moved, so it's only said once.
    pub pointer_told: Option<Option<WlSurface>>,
    pub redraw: bool,
    pub last_frame: Instant,
    /// Windows or wallpaper changed, so frosted glass has to be redone too.
    pub scene_dirty: bool,
    pub host: Option<crate::host::Host>,
    pub scanned: Instant,
    pub glass_near: bool,
    pub glass_wall: String,
    pub screenery: crate::frame::Screenery,
    pub shots: Vec<std::path::PathBuf>,
    pub sienna_windows: Vec<protocol::server::sienna_window_v1::SiennaWindowV1>,
    pub bus_notes: std::collections::HashMap<u32, u32>,
    pub apps_seen: Vec<Option<std::time::SystemTime>>,
}

impl Sienna {
    pub fn new(dh: DisplayHandle, lh: LoopHandle<'static, Sienna>, mode: (i32, i32)) -> Self {
        let settings = Settings::load();
        let mut seat_state = SeatState::new();
        let mut seat = seat_state.new_wl_seat(&dh, "seat0");
        let xkb = XkbConfig { layout: &settings.key_layout, ..Default::default() };
        let keyboard = seat
            .add_keyboard(xkb, settings.repeat_delay, settings.repeat_rate)
            .or_else(|_| seat.add_keyboard(XkbConfig::default(), 320, 32))
            .expect("keyboard");
        let pointer = seat.add_pointer();

        let output = Output::new(
            "Sienna-1".into(),
            PhysicalProperties { size: (0, 0).into(), subpixel: Subpixel::None, make: "Sienna".into(), model: "Display".into() },
        );
        let scale = settings.scale.clamp(1.0, 3.0) as f64;
        set_output(&output, mode, scale);
        output.create_global::<Sienna>(&dh);

        let primary_state = PrimarySelectionState::new::<Self>(&dh);
        let data_control_state = DataControlState::new::<Self, _>(&dh, Some(&primary_state), |_| true);
        let keep: Vec<Box<dyn std::any::Any>> = vec![
            Box::new(XdgDecorationState::new::<Self>(&dh)),
            Box::new(FractionalScaleManagerState::new::<Self>(&dh)),
            Box::new(ViewporterState::new::<Self>(&dh)),
            Box::new(CursorShapeManagerState::new::<Self>(&dh)),
            Box::new(RelativePointerManagerState::new::<Self>(&dh)),
            Box::new(PointerConstraintsState::new::<Self>(&dh)),
            Box::new(IdleInhibitManagerState::new::<Self>(&dh)),
            Box::new(PresentationState::new::<Self>(&dh, Clock::<Monotonic>::new().id() as u32)),
            Box::new(SinglePixelBufferState::new::<Self>(&dh)),
            Box::new(TextInputManagerState::new::<Self>(&dh)),
            Box::new(OutputManagerState::new_with_xdg_output::<Self>(&dh)),
        ];
        protocol::init(&dh);

        let now = Instant::now();
        let size = ((mode.0 as f64 / scale) as f32, (mode.1 as f64 / scale) as f32);
        Self {
            compositor_state: CompositorState::new_v6::<Self>(&dh),
            xdg_shell_state: XdgShellState::new::<Self>(&dh),
            layer_shell_state: WlrLayerShellState::new::<Self>(&dh),
            sharing: Default::default(),
            shm_state: ShmState::new::<Self>(
                &dh,
                [smithay::reexports::wayland_server::protocol::wl_shm::Format::Argb8888, smithay::reexports::wayland_server::protocol::wl_shm::Format::Xrgb8888],
            ),
            data_device_state: DataDeviceState::new::<Self>(&dh),
            primary_state,
            data_control_state,
            activation_state: XdgActivationState::new::<Self>(&dh),
            kde_state: KdeDecorationState::new::<Self>(&dh, KdeDefault::Server),
            popups: PopupManager::default(),
            _keep: keep,
            seat_state,
            seat,
            keyboard,
            pointer,
            output,
            settings_at: Settings::mtime(),
            settings,
            apps: sienna_kit::apps::all(),
            size,
            scale,
            wins: vec![],
            focus: None,
            next_id: 1,
            launching: vec![],
            ptr: (size.0 / 2.0, size.1 / 2.0),
            cursor: CursorImageStatus::default_named(),
            shell_cursor: None,
            cursor_hidden: false,
            drag: None,
            dnd_icon: None,
            dnd_at: (0, 0),
            tell: None,
            last_press: (now, (0.0, 0.0), 0),
            last_input: now,
            inhibitors: vec![],
            ui: ShellUi::default(),
            backend: None,
            feedback: None,
            frames_shown: 0,
            pointer_told: None,
            redraw: true,
            last_frame: now,
            scene_dirty: true,
            host: None,
            scanned: now,
            glass_near: true,
            glass_wall: String::new(),
            screenery: Default::default(),
            shots: vec![],
            sienna_windows: vec![],
            bus_notes: Default::default(),
            apps_seen: vec![],
            dh,
            lh,
            start: now,
            stop: false,
        }
    }

    pub fn time(&self) -> f64 {
        self.start.elapsed().as_secs_f64()
    }
    pub fn millis(&self) -> u32 {
        self.start.elapsed().as_millis() as u32
    }
    pub fn queue_redraw(&mut self) {
        self.redraw = true;
        self.scene_dirty = true;
    }

    /// Changes a setting, saves it, and applies it right away.
    pub fn set(&mut self, f: impl FnOnce(&mut Settings)) {
        let before = self.settings.clone();
        self.settings = Settings::change(f);
        self.settings_at = Settings::mtime();
        self.settings_changed(&before);
    }

    pub fn check_settings(&mut self) {
        let m = Settings::mtime();
        if m != self.settings_at {
            self.settings_at = m;
            let before = std::mem::replace(&mut self.settings, Settings::load());
            self.settings_changed(&before);
        }
    }

    fn settings_changed(&mut self, old: &Settings) {
        let s = self.settings.clone();
        if s == *old {
            return;
        }
        if s.key_layout != old.key_layout {
            let kb = self.keyboard.clone();
            let _ = kb.set_xkb_config(self, XkbConfig { layout: &s.key_layout, ..Default::default() });
        }
        if s.repeat_delay != old.repeat_delay || s.repeat_rate != old.repeat_rate {
            self.keyboard.change_repeat_info(s.repeat_rate, s.repeat_delay);
        }
        if s.dark != old.dark || s.accent != old.accent {
            crate::system::apply_theme(&s);
        }
        if s.pointer_speed != old.pointer_speed || s.natural_scroll != old.natural_scroll {
            if let Some(b) = &mut self.backend {
                b.configure_input(&s);
            }
        }
        if s.volume != old.volume || s.muted != old.muted {
            crate::system::set_volume(s.volume, s.muted);
        }
        if (s.scale != old.scale || s.resolution != old.resolution) && self.backend.is_some() {
            self.change_mode(s.resolution, s.scale);
        }
        self.ui.settings_changed(old, &s);
        for w in &mut self.wins {
            w.stale = true;
        }
        self.queue_redraw();
    }

    /// Follows the VM window when it's resized.
    pub fn adopt_screen_size(&mut self) {
        let s = self.settings.scale;
        self.change_mode(None, s);
    }

    fn change_mode(&mut self, res: Option<(u16, u16)>, scale: f32) {
        let Some(b) = &mut self.backend else { return };
        let mode = b.set_mode(res);
        let scale = scale.clamp(1.0, 3.0) as f64;
        self.scale = scale;
        self.size = ((mode.0 as f64 / scale) as f32, (mode.1 as f64 / scale) as f32);
        set_output(&self.output, mode, scale);
        b.reset_scale(scale);
        self.screenery = Default::default();
        for w in &self.wins {
            self.announce_scale(w.toplevel.wl_surface());
        }
        self.ui.resized();
        let area = self.work_area();
        for i in 0..self.wins.len() {
            if self.wins[i].fullscreen || self.wins[i].maximized {
                let r = if self.wins[i].fullscreen { Rect::new(0.0, 0.0, self.size.0, self.size.1) } else { area };
                self.wins[i].place(r);
            } else {
                let r = &mut self.wins[i].rect;
                r.x = r.x.min(area.right() - 80.0).max(area.x - r.w + 80.0);
                r.y = r.y.clamp(area.y, (area.bottom() - 40.0).max(area.y));
            }
        }
        self.queue_redraw();
    }

    pub fn announce_scale(&self, s: &WlSurface) {
        let (scale, int) = (self.scale, self.scale.ceil() as i32);
        with_states(s, |st| {
            smithay::wayland::compositor::send_surface_state(s, st, int, Transform::Normal);
            with_fractional_scale(st, |f| f.set_preferred_scale(scale));
        });
    }

    pub fn win(&self, id: u64) -> Option<&Win> {
        self.wins.iter().find(|w| w.id == id)
    }
    pub fn win_mut(&mut self, id: u64) -> Option<&mut Win> {
        self.wins.iter_mut().find(|w| w.id == id)
    }
    pub fn win_of(&self, s: &WlSurface) -> Option<u64> {
        self.wins.iter().find(|w| w.toplevel.wl_surface() == s).map(|w| w.id)
    }
}

pub fn set_output(o: &Output, mode: (i32, i32), scale: f64) {
    let m = Mode { size: mode.into(), refresh: 60_000 };
    o.change_current_state(Some(m), Some(Transform::Normal), Some(smithay::output::Scale::Fractional(scale)), Some((0, 0).into()));
    o.set_preferred(m);
}

pub fn root_of(s: &WlSurface) -> WlSurface {
    let mut root = s.clone();
    while let Some(p) = get_parent(&root) {
        root = p;
    }
    root
}

// --------------------------------------------------------- surfaces

impl CompositorHandler for Sienna {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }
    fn client_compositor_state<'a>(&self, c: &'a Client) -> &'a CompositorClientState {
        &c.get_data::<ClientState>().unwrap().compositor
    }
    fn new_surface(&mut self, s: &WlSurface) {
        self.announce_scale(s);
    }
    fn commit(&mut self, s: &WlSurface) {
        on_commit_buffer_handler::<Self>(s);
        self.popups.commit(s);
        if !is_sync_subsurface(s) {
            let root = root_of(s);
            if let Some(id) = self.win_of(&root) {
                self.window_committed(id);
            }
        }
        if let Some(PopupKind::Xdg(p)) = self.popups.find_popup(s) {
            if !p.is_initial_configure_sent() {
                let _ = p.send_configure();
            }
        }
        self.layer_committed(s);
        if self.dnd_icon.as_ref() == Some(s) {
            let d = with_states(s, |st| st.cached_state.get::<SurfaceAttributes>().current().buffer_delta.take());
            if let Some(d) = d {
                self.dnd_at = (self.dnd_at.0 + d.x, self.dnd_at.1 + d.y);
            }
        }
        if matches!(&self.cursor, CursorImageStatus::Surface(c) if c == s) {
            with_states(s, |st| {
                let mut g = st.cached_state.get::<SurfaceAttributes>();
                if let Some(d) = g.current().buffer_delta.take() {
                    if let Some(h) = st.data_map.get::<smithay::input::pointer::CursorImageSurfaceData>() {
                        h.lock().unwrap().hotspot -= d;
                    }
                }
            });
        }
        self.queue_redraw();
    }
}

impl Sienna {
    fn layer_committed(&mut self, s: &WlSurface) {
        let out = self.output.clone();
        let mut map = layer_map_for_output(&out);
        let Some(l) = map.layer_for_surface(s, WindowSurfaceType::TOPLEVEL).cloned() else { return };
        map.arrange();
        let sent = with_states(s, |st| {
            st.data_map.get::<smithay::wayland::shell::wlr_layer::LayerSurfaceData>().is_some_and(|d| d.lock().unwrap().initial_configure_sent)
        });
        if !sent {
            l.layer_surface().send_configure();
        }
    }
}

impl BufferHandler for Sienna {
    fn buffer_destroyed(&mut self, _: &WlBuffer) {}
}
impl ShmHandler for Sienna {
    fn shm_state(&self) -> &ShmState {
        &self.shm_state
    }
}
impl OutputHandler for Sienna {}
impl FractionalScaleHandler for Sienna {
    fn new_fractional_scale(&mut self, s: WlSurface) {
        self.announce_scale(&s);
    }
}

// ----------------------------------------------------------- windows

impl XdgShellHandler for Sienna {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }
    fn new_toplevel(&mut self, t: ToplevelSurface) {
        let id = self.next_id;
        self.next_id += 1;
        self.wins.push(Win::new(id, t));
    }
    fn new_popup(&mut self, p: PopupSurface, pos: PositionerState) {
        self.place_popup(&p, pos);
        let _ = self.popups.track_popup(PopupKind::Xdg(p));
    }
    fn reposition_request(&mut self, p: PopupSurface, pos: PositionerState, token: u32) {
        self.place_popup(&p, pos);
        p.send_repositioned(token);
    }
    fn move_request(&mut self, t: ToplevelSurface, _: WlSeat, _: Serial) {
        if let Some(id) = self.win_of(t.wl_surface()) {
            self.start_move(id);
        }
    }
    fn resize_request(&mut self, t: ToplevelSurface, _: WlSeat, _: Serial, e: xdg_toplevel::ResizeEdge) {
        use xdg_toplevel::ResizeEdge as R;
        let edges = match e {
            R::Top => (0, -1),
            R::Bottom => (0, 1),
            R::Left => (-1, 0),
            R::Right => (1, 0),
            R::TopLeft => (-1, -1),
            R::TopRight => (1, -1),
            R::BottomLeft => (-1, 1),
            R::BottomRight => (1, 1),
            _ => return,
        };
        if let Some(id) = self.win_of(t.wl_surface()) {
            self.start_resize(id, edges);
        }
    }
    fn grab(&mut self, p: PopupSurface, _: WlSeat, serial: Serial) {
        use smithay::desktop::{find_popup_root_surface, PopupKeyboardGrab, PopupPointerGrab, PopupUngrabStrategy};
        use smithay::input::pointer::Focus;
        let kind = PopupKind::Xdg(p);
        let Ok(root) = find_popup_root_surface(&kind) else { return };
        let seat = self.seat.clone();
        let Ok(mut grab) = self.popups.grab_popup(root, kind, &seat, serial) else { return };
        let (kb, ptr) = (self.keyboard.clone(), self.pointer.clone());
        if kb.is_grabbed() && !(kb.has_grab(serial) || kb.has_grab(grab.previous_serial().unwrap_or(serial))) {
            grab.ungrab(PopupUngrabStrategy::All);
            return;
        }
        kb.set_focus(self, grab.current_grab(), serial);
        kb.set_grab(self, PopupKeyboardGrab::new(&grab), serial);
        if ptr.is_grabbed() && !(ptr.has_grab(serial) || ptr.has_grab(grab.previous_serial().unwrap_or_else(|| grab.serial()))) {
            grab.ungrab(PopupUngrabStrategy::All);
            return;
        }
        ptr.set_grab(self, PopupPointerGrab::new(&grab), serial, Focus::Keep);
    }
    fn maximize_request(&mut self, t: ToplevelSurface) {
        if let Some(id) = self.win_of(t.wl_surface()) {
            // Asking twice must not undo it.
            if self.win(id).is_some_and(|w| !w.maximized && !w.fullscreen) {
                self.zoom(id);
            }
        }
        t.send_configure();
    }
    fn unmaximize_request(&mut self, t: ToplevelSurface) {
        if let Some(id) = self.win_of(t.wl_surface()) {
            if self.win(id).is_some_and(|w| w.maximized) {
                self.zoom(id);
            }
        }
    }
    fn fullscreen_request(&mut self, t: ToplevelSurface, _: Option<WlOutput>) {
        if let Some(id) = self.win_of(t.wl_surface()) {
            self.set_fullscreen(id, true);
        }
    }
    fn unfullscreen_request(&mut self, t: ToplevelSurface) {
        if let Some(id) = self.win_of(t.wl_surface()) {
            self.set_fullscreen(id, false);
        }
    }
    fn minimize_request(&mut self, t: ToplevelSurface) {
        if let Some(id) = self.win_of(t.wl_surface()) {
            self.minimize(id);
        }
    }
    fn toplevel_destroyed(&mut self, t: ToplevelSurface) {
        if let Some(id) = self.win_of(t.wl_surface()) {
            self.window_gone(id);
        }
    }
    fn app_id_changed(&mut self, t: ToplevelSurface) {
        self.names_changed(&t);
    }
    fn title_changed(&mut self, t: ToplevelSurface) {
        self.names_changed(&t);
    }
}

impl Sienna {
    fn names_changed(&mut self, t: &ToplevelSurface) {
        let (app_id, title) = with_states(t.wl_surface(), |s| {
            let d = s.data_map.get::<XdgToplevelSurfaceData>().unwrap().lock().unwrap();
            (d.app_id.clone().unwrap_or_default(), d.title.clone().unwrap_or_default())
        });
        let app = sienna_kit::apps::match_window(&self.apps, &app_id).cloned();
        let Some(id) = self.win_of(t.wl_surface()) else { return };
        let Some(w) = self.win_mut(id) else { return };
        // Sienna's own apps, and Claude, which runs in Sienna's terminal.
        if app_id.starts_with("sienna-") || app_id == "claude" {
            w.deco = Deco::Unified;
        }
        if w.app_id != app_id {
            w.app = app;
            w.app_id = app_id;
        }
        w.title = title;
        w.stale = true;
        self.ui.bar.dirty = true;
        self.ui.dock.dirty = true;
        self.queue_redraw();
    }

    /// Keeps pop-up menus on screen.
    fn place_popup(&mut self, p: &PopupSurface, pos: PositionerState) {
        let kind = PopupKind::Xdg(p.clone());
        let Ok(root) = smithay::desktop::find_popup_root_surface(&kind) else {
            p.with_pending_state(|s| {
                s.geometry = pos.get_geometry();
                s.positioner = pos;
            });
            return;
        };
        let origin = self.win_of(&root).and_then(|i| self.win(i)).map(|w| w.content().loc()).unwrap_or_default();
        let mut area = smithay::utils::Rectangle::<i32, Logical>::new(
            (0, crate::shell::BAR_H as i32).into(),
            (self.size.0 as i32, self.size.1 as i32 - crate::shell::BAR_H as i32).into(),
        );
        area.loc -= Point::from((origin.0 as i32, origin.1 as i32));
        area.loc -= smithay::desktop::get_popup_toplevel_coords(&kind);
        p.with_pending_state(|s| {
            s.geometry = pos.get_unconstrained_geometry(area);
            s.positioner = pos;
        });
    }
}

pub trait Loc {
    fn loc(&self) -> (f32, f32);
}
impl Loc for Rect {
    fn loc(&self) -> (f32, f32) {
        (self.x, self.y)
    }
}

impl XdgDecorationHandler for Sienna {
    fn new_decoration(&mut self, t: ToplevelSurface) {
        self.server_side(&t, true);
    }
    fn request_mode(&mut self, t: ToplevelSurface, m: XdgMode) {
        // Apps that insist on drawing their own title bar may.
        self.server_side(&t, m != XdgMode::ClientSide);
    }
    fn unset_mode(&mut self, t: ToplevelSurface) {
        self.server_side(&t, true);
    }
}

impl Sienna {
    fn server_side(&mut self, t: &ToplevelSurface, on: bool) {
        let Some(id) = self.win_of(t.wl_surface()) else { return };
        let Some(w) = self.win_mut(id) else { return };
        if w.deco == Deco::Unified {
            return;
        }
        w.set_deco(if on { Deco::Server } else { Deco::Client });
        t.with_pending_state(|s| s.decoration_mode = Some(if on { XdgMode::ServerSide } else { XdgMode::ClientSide }));
        if t.is_initial_configure_sent() {
            t.send_pending_configure();
        }
        self.queue_redraw();
    }
}

impl KdeDecorationHandler for Sienna {
    fn kde_decoration_state(&self) -> &KdeDecorationState {
        &self.kde_state
    }
    fn request_mode(
        &mut self,
        s: &WlSurface,
        d: &smithay::reexports::wayland_protocols_misc::server_decoration::server::org_kde_kwin_server_decoration::OrgKdeKwinServerDecoration,
        m: smithay::reexports::wayland_server::WEnum<
            smithay::reexports::wayland_protocols_misc::server_decoration::server::org_kde_kwin_server_decoration::Mode,
        >,
    ) {
        use smithay::reexports::wayland_protocols_misc::server_decoration::server::org_kde_kwin_server_decoration::Mode as M;
        let smithay::reexports::wayland_server::WEnum::Value(m) = m else { return };
        d.mode(m);
        if let Some(id) = self.win_of(s) {
            if let Some(w) = self.win_mut(id) {
                if w.deco != Deco::Unified {
                    w.set_deco(if m == M::Server { Deco::Server } else { Deco::Client });
                }
            }
        }
    }
}

impl WlrLayerShellHandler for Sienna {
    fn shell_state(&mut self) -> &mut WlrLayerShellState {
        &mut self.layer_shell_state
    }
    fn new_layer_surface(&mut self, s: WlrLayerSurface, _: Option<WlOutput>, _: Layer, ns: String) {
        let out = self.output.clone();
        let _ = layer_map_for_output(&out).map_layer(&LayerSurface::new(s, ns));
    }
    fn layer_destroyed(&mut self, s: WlrLayerSurface) {
        let out = self.output.clone();
        let mut m = layer_map_for_output(&out);
        let l = m.layers().find(|l| l.layer_surface() == &s).cloned();
        if let Some(l) = l {
            m.unmap_layer(&l);
        }
    }
}

// ------------------------------------------------- input and clipboard

impl SeatHandler for Sienna {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;
    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.seat_state
    }
    fn focus_changed(&mut self, seat: &Seat<Self>, f: Option<&WlSurface>) {
        let c = f.and_then(|s| self.dh.get_client(s.id()).ok());
        set_data_device_focus(&self.dh, seat, c.clone());
        set_primary_focus(&self.dh, seat, c);
    }
    fn cursor_image(&mut self, _: &Seat<Self>, i: CursorImageStatus) {
        self.cursor = i;
        self.queue_redraw();
    }
}
impl TabletSeatHandler for Sienna {}
impl SelectionHandler for Sienna {
    type SelectionUserData = ();
}
impl DataDeviceHandler for Sienna {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device_state
    }
    fn action_choice(&mut self, available: DndAction, preferred: DndAction) -> DndAction {
        let want = if self.drag_copies(preferred != DndAction::Move) { DndAction::Copy } else { DndAction::Move };
        if available.contains(want) { want } else { default_action_chooser(available, preferred) }
    }
}
impl ClientDndGrabHandler for Sienna {
    fn started(&mut self, source: Option<WlDataSource>, icon: Option<WlSurface>, _: Seat<Self>) {
        self.dnd_icon = icon;
        self.dnd_at = (0, 0);
        self.app_drag(source.as_ref());
    }
    fn dropped(&mut self, _: Option<WlSurface>, _: bool, _: Seat<Self>) {
        self.dnd_icon = None;
        self.queue_redraw();
    }
}
impl ServerDndGrabHandler for Sienna {
    fn send(&mut self, _: String, fd: std::os::fd::OwnedFd, _: Seat<Self>) {
        let list = sienna_kit::files::to_list(&self.ui.sending);
        std::thread::spawn(move || {
            use std::io::Write;
            let _ = std::fs::File::from(fd).write_all(list.as_bytes());
        });
    }
    fn cancelled(&mut self, _: Seat<Self>) {
        // The window didn't want what came from Windows.
        self.ui.outside_refused = true;
    }
}
impl PrimarySelectionHandler for Sienna {
    fn primary_selection_state(&self) -> &PrimarySelectionState {
        &self.primary_state
    }
}
impl DataControlHandler for Sienna {
    fn data_control_state(&self) -> &DataControlState {
        &self.data_control_state
    }
}
impl XdgActivationHandler for Sienna {
    fn activation_state(&mut self) -> &mut XdgActivationState {
        &mut self.activation_state
    }
    fn request_activation(&mut self, _: XdgActivationToken, d: XdgActivationTokenData, s: WlSurface) {
        if d.timestamp.elapsed().as_secs() < 12 {
            if let Some(id) = self.win_of(&root_of(&s)) {
                self.focus_window(id);
            }
        }
    }
}
impl PointerConstraintsHandler for Sienna {
    fn new_constraint(&mut self, s: &WlSurface, p: &PointerHandle<Self>) {
        if p.current_focus().as_ref() == Some(s) {
            with_pointer_constraint(s, p, |c| {
                if let Some(c) = c {
                    c.activate();
                }
            });
        }
    }
    fn cursor_position_hint(&mut self, s: &WlSurface, _: &PointerHandle<Self>, l: Point<f64, Logical>) {
        if let Some(w) = self.win_of(&root_of(s)).and_then(|i| self.win(i)) {
            let c = w.content();
            self.ptr = (c.x + l.x as f32, c.y + l.y as f32);
        }
    }
}
impl IdleInhibitHandler for Sienna {
    fn inhibit(&mut self, s: WlSurface) {
        self.inhibitors.push(s);
    }
    fn uninhibit(&mut self, s: WlSurface) {
        self.inhibitors.retain(|x| *x != s);
    }
}

pub fn next_serial() -> Serial {
    SERIAL_COUNTER.next_serial()
}

delegate_compositor!(Sienna);
delegate_shm!(Sienna);
delegate_output!(Sienna);
delegate_seat!(Sienna);
delegate_data_device!(Sienna);
delegate_primary_selection!(Sienna);
delegate_data_control!(Sienna);
delegate_xdg_shell!(Sienna);
delegate_xdg_decoration!(Sienna);
delegate_kde_decoration!(Sienna);
delegate_layer_shell!(Sienna);
delegate_xdg_activation!(Sienna);
delegate_fractional_scale!(Sienna);
delegate_viewporter!(Sienna);
delegate_cursor_shape!(Sienna);
delegate_relative_pointer!(Sienna);
delegate_pointer_constraints!(Sienna);
delegate_idle_inhibit!(Sienna);
delegate_presentation!(Sienna);
delegate_single_pixel_buffer!(Sienna);
delegate_text_input_manager!(Sienna);
