//! App windows: placement, focus, moving, resizing, snapping, minimising, and
//! how each one is drawn.

use crate::render::{Elem, Gfx, GenieElem, Layer, ClipSurface, TexElem};
use crate::shell::{BAR_H, dock};
use crate::state::{next_serial, Drag, Sienna};
use crate::rend::{Rend, Tex};
use sienna_kit::{apps::AppInfo, Align, Canvas, Color, Menu, Radii, Rect, TextStyle, Theme};
use smithay::{
    backend::renderer::{
        element::{
            surface::{render_elements_from_surface_tree, WaylandSurfaceRenderElement},
            Id, Kind,
        },
        utils::{with_renderer_surface_state, CommitCounter},
        Texture,
    },
    desktop::{utils::under_from_surface_tree, PopupManager, Window, WindowSurfaceType},
    reexports::{wayland_protocols::xdg::shell::server::xdg_toplevel::State as Tl, wayland_server::protocol::wl_surface::WlSurface},
    utils::{Logical, Physical, Point, Rectangle, Size},
    wayland::{
        compositor::with_states,
        shell::xdg::{SurfaceCachedState, ToplevelSurface},
    },
};
use std::time::Instant;

pub const TITLE_H: f32 = 28.0;
pub const RADIUS: f32 = 11.0;

/// Who draws the title bar.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Deco {
    /// Sienna's own apps: full-window content with the three buttons on top.
    Unified,
    /// The desktop draws a title bar above the app.
    Server,
    /// The app draws its own.
    Client,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Motion {
    Open,
    Close,
    Genie { to: Rect, back: bool },
    /// From an old size and place to the new one.
    Morph { from: Rect },
}

pub struct Anim {
    pub kind: Motion,
    pub start: Instant,
    pub secs: f32,
    pub tex: Option<Tex>,
}

impl Anim {
    pub fn new(kind: Motion, secs: f32) -> Self {
        Self { kind, start: Instant::now(), secs, tex: None }
    }
    pub fn t(&self) -> f32 {
        (self.start.elapsed().as_secs_f32() / self.secs).min(1.0)
    }
}

pub struct Win {
    pub id: u64,
    pub window: Window,
    pub toplevel: ToplevelSurface,
    /// The whole frame, title bar included.
    pub rect: Rect,
    pub deco: Deco,
    pub mapped: bool,
    pub gone: bool,
    pub minimized: bool,
    pub maximized: bool,
    pub fullscreen: bool,
    pub tiled: bool,
    pub restore: Option<Rect>,
    /// Edges that stay put while the app catches up with a resize.
    pub pin: Option<(Option<f32>, Option<f32>)>,
    pub app_id: String,
    pub title: String,
    pub app: Option<AppInfo>,
    pub menus: Vec<Menu>,
    pub lights_at: (f32, f32),
    pub frost: Option<Rect>,
    pub hover_lights: bool,
    pub press_light: Option<usize>,
    pub anim: Option<Anim>,
    /// Picture of the window from when it was minimised.
    pub snap: Option<Tex>,
    pub snap_layer: Layer,
    pub used: u64,
    /// The title bar needs drawing again.
    pub stale: bool,
    pub bar: Layer,
    ids: [Id; 3],
    pub asked_close: bool,
}

