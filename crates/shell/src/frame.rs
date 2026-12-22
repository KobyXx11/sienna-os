//! Puts one frame together: pointer, panels, windows, wallpaper.

use crate::backend::Backend;
use crate::render::{prect, Elem, Gfx, Layer, BLUR_DOWN};
use crate::rend::{render_to_image, Rend};
use crate::state::Sienna;
use crate::windows::Motion;
use sienna_kit::{Color, Image, Rect};
use smithay::{
    backend::renderer::{
        element::{surface::{render_elements_from_surface_tree, WaylandSurfaceRenderElement}, Kind},
    },
    desktop::{
        layer_map_for_output,
        utils::{send_frames_surface_tree, take_presentation_feedback_surface_tree, OutputPresentationFeedback},
    },
    input::pointer::{CursorIcon, CursorImageStatus, CursorImageSurfaceData},
    reexports::{
        wayland_protocols::wp::presentation_time::server::wp_presentation_feedback::Kind as Shown,
        wayland_server::{protocol::wl_surface::WlSurface, Resource},
    },
    utils::{Clock, Monotonic, Physical, Point, Time},
    wayland::{
        compositor::{with_states, SurfaceData},
        presentation::Refresh,
        shell::wlr_layer::Layer as Wl,
    },
};
use std::collections::HashMap;
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct Screenery {
    /// Milliseconds spent on panels, windows, glass and the final picture.
    pub spent: [f64; 4],
    pub gfx: Option<Gfx>,
    cursors: HashMap<CursorIcon, (Layer, (f32, f32))>,
    dim: Layer,
    dim_key: (i32, bool),
}

impl Sienna {
    /// True if a frame was drawn.
    pub fn frame(&mut self) {
        self.redraw = false;
        self.last_frame = Instant::now();
        let t0 = Instant::now();
        self.update_panels();
        let t1 = Instant::now();
        let Some(mut backend) = self.backend.take() else { return };
        let mut scr = std::mem::take(&mut self.screenery);
        let fresh;
        {
            let gfx = scr.gfx.get_or_insert_with(|| Gfx::new(self.scale));
            self.update_wallpaper(gfx);
            let r = backend.renderer();
            let mut out: Vec<Elem> = vec![];
            let mut scene: Vec<Elem> = vec![];
            self.scene(r, gfx, &mut scene);
            let t2 = Instant::now();
            if std::mem::take(&mut self.scene_dirty) && self.glass_due() {
                let small = self.small_scene(r, gfx);
                let size = backend.size();
                let r = backend.renderer();
                gfx.update_scene(r, size.into(), &small, self.settings.dark);
            }
            let t3 = Instant::now();
            let r = backend.renderer();
            // Pointer first, then screen dimming, panels, and the windows.
            let mut cur = vec![];
            self.cursor_elements(r, &mut scr.cursors, &mut cur);
            out.append(&mut cur);
            let size = self.size;
            let scale = self.scale;
            let night = self.settings.night_shift;
            let b = self.settings.brightness.clamp(0.3, 1.0);
            if night || b < 0.995 {
                let key = ((b * 200.0) as i32, night);
                if scr.dim_key != key || scr.dim.is_empty() {
                    scr.dim_key = key;
                    let mut i = Image::new(1, 1);
                    let warm = if night { Color::rgba(0.62, 0.30, 0.0, 0.17) } else { Color::CLEAR };
                    let a = 1.0 - b;
                    let c = Color::rgba(warm.r, warm.g, warm.b, warm.a).pack();
                    i.px[0] = sienna_kit::gfx::over(c, Color::black(a).pack());
                    scr.dim.set(i);
                }
                if let Some(e) = scr.dim.element_in(prect(Rect::new(0.0, 0.0, size.0, size.1), scale), 1.0) {
                    out.push(Elem::Tex(e));
                }
            }
            self.panel_elements(gfx, &mut out);
            out.append(&mut scene);
            if !self.shots.is_empty() {
                let px = ((size.0 as f64 * scale).round() as i32, (size.1 as f64 * scale).round() as i32);
                // Leave the pointer out of saved pictures.
                let skip = out.iter().take_while(|e| is_cursor(e)).count();
                if let Some(img) = render_to_image(r, px.into(), &out[skip..]) {
                    for p in std::mem::take(&mut self.shots) {
                        self.save_shot(&img, &p);
                    }
                }
            }
            fresh = backend.present(&out);
            let mut now = [0.0; 4];
            for (i, (a, b)) in [(t0, t1), (t1, t2), (t2, t3), (t3, Instant::now())].iter().enumerate() {
                now[i] = (*b - *a).as_secs_f64() * 1000.0;
                scr.spent[i] += now[i];
            }
            backend.drawn(t0.elapsed(), now);
        }
        self.screenery = scr;
        let waits = matches!(backend, Backend::Screen(_));
        self.backend = Some(backend);
        self.after_frame();
        self.refresh_pointer();
        if fresh {
            self.collect_feedback();
            if !waits {
                self.frame_shown(None);
            }
        }
    }