impl Win {
    pub fn new(id: u64, t: ToplevelSurface) -> Self {
        Self {
            id,
            window: Window::new_wayland_window(t.clone()),
            toplevel: t,
            rect: Rect::default(),
            deco: Deco::Client,
            mapped: false,
            gone: false,
            minimized: false,
            maximized: false,
            fullscreen: false,
            tiled: false,
            restore: None,
            pin: None,
            app_id: String::new(),
            title: String::new(),
            app: None,
            menus: vec![],
            lights_at: (20.0, 20.0),
            frost: None,
            hover_lights: false,
            press_light: None,
            anim: None,
            snap: None,
            snap_layer: Layer::default(),
            used: 0,
            stale: true,
            bar: Layer::default(),
            ids: [Id::new(), Id::new(), Id::new()],
            asked_close: false,
        }
    }
    pub fn title_h(&self) -> f32 {
        if self.deco == Deco::Server && !self.fullscreen {
            TITLE_H
        } else {
            0.0
        }
    }
    /// Where the app's own content is.
    pub fn content(&self) -> Rect {
        let h = self.title_h();
        Rect::new(self.rect.x, self.rect.y + h, self.rect.w, self.rect.h - h)
    }
    pub fn radius(&self) -> f32 {
        if self.fullscreen || self.maximized {
            0.0
        } else {
            RADIUS
        }
    }
    pub fn visible(&self) -> bool {
        self.mapped && !self.minimized
    }
    pub fn set_deco(&mut self, d: Deco) {
        if self.deco != d {
            let c = self.content();
            self.deco = d;
            if self.mapped {
                self.rect = Rect::new(c.x, c.y - self.title_h(), c.w, c.h + self.title_h());
            }
            self.stale = true;
        }
    }
    pub fn name(&self) -> String {
        match &self.app {
            Some(a) => a.name.clone(),
            None => {
                let id = self.app_id.to_lowercase();
                if let Some(n) = id.strip_suffix(".exe") {
                    // A Windows program: "my tool.exe" reads "My Tool".
                    return n.split([' ', '_']).filter(|w| !w.is_empty()).map(|w| w[..1].to_uppercase() + &w[1..]).collect::<Vec<_>>().join(" ");
                }
                match id.as_str() {
                    "sienna-swap" => return "Swap to Windows".into(),
                    "sienna-delete" => return "Delete App".into(),
                    _ => {}
                }
                let n = self.app_id.rsplit('.').next().unwrap_or("").to_string();
                if n.is_empty() {
                    if self.title.is_empty() { "App".into() } else { self.title.clone() }
                } else {
                    let mut c = n.chars();
                    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or(n)
                }
            }
        }
    }
    pub fn icon(&self) -> String {
        self.app.as_ref().map(|a| a.icon.clone()).filter(|i| !i.is_empty()).unwrap_or_else(|| {
            if self.app_id.to_lowercase().ends_with(".exe") || self.app_id == "sienna-swap" {
                "sienna-winapps".into()
            } else if self.app_id == "sienna-delete" {
                "sienna-trash".into()
            } else {
                self.app_id.clone()
            }
        })
    }
    /// A question from Sienna itself, not an app: it stays out of the Dock.
    pub fn question(&self) -> bool {
        matches!(self.app_id.as_str(), "sienna-swap" | "sienna-delete")
    }
    /// What groups windows of the same app in the dock.
    pub fn group(&self) -> String {
        self.app.as_ref().map(|a| a.id.clone()).unwrap_or_else(|| self.app_id.clone())
    }

    /// Moves and sizes the window, asking the app to follow.
    pub fn place(&mut self, r: Rect) {
        let th = self.title_h();
        self.rect.x = r.x;
        self.rect.y = r.y;
        self.ask_size(r.w, r.h - th);
        if self.maximized || self.fullscreen || self.tiled {
            self.rect = r;
        }
    }
    pub fn ask_size(&mut self, w: f32, h: f32) {
        let (max, full, tiled) = (self.maximized, self.fullscreen, self.tiled);
        self.toplevel.with_pending_state(|s| {
            s.size = Some((w.round().max(1.0) as i32, h.round().max(1.0) as i32).into());
            for (on, st) in [(max, Tl::Maximized), (full, Tl::Fullscreen)] {
                if on {
                    s.states.set(st);
                } else {
                    s.states.unset(st);
                }
            }
            for e in [Tl::TiledLeft, Tl::TiledRight, Tl::TiledTop, Tl::TiledBottom] {
                if tiled {
                    s.states.set(e);
                } else {
                    s.states.unset(e);
                }
            }
        });
        self.toplevel.send_pending_configure();
    }
    pub fn activate(&self, on: bool) {
        self.toplevel.with_pending_state(|s| {
            if on {
                s.states.set(Tl::Activated);
            } else {
                s.states.unset(Tl::Activated);
            }
        });
        if self.toplevel.is_initial_configure_sent() {
            self.toplevel.send_pending_configure();
        }
    }
    pub fn size_limits(&self) -> (Size<i32, Logical>, Size<i32, Logical>) {
        with_states(self.toplevel.wl_surface(), |s| {
            let mut c = s.cached_state.get::<SurfaceCachedState>();
            (c.current().min_size, c.current().max_size)
        })
    }
    pub fn resizable(&self) -> bool {
        let (mi, ma) = self.size_limits();
        !(mi.w > 0 && mi.w == ma.w && mi.h > 0 && mi.h == ma.h)
    }

    /// Centre of button `i` (close, minimise, zoom), in screen points.
    pub fn light(&self, i: usize) -> (f32, f32) {
        let (x, y) = if self.deco == Deco::Server { (14.0, 14.0) } else { self.lights_at };
        (self.rect.x + x + i as f32 * 20.0, self.rect.y + y)
    }
    pub fn has_lights(&self) -> bool {
        self.deco != Deco::Client && !self.fullscreen && self.lights_at.0 >= 0.0
    }

    /// Surface under a point, with that surface's own origin.
    pub fn surface_at(&self, x: f32, y: f32) -> Option<(WlSurface, Point<f64, Logical>)> {
        let c = self.content();
        let geo = self.window.geometry();
        let origin = Point::<f64, Logical>::from((c.x as f64, c.y as f64)) - geo.loc.to_f64();
        let p = Point::<f64, Logical>::from((x as f64, y as f64));
        for (popup, loc) in PopupManager::popups_for_surface(self.toplevel.wl_surface()) {
            let off = geo.loc + loc - popup.geometry().loc;
            if let Some((s, l)) = under_from_surface_tree(popup.wl_surface(), p - origin, off, WindowSurfaceType::ALL) {
                return Some((s, l.to_f64() + origin));
            }
        }
        if !c.contains(x, y) {
            return None;
        }
        under_from_surface_tree(self.toplevel.wl_surface(), p - origin, (0, 0), WindowSurfaceType::ALL)
            .map(|(s, l)| (s, l.to_f64() + origin))
    }
}

/// Draws the three window buttons.
pub fn draw_lights(cv: &mut Canvas, x: f32, y: f32, active: bool, hover: bool, press: Option<usize>, zoomable: bool, dark: bool) {
    let cols = [(0xff5f57, 0xe0443e, 0x7d1610), (0xfebc2e, 0xd89f1f, 0x865a00), (0x28c840, 0x1aab29, 0x0b650d)];
    for (i, (c, e, g)) in cols.iter().enumerate() {
        let cx = x + i as f32 * 20.0;
        let on = (active || hover) && (i != 2 || zoomable);
        let (mut fill, edge) = if on {
            (Color::hex(*c), Color::hex(*e))
        } else if dark {
            (Color::hex(0x4d4d50), Color::hex(0x424245))
        } else {
            (Color::hex(0xd3d3d6), Color::hex(0xbfbfc3))
        };
        if press == Some(i) {
            fill = fill.mix(Color::BLACK, 0.22);
        }
        cv.circle(cx, y, 6.0, fill);
        cv.stroke(Rect::new(cx - 6.0, y - 6.0, 12.0, 12.0), 6.0, 0.6, edge);
        if hover && on {
            let g = Color::hex(*g).alpha(0.82);
            match i {
                0 => {
                    cv.line(cx - 2.3, y - 2.3, cx + 2.3, y + 2.3, 1.25, g);
                    cv.line(cx + 2.3, y - 2.3, cx - 2.3, y + 2.3, 1.25, g);
                }
                1 => cv.line(cx - 3.0, y, cx + 3.0, y, 1.35, g),
                _ => {
                    let mut pb = tiny_skia::PathBuilder::new();
                    pb.move_to(cx - 2.8, y - 1.0);
                    pb.line_to(cx - 2.8, y + 2.8);
                    pb.line_to(cx + 1.0, y + 2.8);
                    pb.close();
                    pb.move_to(cx + 2.8, y + 1.0);
                    pb.line_to(cx + 2.8, y - 2.8);
                    pb.line_to(cx - 1.0, y - 2.8);
                    pb.close();
                    if let Some(p) = pb.finish() {
                        cv.fill_path(&p, g);
                    }
                }
            }
        }
    }
}

impl Win {
    fn paint_bar(&mut self, th: &Theme, active: bool, scale: f64) {
        self.stale = false;
        let (hover, press) = (self.hover_lights, self.press_light);
        let zoomable = self.resizable();
        if self.deco == Deco::Server {
            let (w, title) = (self.rect.w, self.title.clone());
            let r = self.radius();
            self.bar.paint(w, TITLE_H, scale, |cv| {
                let bg = if active { th.toolbar } else { th.window };
                cv.fill(Rect::new(0.0, 0.0, w, TITLE_H), Radii::top(r), bg);
                if th.dark {
                    cv.rect(Rect::new(r, 0.0, w - 2.0 * r, cv.hairline()), Color::white(0.10));
                }
                cv.rect(Rect::new(0.0, TITLE_H - cv.hairline(), w, cv.hairline()), th.line);
                draw_lights(cv, 14.0, 14.0, active, hover, press, zoomable, th.dark);
                let st = TextStyle::new(13.0, if active { th.text } else { th.text3 }).semibold();
                cv.text(Rect::new(76.0, 0.0, (w - 152.0).max(0.0), TITLE_H), &title, &st, Align::Center);
            });
        } else {
            self.bar.paint(60.0, 20.0, scale, |cv| draw_lights(cv, 10.0, 10.0, active, hover, press, zoomable, th.dark));
        }
    }