    /// Apps can ask when exactly a frame of theirs reached the screen. Browsers
    /// and games time their next frames by the answer.
    fn collect_feedback(&mut self) {
        let out = self.output.clone();
        let here = |_: &WlSurface, _: &SurfaceData| Some(out.clone());
        let plain = |_: &WlSurface, _: &SurfaceData| Shown::empty();
        let mut f = OutputPresentationFeedback::new(&out);
        for w in self.wins.iter().filter(|w| w.visible() && !w.gone) {
            w.window.take_presentation_feedback(&mut f, here, plain);
        }
        for l in layer_map_for_output(&out).layers() {
            l.take_presentation_feedback(&mut f, here, plain);
        }
        if let CursorImageStatus::Surface(c) = &self.cursor {
            take_presentation_feedback_surface_tree(c, &mut f, here, plain);
        }
        self.feedback = Some(f);
    }

    /// The last frame is on the screen, since `at` if the graphics driver knows.
    pub fn frame_shown(&mut self, at: Option<Duration>) {
        let Some(mut f) = self.feedback.take() else { return };
        let Some(b) = &self.backend else { return };
        self.frames_shown += 1;
        let (time, flags) = match at {
            Some(t) => (t.into(), Shown::Vsync | Shown::HwClock | Shown::HwCompletion),
            None => (Clock::<Monotonic>::new().now(), Shown::Vsync),
        };
        f.presented::<Time<Monotonic>, Monotonic>(time, Refresh::fixed(b.refresh()), self.frames_shown, flags);
    }

    /// Windows and wallpaper at full size, front first. Runs animations.
    fn scene(&mut self, r: &mut Rend, gfx: &mut Gfx, out: &mut Vec<Elem>) {
        let th = self.theme();
        let (scale, size, focus) = (self.scale, self.size, self.focus);
        let mut moving = false;
        self.layer_elements(r, &[Wl::Overlay, Wl::Top], out);
        let mission = self.ui.mission.is_some();
        if let Some(m) = &mut self.ui.mission {
            m.capture(r, gfx, &th, focus, scale, &mut self.wins);
        }
        let mut thumbs = vec![];
        for w in self.wins.iter_mut().rev() {
            if w.asked_close && w.snap.is_none() && w.visible() && !w.gone {
                w.snap = w.capture(r, gfx, &th, focus == Some(w.id), scale);
            }
            if w.anim.is_some() {
                let genie = matches!(w.anim.as_ref().unwrap().kind, Motion::Genie { back: false, .. });
                if w.animated(r, gfx, &th, focus == Some(w.id) || w.minimized, scale, size, out) {
                    moving = true;
                    continue;
                }
                if genie {
                    if let Some(t) = &w.snap {
                        if let Some(i) = t.picture(r) {
                            let k = 160.0 / i.w.max(i.h) as f32;
                            thumbs.push((w.id, i.resized(((i.w as f32 * k) as usize).max(1), ((i.h as f32 * k) as usize).max(1))));
                        }
                    }
                }
                moving = true;
            }
            if w.visible() && !w.gone && !mission {
                w.elements(r, gfx, &th, focus == Some(w.id), (w.rect.x, w.rect.y), scale, scale, true, out);
            }
        }
        for (id, i) in thumbs {
            self.ui.dock.thumbs.insert(id, std::rc::Rc::new(i));
            self.ui.dock.dirty = true;
            self.ui.dock.items_dirty = true;
        }
        let before = self.wins.len();
        self.wins.retain(|w| !(w.gone && w.anim.is_none()));
        moving |= before != self.wins.len();
        self.layer_elements(r, &[Wl::Bottom, Wl::Background], out);
        let has_files = !self.ui.desk.files.is_empty();
        if has_files {
            if let Some(e) = self.ui.desk.panel.layer.element(0.0, 0.0, scale, 1.0) {
                out.push(Elem::Tex(e));
            }
        }
        if let Some(mut e) = self.ui.desk.wall.element(0.0, 0.0, scale, 1.0) {
            e.opaque = true;
            out.push(Elem::Tex(e));
        }
        if moving {
            self.redraw = true;
            self.scene_dirty = true;
        }
    }