    /// Everything that makes up the window, front first, at any scale. `at`
    /// is where the frame's top left goes.
    #[allow(clippy::too_many_arguments)]
    pub fn elements(&mut self, r: &mut Rend, gfx: &mut Gfx, th: &Theme, active: bool, at: (f32, f32), scale: f64, screen: f64, popups: bool, out: &mut Vec<Elem>) {
        let frame = Rect::new(at.0, at.1, self.rect.w, self.rect.h);
        let c = Rect::new(at.0, at.1 + self.title_h(), self.rect.w, self.rect.h - self.title_h());
        let geo = self.window.geometry();
        let origin: Point<f64, Physical> =
            Point::from(((c.x as f64 - geo.loc.x as f64) * scale, (c.y as f64 - geo.loc.y as f64) * scale));
        let surface = self.toplevel.wl_surface().clone();
        if popups {
            for (p, loc) in PopupManager::popups_for_surface(&surface) {
                let off = (geo.loc + loc - p.geometry().loc).to_f64().to_physical(scale);
                let v: Vec<WaylandSurfaceRenderElement<Rend>> =
                    render_elements_from_surface_tree(r, p.wl_surface(), (origin + off).to_i32_round::<i32>(), scale, 1.0, Kind::Unspecified);
                out.extend(v.into_iter().map(Elem::Plain));
            }
        }
        let rad = self.radius();
        if self.has_lights() || self.deco == Deco::Server && !self.fullscreen {
            if self.stale || self.bar.is_empty() || (self.deco == Deco::Server && self.bar.img.w != (self.rect.w as f64 * screen).round() as usize) {
                self.paint_bar(th, active, screen);
            }
            let (bx, by, bw, bh) = if self.deco == Deco::Server {
                (frame.x, frame.y, frame.w, TITLE_H)
            } else {
                (frame.x + self.lights_at.0 - 10.0, frame.y + self.lights_at.1 - 10.0, 60.0, 20.0)
            };
            if let Some(mut e) = self.bar.element_in(crate::render::prect(Rect::new(bx, by, bw, bh), scale), 1.0) {
                e.opaque = false;
                out.push(Elem::Tex(e));
            }
        }
        let radii = if self.deco == Deco::Server && !self.fullscreen { [0.0, 0.0, rad, rad] } else { [rad; 4] };
        let clip = gfx.clip_for(c, radii, scale);
        let v: Vec<WaylandSurfaceRenderElement<Rend>> =
            render_elements_from_surface_tree(r, &surface, origin.to_i32_round::<i32>(), scale, 1.0, Kind::Unspecified);
        out.extend(v.into_iter().map(|inner| Elem::Clipped(ClipSurface { inner, clip: clip.clone() })));
        if let Some(f) = self.frost {
            let area = f.offset(c.x, c.y).intersect(&c);
            // The picture behind the sidebar follows the window's real place.
            let real = f.offset(self.content().x, self.content().y).intersect(&self.content());
            if let Some(mut g) = gfx.glass(true, &self.ids[1], real, Some(clip), screen, 1.0) {
                g.dst = crate::render::prect(area, scale);
                out.push(Elem::Tex(g));
            }
        }
        if !self.fullscreen {
            let which = if active { &gfx.shadow_active } else { &gfx.shadow_idle };
            out.push(Elem::Shadow(gfx.shadow(&self.ids[0], frame, which, scale, 1.0)));
        }
    }

    /// Takes a picture of the window for animations and thumbnails.
    pub fn capture(&mut self, r: &mut Rend, gfx: &mut Gfx, th: &Theme, active: bool, scale: f64) -> Option<Tex> {
        let mut v = vec![];
        let keep = (self.fullscreen, self.maximized);
        self.elements(r, gfx, th, active, (0.0, 0.0), scale, scale, false, &mut v);
        (self.fullscreen, self.maximized) = keep;
        v.retain(|e| !matches!(e, Elem::Shadow(_)));
        let size: Size<i32, Physical> =
            (((self.rect.w as f64 * scale).round() as i32).max(1), ((self.rect.h as f64 * scale).round() as i32).max(1)).into();
        crate::rend::render_to_texture(r, size, &v)
    }

    /// Draws the window mid-animation. Returns false once it has finished.
    pub fn animated(&mut self, r: &mut Rend, gfx: &mut Gfx, th: &Theme, active: bool, scale: f64, screen: (f32, f32), out: &mut Vec<Elem>) -> bool {
        let Some(mut a) = self.anim.take() else { return false };
        if a.tex.is_none() {
            a.tex = match a.kind {
                Motion::Close => self.snap.take(),
                Motion::Genie { back: true, .. } => self.snap.take().or_else(|| self.capture(r, gfx, th, active, scale)),
                _ => self.capture(r, gfx, th, active, scale),
            };
            a.start = Instant::now();
        }
        let t = a.t();
        let Some(tex) = a.tex.clone() else { return false };
        let done = t >= 1.0;
        let mut commit = CommitCounter::from((t * 100_000.0) as usize + 1);
        commit.increment();
        let quad = |rect: Rect, alpha: f32, id: &Id| TexElem {
            id: id.clone(),
            commit,
            src: Rectangle::from_size(tex.size().to_f64()),
            tex: tex.clone(),
            dst: crate::render::prect(rect, scale),
            alpha,
            opaque: false,
            clip: None,
            kind: Kind::Unspecified,
        };
        let shrink = |r: Rect, k: f32| Rect::new(r.cx() - r.w * k / 2.0, r.cy() - r.h * k / 2.0, r.w * k, r.h * k);
        let out_cubic = 1.0 - (1.0 - t).powi(3);
        match a.kind {
            Motion::Open => {
                let k = 0.90 + 0.10 * out_cubic;
                let rect = shrink(self.rect, k);
                let al = (t * 2.2).min(1.0);
                out.push(Elem::Tex(quad(rect, al, &self.ids[2])));
                out.push(Elem::Shadow(gfx.shadow(&self.ids[0], rect, &gfx.shadow_active, scale, al)));
            }
            Motion::Close => {
                let k = 1.0 - 0.07 * out_cubic;
                let rect = shrink(self.rect, k);
                out.push(Elem::Tex(quad(rect, 1.0 - t, &self.ids[2])));
                out.push(Elem::Shadow(gfx.shadow(&self.ids[0], rect, &gfx.shadow_active, scale, (1.0 - t) * 0.8)));
            }
            Motion::Morph { from } => {
                let e = if t < 0.5 { 4.0 * t * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(3) / 2.0 };
                let l = |a: f32, b: f32| a + (b - a) * e;
                let to = self.rect;
                let rect = Rect::new(l(from.x, to.x), l(from.y, to.y), l(from.w, to.w), l(from.h, to.h));
                out.push(Elem::Tex(quad(rect, 1.0, &self.ids[2])));
                out.push(Elem::Shadow(gfx.shadow(&self.ids[0], rect, &gfx.shadow_active, scale, 1.0)));
            }
            Motion::Genie { to, back } => {
                let x0 = self.rect.x.min(to.x) - 2.0;
                let y0 = self.rect.y.min(to.y) - 2.0;
                let x1 = self.rect.right().max(to.right()) + 2.0;
                let y1 = self.rect.bottom().max(to.bottom()) + 2.0;
                let area = Rect::new(x0, y0, x1 - x0, y1 - y0).intersect(&Rect::new(0.0, 0.0, screen.0, screen.1));
                out.push(Elem::Genie(GenieElem {
                    id: self.ids[2].clone(),
                    commit,
                    tex: tex.clone(),
                    from: self.rect,
                    to,
                    t: if back { 1.0 - t } else { t },
                    area: crate::render::prect(area, scale),
                    scale,
                }));
            }
        }
        if !done {
            self.anim = Some(a);
        } else if matches!(a.kind, Motion::Genie { back: false, .. }) {
            self.snap = Some(tex);
        }
        !done
    }
}

// ------------------------------------------------------ window management

impl Sienna {
    /// The part of the screen windows can fill.
    pub fn work_area(&self) -> Rect {
        let bottom = if self.settings.dock_autohide { 4.0 } else { dock::height(&self.settings) + 8.0 };
        Rect::new(0.0, BAR_H, self.size.0, self.size.1 - BAR_H - bottom)
    }

    pub fn window_committed(&mut self, id: u64) {
        let area = self.work_area();
        let i = self.wins.iter().position(|w| w.id == id).unwrap();
        self.wins[i].window.on_commit();
        let w = &mut self.wins[i];
        if !w.toplevel.is_initial_configure_sent() {
            w.toplevel.with_pending_state(|s| {
                s.states.set(Tl::Activated);
                s.bounds = Some((area.w as i32, area.h as i32).into());
            });
            w.toplevel.send_configure();
            return;
        }
        let has_buffer = with_renderer_surface_state(w.toplevel.wl_surface(), |s| s.buffer().is_some()).unwrap_or(false);
        if !has_buffer {
            if w.mapped {
                w.mapped = false;
                w.minimized = false;
                if self.focus == Some(id) {
                    self.focus = None;
                    self.focus_next();
                }
                self.ui.dock.dirty = true;
            }
            return;
        }
        let geo = w.window.geometry();
        let th = w.title_h();
        let (gw, gh) = (geo.size.w as f32, geo.size.h as f32 + th);
        if !w.mapped {
            w.mapped = true;
            // Games often ask for the whole screen before they show anything.
            let filled = (w.fullscreen || w.maximized).then_some(w.rect);
            w.rect.w = gw;
            w.rect.h = gh;
            let parent = w.toplevel.parent();
            let base = parent.and_then(|p| self.win_of(&p)).and_then(|p| self.win(p)).map(|p| p.rect);
            let n = self.wins.iter().filter(|w| w.visible()).count().saturating_sub(1);
            let w = &mut self.wins[i];
            let fit = area.inset_xy(10.0, 10.0);
            if filled.is_none() && (w.rect.w > area.w || w.rect.h > area.h) {
                // Bigger than the screen: ask for something that fits.
                w.ask_size(w.rect.w.min(fit.w), w.rect.h.min(fit.h) - th);
                w.rect.w = w.rect.w.min(fit.w);
                w.rect.h = w.rect.h.min(fit.h);
            }
            let (cx, cy) = match base {
                Some(p) => (p.cx(), p.cy()),
                None if w.question() => (area.cx(), area.y + area.h * 0.42),
                None => {
                    let k = (n % 7) as f32 * 26.0;
                    (area.cx() + k - if n > 0 { 40.0 } else { 0.0 }, area.y + area.h * 0.47 + k * 0.8)
                }
            };
            w.rect.x = (cx - w.rect.w / 2.0).clamp(area.x, (area.right() - w.rect.w).max(area.x)).round();
            w.rect.y = (cy - w.rect.h / 2.0).clamp(area.y, (area.bottom() - w.rect.h).max(area.y)).round();
            if let Some(r) = filled {
                w.rect = r;
            }
            w.stale = true;
            if self.settings.animations {
                w.anim = Some(Anim::new(Motion::Open, 0.20));
            }
            let g = w.group();
            self.launching.retain(|l| l.0 != g);
            self.ui.dock.dirty = true;
            if self.ui.lock.is_none() {
                self.focus_window(id);
            }
            return;
        }
        if w.maximized || w.fullscreen || w.tiled {
            // Keep the frame we asked for even if the app rounds its size.
            return;
        }
        if (w.rect.w - gw).abs() > 0.5 || (w.rect.h - gh).abs() > 0.5 {
            if let Some((r, b)) = w.pin {
                if let Some(r) = r {
                    w.rect.x = r - gw;
                }
                if let Some(b) = b {
                    w.rect.y = b - gh;
                }
            }
            w.rect.w = gw;
            w.rect.h = gh;
        }
        if !matches!(self.drag, Some(Drag::Resize { win, .. }) if win == id) {
            self.wins[i].pin = None;
        }
    }