    /// Whether what shows through the frosted panels may have changed. With
    /// no window near them, only the (still) wallpaper is behind the dock and
    /// menu bar, so the last picture is good.
    fn glass_due(&mut self) -> bool {
        let u = &self.ui;
        let open = u.menus.is_some() || u.search.is_some() || u.pad.is_some() || u.control.is_some() || u.notes.center.is_some() || u.running.panel.is_some() || !u.notes.banners.is_empty() || u.switcher.is_some() || u.dialog.is_some() || u.lock.is_some() || u.mission.is_some() || u.osd.is_some();
        let reach = 44.0;
        let bar = Rect::new(0.0, 0.0, self.size.0, crate::shell::BAR_H).inset(-reach);
        let dock = u.dock.rect.inset(-reach);
        let near = self.wins.iter().any(|w| w.visible() && {
            let hit = |p: &Rect| {
                let i = w.rect.intersect(p);
                i.w > 0.0 && i.h > 0.0
            };
            hit(&bar) || hit(&dock)
        });
        let wall = std::mem::replace(&mut self.glass_wall, u.desk.wall_key.clone()) != u.desk.wall_key;
        // One more time after a window has moved away.
        let due = open || near || self.glass_near || wall;
        self.glass_near = near;
        due
    }

    /// The same scene drawn very small, for frosted glass.
    fn small_scene(&mut self, r: &mut Rend, gfx: &mut Gfx) -> Vec<Elem> {
        let th = self.theme();
        let (scale, focus) = (self.scale, self.focus);
        let s = scale / BLUR_DOWN;
        let mut out = vec![];
        if self.ui.lock.is_none() {
            for w in self.wins.iter_mut().rev() {
                if w.visible() && !w.gone && w.anim.is_none() {
                    w.elements(r, gfx, &th, focus == Some(w.id), (w.rect.x, w.rect.y), s, scale, false, &mut out);
                }
            }
        }
        if let Some(mut e) = self.ui.desk.wall.element(0.0, 0.0, scale, 1.0) {
            e.dst = prect(Rect::new(0.0, 0.0, self.size.0, self.size.1), s);
            e.dst.size.w += 1;
            e.dst.size.h += 1;
            e.opaque = true;
            out.push(Elem::Tex(e));
        }
        out
    }

    fn layer_elements(&mut self, r: &mut Rend, which: &[Wl], out: &mut Vec<Elem>) {
        let m = layer_map_for_output(&self.output);
        for l in which {
            for s in m.layers_on(*l).rev() {
                let Some(g) = m.layer_geometry(s) else { continue };
                let loc: Point<i32, Physical> = g.loc.to_f64().to_physical(self.scale).to_i32_round();
                let v: Vec<WaylandSurfaceRenderElement<Rend>> = render_elements_from_surface_tree(r, s.wl_surface(), loc, self.scale, 1.0, Kind::Unspecified);
                out.extend(v.into_iter().map(Elem::Plain));
            }
        }
    }

    /// The pointer, and below it whatever is being dragged.
    fn cursor_elements(&mut self, r: &mut Rend, cache: &mut HashMap<CursorIcon, (Layer, (f32, f32))>, out: &mut Vec<Elem>) {
        self.pointer_elements(r, cache, out);
        let (s, (x, y)) = (self.scale, self.ptr);
        if let Some(icon) = self.dnd_icon.as_ref().filter(|i| i.is_alive()) {
            let at = (x as f64 + self.dnd_at.0 as f64, y as f64 + self.dnd_at.1 as f64);
            let loc: Point<i32, Physical> = ((at.0 * s) as i32, (at.1 * s) as i32).into();
            let v: Vec<WaylandSurfaceRenderElement<Rend>> = render_elements_from_surface_tree(r, icon, loc, s, 0.86, Kind::Unspecified);
            out.extend(v.into_iter().map(Elem::Plain));
        }
        out.extend(self.ui.ghost.as_ref().and_then(|g| g.element((x, y), s)));
    }