    pub fn window_gone(&mut self, id: u64) {
        let Some(i) = self.wins.iter().position(|w| w.id == id) else { return };
        let w = &mut self.wins[i];
        w.gone = true;
        let fade = w.visible() && w.snap.is_some() && self.settings.animations;
        if fade {
            w.anim = Some(Anim::new(Motion::Close, 0.14));
            w.mapped = false;
        } else {
            self.wins.remove(i);
        }
        if matches!(&self.drag, Some(Drag::Move { win, .. } | Drag::Resize { win, .. } | Drag::Light { win, .. }) if *win == id) {
            self.drag = None;
        }
        self.ui.dock.dirty = true;
        if self.focus == Some(id) {
            self.focus = None;
            self.focus_next();
        }
        self.queue_redraw();
    }

    /// Gives the keyboard to whichever window was used last.
    pub fn focus_next(&mut self) {
        let next = self.wins.iter().filter(|w| w.visible() && !w.gone).max_by_key(|w| w.used).map(|w| w.id);
        match next {
            Some(id) => self.focus_window(id),
            None => {
                self.focus = None;
                let kb = self.keyboard.clone();
                kb.set_focus(self, None, next_serial());
                self.ui.bar.dirty = true;
            }
        }
    }

    pub fn focus_window(&mut self, id: u64) {
        let Some(i) = self.wins.iter().position(|w| w.id == id) else { return };
        if self.wins[i].gone {
            return;
        }
        if self.wins[i].minimized {
            self.restore(id);
            return;
        }
        // Dialogs stay above the window they belong to.
        let mut group = vec![id];
        let mut k = 0;
        while k < group.len() {
            let s = self.win(group[k]).unwrap().toplevel.wl_surface().clone();
            for w in &self.wins {
                if w.toplevel.parent().as_ref() == Some(&s) && w.visible() && !group.contains(&w.id) {
                    group.push(w.id);
                }
            }
            k += 1;
        }
        for g in &group {
            if let Some(p) = self.wins.iter().position(|w| w.id == *g) {
                let w = self.wins.remove(p);
                self.wins.push(w);
            }
        }
        let top = *group.last().unwrap();
        let old = self.focus.replace(top);
        let now = self.next_id;
        self.next_id += 1;
        for w in &mut self.wins {
            if w.id == top {
                w.used = now;
            }
            if w.id == top || Some(w.id) == old {
                w.stale = true;
                w.activate(w.id == top);
            }
        }
        let s = self.win(top).map(|w| w.toplevel.wl_surface().clone());
        let kb = self.keyboard.clone();
        if self.ui.takes_keys() {
            self.ui.refocus = Some(top);
        } else {
            kb.set_focus(self, s, next_serial());
        }
        self.ui.bar.dirty = true;
        self.ui.dock.dirty = true;
        self.queue_redraw();
    }

    /// Hands the keyboard back to the focused window after a panel closes.
    pub fn return_focus(&mut self) {
        let s = self.focus.and_then(|f| self.win(f)).filter(|w| w.visible()).map(|w| w.toplevel.wl_surface().clone());
        let kb = self.keyboard.clone();
        kb.set_focus(self, s, next_serial());
    }

    pub fn close_window(&mut self, id: u64) {
        if let Some(w) = self.win_mut(id) {
            w.asked_close = true;
            w.toplevel.send_close();
        }
        self.queue_redraw();
    }

    pub fn start_move(&mut self, id: u64) {
        if self.drag.is_some() || self.ui.lock.is_some() {
            return;
        }
        let (x, y) = self.ptr;
        let Some(w) = self.win(id) else { return };
        if w.fullscreen {
            return;
        }
        let grab = (x - w.rect.x, y - w.rect.y);
        self.release_pointer();
        self.drag = Some(Drag::Move { win: id, grab, started: false, from: (x, y) });
        self.focus_window(id);
    }
    pub fn start_resize(&mut self, id: u64, edges: (i8, i8)) {
        let Some(w) = self.win(id) else { return };
        if w.fullscreen || !w.resizable() {
            return;
        }
        let start = w.rect;
        self.release_pointer();
        self.drag = Some(Drag::Resize { win: id, edges, start, from: self.ptr });
        self.focus_window(id);
        if let Some(w) = self.win_mut(id) {
            w.maximized = false;
            w.tiled = false;
            w.restore = None;
            w.toplevel.with_pending_state(|s| {
                s.states.set(Tl::Resizing);
            });
        }
    }
    /// Takes the mouse away from whatever app has it.
    pub fn release_pointer(&mut self) {
        let p = self.pointer.clone();
        let t = self.millis();
        p.unset_grab(self, next_serial(), t);
    }

    pub fn drag_moved(&mut self) {
        let (x, y) = self.ptr;
        let area = self.work_area();
        let screen = self.size;
        match self.drag.clone() {
            Some(Drag::Move { win, mut grab, started, from }) => {
                if !started && (x - from.0).abs() < 4.0 && (y - from.1).abs() < 4.0 {
                    return;
                }
                let Some(w) = self.win_mut(win) else { return };
                if w.maximized || w.tiled {
                    // Pull it off the edge at its old size, still under the pointer.
                    let old = w.restore.take().unwrap_or(w.rect);
                    let fx = (grab.0 / w.rect.w.max(1.0)).clamp(0.0, 1.0);
                    grab = ((old.w * fx).clamp(70.0f32.min(old.w), old.w), grab.1.min(old.h - 4.0));
                    w.maximized = false;
                    w.tiled = false;
                    w.rect.w = old.w;
                    w.rect.h = old.h;
                    w.stale = true;
                    let th = w.title_h();
                    w.ask_size(old.w, old.h - th);
                }
                w.rect.x = (x - grab.0).round();
                w.rect.y = (y - grab.1).round().clamp(BAR_H, screen.1 - 30.0);
                self.drag = Some(Drag::Move { win, grab, started: true, from });
                // Touching an edge offers to snap there.
                let hint = if x <= 1.0 && y > BAR_H + 60.0 {
                    Some(Rect::new(area.x, area.y, area.w / 2.0, area.h))
                } else if x >= screen.0 - 2.0 && y > BAR_H + 60.0 {
                    Some(Rect::new(area.cx(), area.y, area.w / 2.0, area.h))
                } else if x <= 1.0 {
                    Some(Rect::new(area.x, area.y, area.w / 2.0, area.h / 2.0))
                } else if x >= screen.0 - 2.0 {
                    Some(Rect::new(area.cx(), area.y, area.w / 2.0, area.h / 2.0))
                } else if y <= 2.0 {
                    Some(area)
                } else {
                    None
                };
                self.ui.set_hint(hint);
            }
            Some(Drag::Resize { win, edges, start, from }) => {
                let (dx, dy) = (x - from.0, y - from.1);
                let Some(w) = self.win_mut(win) else { return };
                let th = w.title_h();
                let (mi, ma) = w.size_limits();
                let lim = |v: f32, lo: i32, hi: i32, floor: f32| {
                    let v = v.max(lo as f32).max(floor);
                    if hi > 0 { v.min(hi as f32) } else { v }
                };
                let nw = lim(start.w + dx * edges.0 as f32, mi.w, ma.w, 120.0);
                let nh = lim(start.h - th + dy * edges.1 as f32, mi.h, ma.h, 60.0) + th;
                w.pin = Some(((edges.0 < 0).then_some(start.right()), (edges.1 < 0).then_some(start.bottom())));
                w.ask_size(nw, nh - th);
            }
            _ => {}
        }
        self.queue_redraw();
    }

    pub fn drag_ended(&mut self) {
        match self.drag.take() {
            Some(Drag::Move { win, started: true, .. }) => {
                if let Some(r) = self.ui.take_hint() {
                    let max = r == self.work_area();
                    self.tile(win, r, max);
                }
            }
            Some(Drag::Resize { win, .. }) => {
                if let Some(w) = self.win_mut(win) {
                    w.toplevel.with_pending_state(|s| {
                        s.states.unset(Tl::Resizing);
                    });
                    w.toplevel.send_pending_configure();
                }
            }
            _ => {}
        }
        self.queue_redraw();
    }

    /// Puts a window in part of the screen, remembering where it was.
    pub fn tile(&mut self, id: u64, r: Rect, max: bool) {
        let anim = self.settings.animations;
        let Some(w) = self.win_mut(id) else { return };
        if !w.resizable() {
            return;
        }
        let from = w.rect;
        if !w.maximized && !w.tiled {
            // Before its first picture a window has no size to go back to.
            w.restore = w.mapped.then_some(w.rect);
        }
        w.maximized = max;
        w.tiled = !max;
        w.stale = true;
        w.place(r);
        if anim {
            w.anim = Some(Anim::new(Motion::Morph { from }, 0.22));
        }
        self.queue_redraw();
    }