    fn pointer_elements(&mut self, r: &mut Rend, cache: &mut HashMap<CursorIcon, (Layer, (f32, f32))>, out: &mut Vec<Elem>) {
        let s = self.scale;
        let (x, y) = self.ptr;
        if let CursorImageStatus::Surface(c) = &self.cursor {
            if !c.is_alive() {
                self.cursor = CursorImageStatus::default_named();
            }
        }
        if self.sync_host_cursor() {
            return; // Windows draws it.
        }
        if self.cursor_hidden && self.shell_cursor.is_none() {
            return;
        }
        let named = match (&self.shell_cursor, &self.cursor) {
            (Some(i), _) => Some(*i),
            (None, CursorImageStatus::Named(i)) => Some(*i),
            (None, CursorImageStatus::Hidden) => return,
            (None, CursorImageStatus::Surface(_)) => None,
        };
        if let Some(i) = named {
            let (l, hot) = cache.entry(i).or_insert_with(|| crate::cursors::draw(i, s));
            let (px, py) = ((x as f64 * s - hot.0 as f64 * s).round() as i32, (y as f64 * s - hot.1 as f64 * s).round() as i32);
            let size = (l.img.w as i32, l.img.h as i32);
            if let Some(mut e) = l.element_in(smithay::utils::Rectangle::new((px, py).into(), size.into()), 1.0) {
                e.kind = Kind::Cursor;
                out.push(Elem::Tex(e));
            }
        } else if let CursorImageStatus::Surface(c) = &self.cursor {
            let hot = with_states(c, |st| st.data_map.get::<CursorImageSurfaceData>().map(|d| d.lock().unwrap().hotspot).unwrap_or_default());
            let loc: Point<i32, Physical> = (((x as f64 - hot.x as f64) * s).round() as i32, ((y as f64 - hot.y as f64) * s).round() as i32).into();
            let v: Vec<WaylandSurfaceRenderElement<Rend>> = render_elements_from_surface_tree(r, c, loc, s, 1.0, Kind::Cursor);
            out.extend(v.into_iter().map(Elem::Plain));
        }
    }

    /// Tells apps they can draw again.
    fn after_frame(&mut self) {
        let t = self.start.elapsed();
        let out = self.output.clone();
        for w in self.wins.iter().filter(|w| w.mapped && !w.gone) {
            // Hidden windows draw slowly, to save power.
            let slow = if w.minimized { Some(Duration::from_millis(900)) } else { Some(Duration::ZERO) };
            w.window.send_frame(&out, t, slow, |_, _| Some(out.clone()));
        }
        for l in layer_map_for_output(&out).layers() {
            l.send_frame(&out, t, Some(Duration::ZERO), |_, _| Some(out.clone()));
        }
        if let CursorImageStatus::Surface(c) = &self.cursor {
            send_frames_surface_tree(c, &out, t, Some(Duration::ZERO), |_, _| Some(out.clone()));
        }
    }

    pub fn screenshot(&mut self, _area: bool) {
        let dir = sienna_kit::files::home().join("Pictures/Screenshots");
        let _ = std::fs::create_dir_all(&dir);
        let n = chrono::Local::now().format("Screenshot %Y-%m-%d at %H.%M.%S.png").to_string();
        self.shots.push(dir.join(n));
        self.queue_redraw();
    }

    fn save_shot(&mut self, img: &Image, p: &std::path::Path) {
        let (img, p2) = (img.clone(), p.to_path_buf());
        if p.starts_with(sienna_kit::files::home().join("Pictures")) {
            let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
            self.notify("Screenshot saved", &name, "sienna-photos", &p.to_string_lossy());
            std::thread::spawn(move || {
                let _ = img.save_png(&p2);
            });
        } else {
            let _ = img.save_png(&p2);
        }
    }
}

fn is_cursor(e: &Elem) -> bool {
    use smithay::backend::renderer::element::Element;
    e.kind() == Kind::Cursor
}