    /// The green button: fill the screen, or go back.
    pub fn zoom(&mut self, id: u64) {
        let area = self.work_area();
        let anim = self.settings.animations;
        let Some(w) = self.win_mut(id) else { return };
        if w.fullscreen {
            return self.set_fullscreen(id, false);
        }
        if w.maximized || w.tiled {
            let from = w.rect;
            let r = w.restore.take().unwrap_or_else(|| area.inset_xy(area.w * 0.12, area.h * 0.1));
            w.maximized = false;
            w.tiled = false;
            w.stale = true;
            w.place(r);
            w.rect = r;
            if anim {
                w.anim = Some(Anim::new(Motion::Morph { from }, 0.22));
            }
            self.queue_redraw();
        } else {
            self.tile(id, area, true);
        }
    }

    pub fn set_fullscreen(&mut self, id: u64, on: bool) {
        let (sw, sh) = self.size;
        let area = self.work_area();
        let Some(w) = self.win_mut(id) else { return };
        if w.fullscreen == on {
            w.toplevel.send_configure();
            return;
        }
        if on {
            if w.restore.is_none() && w.mapped {
                w.restore = Some(w.rect);
            }
            w.maximized = false;
            w.tiled = false;
            w.fullscreen = true;
            w.place(Rect::new(0.0, 0.0, sw, sh));
        } else {
            w.fullscreen = false;
            let r = w.restore.take().unwrap_or_else(|| area.inset_xy(area.w * 0.12, area.h * 0.1));
            w.place(r);
            w.rect = r;
        }
        w.stale = true;
        w.toplevel.send_configure();
        self.ui.bar.dirty = true;
        self.queue_redraw();
    }

    pub fn minimize(&mut self, id: u64) {
        let to = self.ui.dock.minimize_target(self.size, &self.settings, &self.wins, id);
        let anim = self.settings.animations;
        let Some(w) = self.win_mut(id) else { return };
        if w.minimized || !w.mapped {
            return;
        }
        w.minimized = true;
        w.used = 0;
        w.anim = Some(Anim::new(Motion::Genie { to, back: false }, if anim { 0.42 } else { 0.01 }));
        w.activate(false);
        self.ui.dock.dirty = true;
        if self.focus == Some(id) {
            self.focus = None;
            self.focus_next();
        }
        self.queue_redraw();
    }
    pub fn restore(&mut self, id: u64) {
        let to = self.ui.dock.minimize_target(self.size, &self.settings, &self.wins, id);
        let anim = self.settings.animations;
        let Some(w) = self.win_mut(id) else { return };
        if !w.minimized {
            return;
        }
        w.minimized = false;
        w.stale = true;
        w.anim = Some(Anim::new(Motion::Genie { to, back: true }, if anim { 0.36 } else { 0.01 }));
        self.ui.dock.dirty = true;
        self.focus_window(id);
    }

    /// Brings all of an app's windows forward, or starts it.
    pub fn activate_app(&mut self, app: &str) {
        let mut ids: Vec<(u64, u64, bool)> =
            self.wins.iter().filter(|w| w.mapped && !w.gone && w.group() == app).map(|w| (w.used, w.id, w.minimized)).collect();
        ids.sort();
        if ids.is_empty() {
            self.launch(app, &[]);
            return;
        }
        let shown: Vec<u64> = ids.iter().filter(|i| !i.2).map(|i| i.1).collect();
        if shown.is_empty() {
            self.restore(ids.last().unwrap().1);
        } else {
            for i in shown {
                self.focus_window(i);
            }
        }
    }

    pub fn window_menu(&mut self, id: u64) {
        let Some(w) = self.win(id) else { return };
        use sienna_kit::MenuItem as M;
        let z = if w.maximized || w.tiled { "Restore Size" } else { "Fill Screen" };
        let items = vec![
            M::new("zoom", z),
            M::new("full", "Enter Full Screen"),
            M::sep(),
            M::new("left", "Left Half"),
            M::new("right", "Right Half"),
            M::new("top", "Top Half"),
            M::new("bottom", "Bottom Half"),
            M::sep(),
            M::new("min", "Minimise"),
            M::new("close", "Close"),
        ];
        let (x, y) = self.ptr;
        self.open_menu(crate::shell::MenuOwner::Window(id), x, y, 0.0, items);
    }

    pub fn window_action(&mut self, id: u64, what: &str) {
        let a = self.work_area();
        match what {
            "zoom" => self.zoom(id),
            "full" => {
                let on = self.win(id).is_some_and(|w| w.fullscreen);
                self.set_fullscreen(id, !on)
            }
            "left" => self.tile(id, Rect::new(a.x, a.y, a.w / 2.0, a.h), false),
            "right" => self.tile(id, Rect::new(a.cx(), a.y, a.w / 2.0, a.h), false),
            "top" => self.tile(id, Rect::new(a.x, a.y, a.w, a.h / 2.0), false),
            "bottom" => self.tile(id, Rect::new(a.x, a.cy(), a.w, a.h / 2.0), false),
            "min" => self.minimize(id),
            "close" => self.close_window(id),
            _ => {}
        }
    }
}
