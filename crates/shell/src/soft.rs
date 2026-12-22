//! Draws the desktop with the processor alone, in plain Rust.
//!
//! A virtual machine has no graphics card. Going through a pretend one works
//! out every pixel with a small program; here whole lines are copied or
//! blended at once, which is many times quicker and needs no graphics driver.

use crate::render::{Clip, Elem, PRect};
use crate::state::Sienna;
use sienna_kit::Image;
use smithay::{
    backend::{
        allocator::{dmabuf::Dmabuf, Fourcc},
        drm::{DrmDevice, DrmDeviceFd, DrmSurface, PlaneConfig, PlaneDamageClips, PlaneState},
        renderer::{damage::OutputDamageTracker, sync::SyncPoint, Color32F, ContextId, DebugFlags, Frame, ImportDma, ImportDmaWl, ImportMem, ImportMemWl, Renderer, RendererSuper, Texture, TextureFilter},
    },
    reexports::{
        drm::{
            control::{connector, crtc, dumbbuffer::{DumbBuffer, DumbMapping}, framebuffer, Device as ControlDevice, Mode as DrmMode},
            Device as BasicDevice,
        },
        wayland_server::protocol::{wl_buffer::WlBuffer, wl_shm},
    },
    utils::{Buffer, Physical, Point, Rectangle, Size, Transform},
    wayland::{compositor::SurfaceData, shm::with_buffer_contents},
};
use std::{error::Error, sync::Arc};

pub type Rend = Soft;

#[derive(Debug)]
pub struct Fail(&'static str);
impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl Error for Fail {}

// -------------------------------------------------------------- pictures

/// Something that can be drawn: one of the desktop's own pictures, or the
/// memory an app has put its window in. Neither is copied.
#[derive(Clone)]
pub struct Tex {
    from: From,
    opaque: bool,
}

#[derive(Clone)]
enum From {
    Picture(Arc<Image>),
    App(WlBuffer, i32, i32),
}

impl Tex {
    pub fn new(img: Arc<Image>) -> Self {
        Self { from: From::Picture(img), opaque: false }
    }
    /// The pixels, if this is one of the desktop's own pictures.
    pub fn picture(&self, _: &mut Rend) -> Option<Arc<Image>> {
        match &self.from {
            From::Picture(i) => Some(i.clone()),
            From::App(..) => None,
        }
    }
    fn view<T>(&self, f: impl FnOnce(View) -> T) -> Option<T> {
        match &self.from {
            From::Picture(i) => Some(f(View { px: &i.px, stride: i.w, w: i.w, h: i.h, opaque: self.opaque })),
            From::App(b, ..) => with_buffer_contents(b, |p, len, d| {
                let (o, s, w, h) = (d.offset.max(0) as usize, d.stride.max(0) as usize, d.width.max(0) as usize, d.height.max(0) as usize);
                if w == 0 || h == 0 || s < w * 4 || o + s * (h - 1) + w * 4 > len {
                    return None;
                }
                // The memory stays mapped for as long as this closure runs.
                let p = unsafe { p.add(o) };
                if p as usize % 4 == 0 && s % 4 == 0 {
                    let px = unsafe { std::slice::from_raw_parts(p as *const u32, (s * (h - 1)) / 4 + w) };
                    return Some(f(View { px, stride: s / 4, w, h, opaque: self.opaque }));
                }
                let mut tidy = vec![0u32; w * h];
                for y in 0..h {
                    unsafe { std::ptr::copy_nonoverlapping(p.add(y * s), tidy[y * w..].as_mut_ptr() as *mut u8, w * 4) };
                }
                Some(f(View { px: &tidy, stride: w, w, h, opaque: self.opaque }))
            })
            .ok()
            .flatten(),
        }
    }
}

impl std::fmt::Debug for Tex {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "Tex({}x{})", self.width(), self.height())
    }
}
impl Texture for Tex {
    fn width(&self) -> u32 {
        match &self.from {
            From::Picture(i) => i.w as u32,
            From::App(_, w, _) => *w as u32,
        }
    }
    fn height(&self) -> u32 {
        match &self.from {
            From::Picture(i) => i.h as u32,
            From::App(_, _, h) => *h as u32,
        }
    }
    fn format(&self) -> Option<Fourcc> {
        Some(if self.opaque { Fourcc::Xrgb8888 } else { Fourcc::Argb8888 })
    }
}

#[derive(Clone, Copy)]
struct View<'a> {
    px: &'a [u32],
    stride: usize,
    w: usize,
    h: usize,
    opaque: bool,
}
impl<'a> View<'a> {
    fn row(&self, y: usize) -> &'a [u32] {
        &self.px[y * self.stride..y * self.stride + self.w]
    }
}

/// The picture being drawn on.
pub struct Fb<'b> {
    px: &'b mut [u32],
    w: usize,
    h: usize,
}
impl<'b> Fb<'b> {
    pub fn on(i: &'b mut Image) -> Self {
        Self { px: &mut i.px, w: i.w, h: i.h }
    }
}
impl std::fmt::Debug for Fb<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "Fb({}x{})", self.w, self.h)
    }
}
impl Texture for Fb<'_> {
    fn width(&self) -> u32 {
        self.w as u32
    }
    fn height(&self) -> u32 {
        self.h as u32
    }
    fn format(&self) -> Option<Fourcc> {
        Some(Fourcc::Argb8888)
    }
}

// ---------------------------------------------------------------- pixels

const M: u32 = 0x00ff_00ff;
const SOLID: u32 = 0xff00_0000;

/// All four channels times a / 255, rounded.
#[inline(always)]
fn fade(p: u32, a: u32) -> u32 {
    let rb = (p & M) * a + 0x0080_0080;
    let ag = ((p >> 8) & M) * a + 0x0080_0080;
    (((rb + ((rb >> 8) & M)) >> 8) & M) | ((ag + ((ag >> 8) & M)) & !M)
}

/// Adds channel by channel; a channel that's full stays full.
#[inline(always)]
fn add8(a: [u32; 8], b: [u32; 8]) -> [u32; 8] {
    // Same size and any bit pattern is fine, so this only changes the view.
    let (a, b): ([u8; 32], [u8; 32]) = unsafe { (std::mem::transmute(a), std::mem::transmute(b)) };
    let mut o = [0u8; 32];
    for i in 0..32 {
        o[i] = a[i].saturating_add(b[i]);
    }
    unsafe { std::mem::transmute(o) }
}

#[inline(always)]
fn over(d: u32, s: u32) -> u32 {
    let t = fade(d, 255 - (s >> 24)).to_le_bytes();
    let s = s.to_le_bytes();
    u32::from_le_bytes([t[0].saturating_add(s[0]), t[1].saturating_add(s[1]), t[2].saturating_add(s[2]), t[3].saturating_add(s[3])])
}

#[inline(always)]
fn over8(d: &mut [u32; 8], s: [u32; 8]) {
    let (mut all, mut any) = (!0u32, 0u32);
    for v in s {
        all &= v;
        any |= v;
    }
    if all >= SOLID {
        *d = s;
    } else if any != 0 {
        let mut t = [0u32; 8];
        for i in 0..8 {
            t[i] = fade(d[i], 255 - (s[i] >> 24));
        }
        *d = add8(t, s);
    }
}

/// Puts one line of pixels on top of another.
fn line(dst: &mut [u32], src: &[u32], opaque: bool, alpha: u32) {
    if opaque && alpha == 255 {
        for (d, s) in dst.iter_mut().zip(src) {
            *d = s | SOLID;
        }
        return;
    }
    let full = if opaque { SOLID } else { 0 };
    let n = dst.len().min(src.len());
    let (dst, src) = (&mut dst[..n], &src[..n]);
    let (mut dc, mut sc) = (dst.chunks_exact_mut(8), src.chunks_exact(8));
    for (d, s) in (&mut dc).zip(&mut sc) {
        let d: &mut [u32; 8] = d.try_into().unwrap();
        let mut s: [u32; 8] = s.try_into().unwrap();
        if alpha != 255 {
            for v in &mut s {
                *v = fade(*v | full, alpha);
            }
        }
        over8(d, s);
    }
    for (d, s) in dc.into_remainder().iter_mut().zip(sc.remainder()) {
        *d = over(*d, if alpha == 255 { *s } else { fade(*s | full, alpha) });
    }
}

/// Between two lines: t is 0 for all of `a`, 256 for all of `b`.
fn mix_line(out: &mut [u32], a: &[u32], b: &[u32], t: u32) {
    for ((o, a), b) in out.iter_mut().zip(a).zip(b) {
        *o = mix(*a, *b, t);
    }
}
#[inline(always)]
fn mix(a: u32, b: u32, t: u32) -> u32 {
    let u = 256 - t;
    let rb = (((a & M) * u + (b & M) * t) >> 8) & M;
    let ag = (((a >> 8) & M) * u + ((b >> 8) & M) * t) & !M;
    rb | ag
}

/// How much of each pixel of a line lies inside a rounded rectangle, 0 to 255.
fn cover(c: &Clip, x0: i32, y: i32, out: &mut [u32]) {
    let (hw, hh) = (c.rect[2] * 0.5, c.rect[3] * 0.5);
    let py = y as f32 + 0.5 - (c.rect[1] + hh);
    for (i, o) in out.iter_mut().enumerate() {
        let px = (x0 + i as i32) as f32 + 0.5 - (c.rect[0] + hw);
        let r = match (py < 0.0, px < 0.0) {
            (true, true) => c.radii[0],
            (true, false) => c.radii[1],
            (false, false) => c.radii[2],
            (false, true) => c.radii[3],
        };
        let (qx, qy) = (px.abs() - hw + r, py.abs() - hh + r);
        let d = qx.max(qy).min(0.0) + (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() - r;
        *o = ((0.5 - d).clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
    }
}

// --------------------------------------------------------------- scaling

/// Line buffers kept between uses.
#[derive(Default, Debug)]
struct Scratch {
    /// For each pixel across: the two source pixels it lies between, and where.
    xs: Vec<[u32; 3]>,
    two: [(i32, Vec<u32>); 2],
    out: Vec<u32>,
    cov: Vec<u32>,
}

/// Source pixels under one screen line, for a picture shown at another size.
struct Scaler {
    y0: f64,
    step: f64,
    lo: i32,
    hi: i32,
    /// Above 1 when shrinking: how many samples to average each way.
    taps: usize,
}

fn taps(step: f64) -> usize {
    match step {
        s if s >= 3.0 => 4,
        s if s >= 1.5 => 2,
        _ => 1,
    }
}

impl Scaler {
    fn new(v: &View, j: &Job, area: PRect, s: &mut Scratch) -> Self {
        let (sx, sy) = (j.src.size.w / j.dst.size.w.max(1) as f64, j.src.size.h / j.dst.size.h.max(1) as f64);
        let taps = taps(sx.max(sy));
        // Don't pick up pixels outside the wanted part, unless that's fine.
        let edge = |at: f64, len: f64, max: usize| -> (i32, i32) {
            let max = max as i32 - 1;
            if j.free { (0, max) } else { ((at + 0.01).floor().clamp(0.0, max as f64) as i32, ((at + len - 0.01).ceil() as i32 - 1).clamp(0, max)) }
        };
        let (xlo, xhi) = edge(j.src.loc.x, j.src.size.w, v.w);
        let (lo, hi) = edge(j.src.loc.y, j.src.size.h, v.h);
        s.xs.clear();
        for x in area.loc.x..area.loc.x + area.size.w {
            let mid = j.src.loc.x + ((x - j.dst.loc.x) as f64 + 0.5) * sx;
            if taps == 1 {
                let u = mid - 0.5;
                let i = u.floor();
                s.xs.push([(i as i32).clamp(xlo, xhi) as u32, (i as i32 + 1).clamp(xlo, xhi) as u32, ((u - i) * 256.0) as u32]);
            } else {
                for k in 0..taps {
                    let u = mid + ((k as f64 + 0.5) / taps as f64 - 0.5) * sx;
                    s.xs.push([(u.floor() as i32).clamp(xlo, xhi) as u32, 0, 0]);
                }
            }
        }
        s.two[0].0 = -1;
        s.two[1].0 = -1;
        s.out.clear();
        s.out.resize(area.size.w as usize, 0);
        Self { y0: j.src.loc.y - j.dst.loc.y as f64 * sy, step: sy, lo, hi, taps }
    }
    /// Works out one line into `s.out`.
    fn line(&self, v: &View, y: i32, s: &mut Scratch) {
        let mid = self.y0 + (y as f64 + 0.5) * self.step;
        if self.taps == 1 {
            let u = mid - 0.5;
            let i = u.floor();
            let t = ((u - i) * 256.0) as u32;
            let (a, b) = ((i as i32).clamp(self.lo, self.hi), (i as i32 + 1).clamp(self.lo, self.hi));
            let ia = self.across(v, a, None, s);
            if t == 0 || a == b {
                let Scratch { two, out, .. } = s;
                out.copy_from_slice(&two[ia].1);
                return;
            }
            let ib = self.across(v, b, Some(ia), s);
            let Scratch { two, out, .. } = s;
            mix_line(out, &two[ia].1, &two[ib].1, t);
            return;
        }
        let n = self.taps;
        let shift = if n == 2 { 2 } else { 4 };
        let mut rows: [&[u32]; 4] = [&[]; 4];
        for (k, r) in rows.iter_mut().take(n).enumerate() {
            let u = mid + ((k as f64 + 0.5) / n as f64 - 0.5) * self.step;
            *r = v.row((u.floor() as i32).clamp(self.lo, self.hi) as usize);
        }
        let half = if n == 2 { 0x0002_0002 } else { 0x0008_0008 };
        for (o, xs) in s.out.iter_mut().zip(s.xs.chunks_exact(n)) {
            let (mut rb, mut ag) = (half, half);
            for r in &rows[..n] {
                for x in xs {
                    let p = r[x[0] as usize];
                    rb += p & M;
                    ag += (p >> 8) & M;
                }
            }
            *o = ((rb >> shift) & M) | (((ag >> shift) & M) << 8);
        }
    }
    /// One source line stretched sideways. Neighbouring screen lines often
    /// need the same ones, so the last two are kept.
    fn across(&self, v: &View, y: i32, busy: Option<usize>, s: &mut Scratch) -> usize {
        if let Some(i) = s.two.iter().position(|r| r.0 == y) {
            return i;
        }
        let i = match busy {
            Some(b) => 1 - b,
            // Replace the one that's further back.
            None => (s.two[1].0 < s.two[0].0) as usize,
        };
        let row = v.row(y as usize);
        let Scratch { xs, two, .. } = s;
        let (at, out) = &mut two[i];
        *at = y;
        out.clear();
        out.extend(xs.iter().map(|[a, b, t]| mix(row[*a as usize], row[*b as usize], *t)));
        i
    }
}

// --------------------------------------------------------------- drawing

struct Job<'a> {
    src: Rectangle<f64, Buffer>,
    dst: PRect,
    turn: Transform,
    alpha: u32,
    /// Treat the picture as having no see-through parts.
    solid: bool,
    /// Smoothing may look past the edge of `src`.
    free: bool,
    round: Option<&'a Clip>,
}

impl Fb<'_> {
    fn bounds(&self) -> PRect {
        Rectangle::from_size((self.w as i32, self.h as i32).into())
    }
    /// Draws the part of a job that falls in `area` (screen pixels).
    fn draw(&mut self, v: View, j: &Job, area: PRect, s: &mut Scratch) {
        let Some(area) = area.intersection(j.dst).and_then(|a| a.intersection(self.bounds())) else { return };
        if area.is_empty() || j.alpha == 0 {
            return;
        }
        let opaque = v.opaque || j.solid;
        let (x0, n) = (area.loc.x as usize, area.size.w as usize);
        let rows = area.loc.y..area.loc.y + area.size.h;
        if j.turn != Transform::Normal {
            s.out.clear();
            s.out.resize(n, 0);
            let one: Size<f64, Physical> = (1.0, 1.0).into();
            let back = j.turn.invert();
            for y in rows {
                for i in 0..n {
                    let p: Point<f64, Physical> = (((x0 + i) as f64 + 0.5 - j.dst.loc.x as f64) / j.dst.size.w as f64, (y as f64 + 0.5 - j.dst.loc.y as f64) / j.dst.size.h as f64).into();
                    let q = back.transform_point_in(p, &one);
                    let (u, w) = ((j.src.loc.x + q.x * j.src.size.w) as usize, (j.src.loc.y + q.y * j.src.size.h) as usize);
                    s.out[i] = v.row(w.min(v.h - 1))[u.min(v.w - 1)];
                }
                let out = &mut self.px[y as usize * self.w + x0..][..n];
                lay(out, &s.out, opaque, j, x0 as i32, y, &mut s.cov);
            }
            return;
        }
        let same = (j.src.size.w - j.dst.size.w as f64).abs() < 0.02 && (j.src.size.h - j.dst.size.h as f64).abs() < 0.02;
        if same {
            let sx = j.src.loc.x.round() as i64 + (area.loc.x - j.dst.loc.x) as i64;
            let sy = j.src.loc.y.round() as i64 - j.dst.loc.y as i64;
            if sx < 0 || sx as usize >= v.w {
                return;
            }
            let sx = sx as usize;
            let n = n.min(v.w - sx);
            for y in rows {
                let from = sy + y as i64;
                if from < 0 || from as usize >= v.h {
                    continue;
                }
                let out = &mut self.px[y as usize * self.w + x0..][..n];
                lay(out, &v.row(from as usize)[sx..sx + n], opaque, j, x0 as i32, y, &mut s.cov);
            }
            return;
        }
        let sc = Scaler::new(&v, j, area, s);
        for y in rows {
            sc.line(&v, y, s);
            let out = &mut self.px[y as usize * self.w + x0..][..n];
            lay(out, &s.out, opaque, j, x0 as i32, y, &mut s.cov);
        }
    }
    fn fill(&mut self, area: PRect, c: u32, round: Option<&Clip>) {
        let Some(a) = area.intersection(self.bounds()) else { return };
        let (x0, n) = (a.loc.x as usize, a.size.w.max(0) as usize);
        let mut cov = vec![255; n];
        for y in a.loc.y..a.loc.y + a.size.h {
            let out = &mut self.px[y as usize * self.w + x0..][..n];
            if let Some(r) = round {
                cover(r, a.loc.x, y, &mut cov);
                for (d, k) in out.iter_mut().zip(&cov) {
                    *d = over(*d, fade(c, *k));
                }
            } else if c >= SOLID {
                out.fill(c);
            } else {
                for d in out {
                    *d = over(*d, c);
                }
            }
        }
    }
}

#[inline]
fn lay(out: &mut [u32], src: &[u32], opaque: bool, j: &Job, x: i32, y: i32, cov: &mut Vec<u32>) {
    let Some(c) = j.round else { return line(out, src, opaque, j.alpha) };
    cov.clear();
    cov.resize(out.len(), 0);
    cover(c, x, y, cov);
    let full = if opaque { SOLID } else { 0 };
    for ((d, s), k) in out.iter_mut().zip(src).zip(cov.iter()) {
        *d = over(*d, fade(fade(*s | full, *k), j.alpha));
    }
}

// ------------------------------------------- what the window library needs

#[derive(Debug)]
pub struct Soft {
    id: ContextId<Tex>,
    scratch: Scratch,
}

impl Soft {
    pub fn new() -> Self {
        Self { id: ContextId::new(), scratch: Scratch::default() }
    }
}

/// Draws on one picture until it's finished.
pub struct Pen<'f, 'b> {
    soft: &'f mut Soft,
    fb: &'f mut Fb<'b>,
    /// When set, everything drawn is cut to this shape.
    pub round: Option<Clip>,
}

fn pack(c: Color32F) -> u32 {
    let f = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    u32::from_le_bytes([f(c.b()), f(c.g()), f(c.r()), f(c.a())])
}

impl Pen<'_, '_> {
    /// Draws part of a picture. `damage` is measured from the corner of `dst`.
    #[allow(clippy::too_many_arguments)]
    pub fn put(&mut self, t: &Tex, src: Rectangle<f64, Buffer>, dst: PRect, damage: &[PRect], turn: Transform, alpha: f32, solid: bool, free: bool, round: Option<&Clip>) {
        let job = Job { src, dst, turn, alpha: (alpha.clamp(0.0, 1.0) * 255.0 + 0.5) as u32, solid, free, round };
        t.view(|v| {
            for d in damage {
                self.fb.draw(v, &job, Rectangle::new(d.loc + dst.loc, d.size), &mut self.soft.scratch);
            }
        });
    }
}

impl Frame for Pen<'_, '_> {
    type Error = Fail;
    type TextureId = Tex;
    fn context_id(&self) -> ContextId<Tex> {
        self.soft.id.clone()
    }
    fn clear(&mut self, color: Color32F, at: &[PRect]) -> Result<(), Fail> {
        let c = pack(color);
        for r in at {
            if let Some(a) = r.intersection(self.fb.bounds()) {
                for y in a.loc.y..a.loc.y + a.size.h {
                    self.fb.px[y as usize * self.fb.w + a.loc.x as usize..][..a.size.w as usize].fill(c);
                }
            }
        }
        Ok(())
    }
    fn draw_solid(&mut self, dst: PRect, damage: &[PRect], color: Color32F) -> Result<(), Fail> {
        let round = self.round.clone();
        for d in damage {
            if let Some(a) = Rectangle::new(d.loc + dst.loc, d.size).intersection(dst) {
                self.fb.fill(a, pack(color), round.as_ref());
            }
        }
        Ok(())
    }
    fn render_texture_from_to(&mut self, t: &Tex, src: Rectangle<f64, Buffer>, dst: PRect, damage: &[PRect], _opaque: &[PRect], turn: Transform, alpha: f32) -> Result<(), Fail> {
        let round = self.round.clone();
        self.put(t, src, dst, damage, turn, alpha, false, false, round.as_ref());
        Ok(())
    }
    fn transformation(&self) -> Transform {
        Transform::Normal
    }
    fn wait(&mut self, _: &SyncPoint) -> Result<(), Fail> {
        Ok(())
    }
    fn finish(self) -> Result<SyncPoint, Fail> {
        Ok(SyncPoint::signaled())
    }
}

impl RendererSuper for Soft {
    type Error = Fail;
    type TextureId = Tex;
    type Framebuffer<'b> = Fb<'b>;
    type Frame<'f, 'b>
        = Pen<'f, 'b>
    where
        'b: 'f,
        Self: 'f;
}

impl Renderer for Soft {
    fn context_id(&self) -> ContextId<Tex> {
        self.id.clone()
    }
    fn downscale_filter(&mut self, _: TextureFilter) -> Result<(), Fail> {
        Ok(())
    }
    fn upscale_filter(&mut self, _: TextureFilter) -> Result<(), Fail> {
        Ok(())
    }
    fn set_debug_flags(&mut self, _: DebugFlags) {}
    fn debug_flags(&self) -> DebugFlags {
        DebugFlags::empty()
    }
    fn render<'f, 'b>(&'f mut self, fb: &'f mut Fb<'b>, _: Size<i32, Physical>, _: Transform) -> Result<Pen<'f, 'b>, Fail>
    where
        'b: 'f,
    {
        Ok(Pen { soft: self, fb, round: None })
    }
    fn wait(&mut self, _: &SyncPoint) -> Result<(), Fail> {
        Ok(())
    }
}

impl ImportMem for Soft {
    fn import_memory(&mut self, data: &[u8], format: Fourcc, size: Size<i32, Buffer>, _: bool) -> Result<Tex, Fail> {
        let (w, h) = (size.w.max(0) as usize, size.h.max(0) as usize);
        if data.len() < w * h * 4 || !matches!(format, Fourcc::Argb8888 | Fourcc::Xrgb8888) {
            return Err(Fail("unsupported picture"));
        }
        let px = data.chunks_exact(4).take(w * h).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        Ok(Tex { from: From::Picture(Arc::new(Image { w, h, px })), opaque: format == Fourcc::Xrgb8888 })
    }
    fn update_memory(&mut self, _: &Tex, _: &[u8], _: Rectangle<i32, Buffer>) -> Result<(), Fail> {
        Err(Fail("pictures can't be changed in place"))
    }
    fn mem_formats(&self) -> Box<dyn Iterator<Item = Fourcc>> {
        Box::new([Fourcc::Argb8888, Fourcc::Xrgb8888].into_iter())
    }
}

impl ImportMemWl for Soft {
    /// The app keeps its hands off this memory until it shows the next
    /// picture, so windows are drawn straight from it.
    fn import_shm_buffer(&mut self, b: &WlBuffer, _: Option<&SurfaceData>, _: &[Rectangle<i32, Buffer>]) -> Result<Tex, Fail> {
        let (f, w, h) = with_buffer_contents(b, |_, _, d| (d.format, d.width, d.height)).map_err(|_| Fail("the app's window memory can't be read"))?;
        let opaque = match f {
            wl_shm::Format::Argb8888 => false,
            wl_shm::Format::Xrgb8888 => true,
            _ => return Err(Fail("unsupported pixel format")),
        };
        Ok(Tex { from: From::App(b.clone(), w, h), opaque })
    }
}

impl ImportDma for Soft {
    fn import_dmabuf(&mut self, _: &Dmabuf, _: Option<&[Rectangle<i32, Buffer>]>) -> Result<Tex, Fail> {
        Err(Fail("there is no graphics card to share memory with"))
    }
}
impl ImportDmaWl for Soft {}

/// Draws part of a picture. `damage` is measured from the corner of `dst`.
#[allow(clippy::too_many_arguments)]
pub fn put(pen: &mut Pen<'_, '_>, t: &Tex, src: Rectangle<f64, Buffer>, dst: PRect, damage: &[PRect], alpha: f32, glass: bool, round: Option<&Clip>) -> Result<(), Fail> {
    pen.put(t, src, dst, damage, Transform::Normal, alpha, glass, glass, round);
    Ok(())
}

/// Cuts everything `f` draws to a rounded rectangle.
pub fn cut<'f, 'b, T>(pen: &mut Pen<'f, 'b>, c: &Clip, f: impl FnOnce(&mut Pen<'f, 'b>) -> T) -> T {
    pen.round = Some(c.clone());
    let r = f(pen);
    pen.round = None;
    r
}

/// Draws elements into a new picture of the given size.
pub fn render_to_image(r: &mut Rend, size: Size<i32, Physical>, elems: &[Elem]) -> Option<Image> {
    let mut img = Image::new(size.w.max(1) as usize, size.h.max(1) as usize);
    tracker(size.w, size.h).render_output(r, &mut Fb::on(&mut img), 0, elems, Color32F::TRANSPARENT).ok()?;
    Some(img)
}
pub fn render_to_texture(r: &mut Rend, size: Size<i32, Physical>, elems: &[Elem]) -> Option<Tex> {
    render_to_image(r, size, elems).map(|i| Tex::new(Arc::new(i)))
}

// ------------------------------------------------------------ the screen

const CLEAR: [f32; 4] = [0.05, 0.05, 0.06, 1.0];

fn tracker(w: i32, h: i32) -> OutputDamageTracker {
    OutputDamageTracker::new((w, h), 1.0, Transform::Normal)
}

/// Memory the screen shows directly.
struct Sheet {
    map: DumbMapping<'static>,
    fb: framebuffer::Handle,
    buf: DumbBuffer,
    dev: DrmDeviceFd,
    pitch: usize,
    /// Parts of the picture that aren't on this sheet yet.
    missing: Vec<PRect>,
}

impl Sheet {
    fn new(dev: &DrmDeviceFd, w: u32, h: u32) -> Result<Self, Box<dyn Error>> {
        let mut buf = dev.create_dumb_buffer((w, h), Fourcc::Xrgb8888, 32)?;
        let fb = dev.add_framebuffer(&buf, 24, 32)?;
        let map = dev.map_dumb_buffer(&mut buf)?;
        // The mapping stays valid until it's dropped, whatever happens to `buf`.
        let map = unsafe { std::mem::transmute::<DumbMapping<'_>, DumbMapping<'static>>(map) };
        let pitch = smithay::reexports::drm::buffer::Buffer::pitch(&buf) as usize;
        Ok(Self { map, fb, buf, dev: dev.clone(), pitch, missing: vec![] })
    }
    fn copy(&mut self, from: &Image, r: PRect) {
        let to = self.map.as_mut();
        let (x, n) = (r.loc.x as usize, r.size.w as usize);
        for y in r.loc.y as usize..(r.loc.y + r.size.h) as usize {
            let line = &from.px[y * from.w + x..][..n];
            // Plain numbers seen as bytes, which any numbers are.
            let bytes = unsafe { std::slice::from_raw_parts(line.as_ptr() as *const u8, n * 4) };
            to[y * self.pitch + x * 4..][..n * 4].copy_from_slice(bytes);
        }
    }
}
impl Drop for Sheet {
    fn drop(&mut self) {
        let _ = self.dev.destroy_framebuffer(self.fb);
        let _ = self.dev.destroy_dumb_buffer(self.buf);
    }
}

pub struct Output {
    renderer: Soft,
    surface: DrmSurface,
    /// The finished picture in ordinary memory. Only what changed is redrawn
    /// on it, and only that is copied to the screen.
    canvas: Image,
    tracker: OutputDamageTracker,
    age: usize,
    sheets: Vec<Sheet>,
    turn: usize,
    name: String,
}

impl Output {
    pub fn open(drm: &mut DrmDevice, crtc: crtc::Handle, connector: connector::Handle, mode: DrmMode) -> Result<Self, Box<dyn Error>> {
        let driver = drm.get_driver().map(|d| d.name().to_string_lossy().into_owned()).unwrap_or_default();
        let surface = drm.create_surface(crtc, mode, &[connector])?;
        // Virtual screens take a copy of what changed, so one sheet is enough.
        // A real one is read all the time and needs a second, to avoid tearing.
        let n = if crate::virtual_screen(&driver) { 1 } else { 2 };
        let (sheets, canvas) = sheets(surface.device_fd(), mode, n)?;
        Ok(Self { renderer: Soft::new(), surface, tracker: tracker(canvas.w as i32, canvas.h as i32), canvas, age: 0, sheets, turn: 0, name: format!("{driver}, drawn by the processor") })
    }
    pub fn renderer(&mut self) -> &mut Rend {
        &mut self.renderer
    }
    /// Draws a frame. True if there was something new to show.
    pub fn draw(&mut self, elems: &[Elem]) -> Result<bool, Box<dyn Error>> {
        let damage = self.tracker.render_output(&mut self.renderer, &mut Fb::on(&mut self.canvas), self.age, elems, CLEAR)?.damage.cloned().unwrap_or_default();
        self.age = 1;
        if damage.is_empty() {
            return Ok(false);
        }
        self.show(&damage).inspect_err(|_| self.age = 0).map(|_| true)
    }
    /// Copies what changed to the screen's memory and tells it to look.
    fn show(&mut self, damage: &[PRect]) -> Result<(), Box<dyn Error>> {
        for s in &mut self.sheets {
            s.missing.extend_from_slice(damage);
        }
        self.turn = (self.turn + 1) % self.sheets.len();
        let sheet = &mut self.sheets[self.turn];
        let todo = std::mem::take(&mut sheet.missing);
        for r in &todo {
            sheet.copy(&self.canvas, *r);
        }
        let (w, h) = (self.canvas.w as i32, self.canvas.h as i32);
        let (src, dst) = (Rectangle::from_size((w as f64, h as f64).into()), Rectangle::from_size((w, h).into()));
        let clips = PlaneDamageClips::from_damage(self.surface.device_fd(), src, dst, todo)?;
        let plane = PlaneState {
            handle: self.surface.plane(),
            config: Some(PlaneConfig { src, dst, transform: Transform::Normal, alpha: 1.0, damage_clips: clips.as_ref().map(|c| c.blob()), fb: sheet.fb, fence: None }),
        };
        if self.surface.commit_pending() {
            self.surface.commit([plane], true)?;
        } else {
            self.surface.page_flip([plane], true)?;
        }
        Ok(())
    }
    /// The frame is on the screen now.
    pub fn shown(&mut self) {}
    pub fn use_mode(&mut self, m: DrmMode) -> Result<(), Box<dyn Error>> {
        let (sheets, canvas) = sheets(self.surface.device_fd(), m, self.sheets.len())?;
        self.surface.use_mode(m)?;
        self.tracker = tracker(canvas.w as i32, canvas.h as i32);
        (self.sheets, self.canvas, self.turn, self.age) = (sheets, canvas, 0, 0);
        Ok(())
    }
    pub fn redraw_all(&mut self) {
        self.age = 0;
    }
    /// Another program had the screen for a while.
    pub fn woke(&mut self) {
        let _ = self.surface.reset_state();
        self.age = 0;
    }
    pub fn name(&self) -> String {
        self.name.clone()
    }
}

fn sheets(dev: &DrmDeviceFd, m: DrmMode, n: usize) -> Result<(Vec<Sheet>, Image), Box<dyn Error>> {
    let (w, h) = m.size();
    let v = (0..n).map(|_| Sheet::new(dev, w as u32, h as u32)).collect::<Result<Vec<_>, _>>()?;
    Ok((v, Image::new(w as usize, h as usize)))
}

/// A made-up screen, for tests.
pub struct Offscreen {
    renderer: Soft,
    canvas: Image,
    tracker: OutputDamageTracker,
    age: usize,
}

impl Offscreen {
    pub fn new(w: i32, h: i32) -> Result<Self, Box<dyn Error>> {
        Ok(Self { renderer: Soft::new(), canvas: Image::new(w as usize, h as usize), tracker: tracker(w, h), age: 0 })
    }
    pub fn renderer(&mut self) -> &mut Rend {
        &mut self.renderer
    }
    pub fn size(&self) -> (i32, i32) {
        (self.canvas.w as i32, self.canvas.h as i32)
    }
    pub fn draw(&mut self, elems: &[Elem]) -> Result<(), Box<dyn Error>> {
        self.tracker.render_output(&mut self.renderer, &mut Fb::on(&mut self.canvas), self.age, elems, CLEAR)?;
        self.age = 1;
        Ok(())
    }
    pub fn redraw_all(&mut self) {
        self.age = 0;
    }
    pub fn name(&mut self) -> String {
        "no screen, drawn by the processor".into()
    }
}

/// Without a graphics card there's nothing to share with apps.
#[derive(Default)]
pub struct Sharing;
pub fn share(_: &mut Sienna, _: Option<u64>) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn img(w: usize, h: usize, f: impl Fn(usize, usize) -> u32) -> Arc<Image> {
        Arc::new(Image { w, h, px: (0..w * h).map(|i| f(i % w, i / w)).collect() })
    }
    fn shown(t: &Tex, w: usize, h: usize, back: u32, src: (f64, f64, f64, f64), dst: (i32, i32, i32, i32), alpha: f32, round: Option<&Clip>) -> Image {
        let mut out = Image { w, h, px: vec![back; w * h] };
        let mut soft = Soft::new();
        let mut fb = Fb::on(&mut out);
        let mut pen = Pen { soft: &mut soft, fb: &mut fb, round: None };
        let to: PRect = Rectangle::new((dst.0, dst.1).into(), (dst.2, dst.3).into());
        pen.put(t, Rectangle::new((src.0, src.1).into(), (src.2, src.3).into()), to, &[Rectangle::from_size(to.size)], Transform::Normal, alpha, false, false, round);
        out
    }

    #[test]
    fn copies_solid_pixels_exactly() {
        let t = Tex::new(img(20, 10, |x, y| SOLID | (x * 7 + y * 1000) as u32));
        let o = shown(&t, 40, 30, SOLID, (0.0, 0.0, 20.0, 10.0), (5, 6, 20, 10), 1.0, None);
        assert_eq!(o.px[6 * 40 + 5], SOLID);
        assert_eq!(o.px[15 * 40 + 24], SOLID | (19 * 7 + 9000));
        assert_eq!(o.px[16 * 40 + 24], SOLID, "outside stays as it was");
        assert_eq!(o.px[5 * 40 + 5], SOLID);
    }
    #[test]
    fn stays_inside_the_screen() {
        let t = Tex::new(img(20, 10, |_, _| 0xffff_ffff));
        for at in [(-15, -5), (35, 25), (-30, 0), (0, 60)] {
            let o = shown(&t, 40, 30, SOLID, (0.0, 0.0, 20.0, 10.0), (at.0, at.1, 20, 10), 1.0, None);
            let white = o.px.iter().filter(|p| **p == 0xffff_ffff).count() as i32;
            let (w, h) = (((at.0 + 20).min(40) - at.0.max(0)).max(0), ((at.1 + 10).min(30) - at.1.max(0)).max(0));
            assert_eq!(white, w * h, "{at:?}");
        }
    }
    #[test]
    fn blends_half_seen_pixels() {
        // Half black over white is mid grey, for long lines and odd ends alike.
        let t = Tex::new(img(19, 1, |_, _| 0x8000_0000));
        let o = shown(&t, 19, 1, 0xffff_ffff, (0.0, 0.0, 19.0, 1.0), (0, 0, 19, 1), 1.0, None);
        assert!(o.px.iter().all(|p| *p == 0xff7f_7f7f), "{:x?}", o.px);
        let t = Tex::new(img(19, 1, |_, _| 0xff00_0000));
        let o = shown(&t, 19, 1, 0xffff_ffff, (0.0, 0.0, 19.0, 1.0), (0, 0, 19, 1), 0.5, None);
        assert!(o.px.iter().all(|p| *p == 0xff7f_7f7f), "{:x?}", o.px);
    }
    #[test]
    fn scaling_keeps_flat_colours_and_order() {
        let t = Tex::new(img(16, 16, |_, _| 0xff12_3456));
        for (w, h) in [(40, 40), (9, 9), (3, 3), (16, 31), (128, 2)] {
            let o = shown(&t, 130, 45, 0, (0.0, 0.0, 16.0, 16.0), (0, 0, w, h), 1.0, None);
            assert_eq!(o.px[0], 0xff12_3456, "{w}x{h}");
            assert_eq!(o.px[(h as usize - 1) * 130 + w as usize - 1], 0xff12_3456, "{w}x{h}");
        }
        let t = Tex::new(img(4, 1, |x, _| SOLID | (x as u32 * 60)));
        let o = shown(&t, 32, 1, 0, (0.0, 0.0, 4.0, 1.0), (0, 0, 32, 1), 1.0, None);
        assert!(o.px.windows(2).all(|p| p[0] <= p[1]), "a ramp stays a ramp: {:x?}", o.px);
    }
    #[test]
    fn only_uses_the_wanted_part_when_scaling() {
        // A white column between black ones, stretched, must stay all white.
        let t = Tex::new(img(3, 3, |x, _| if x == 1 { 0xffff_ffff } else { SOLID }));
        let o = shown(&t, 30, 4, 0, (1.0, 0.0, 1.0, 3.0), (0, 0, 30, 4), 1.0, None);
        assert!(o.px.iter().all(|p| *p == 0xffff_ffff), "{:x?}", o.px);
    }
    #[test]
    fn rounds_corners() {
        let c = Clip { rect: [0.0, 0.0, 40.0, 40.0], radii: [12.0, 0.0, 12.0, 0.0], smooth: false };
        let t = Tex::new(img(40, 40, |_, _| 0xffff_ffff));
        let o = shown(&t, 40, 40, SOLID, (0.0, 0.0, 40.0, 40.0), (0, 0, 40, 40), 1.0, Some(&c));
        assert_eq!(o.px[0], SOLID, "top left is cut off");
        assert_eq!(o.px[39], 0xffff_ffff, "top right is square");
        assert_eq!(o.px[40 * 40 - 1], SOLID, "bottom right is cut off");
        assert_eq!(o.px[20 * 40 + 20], 0xffff_ffff);
    }
    #[test]
    fn full_channels_never_spill() {
        assert_eq!(over(0xffff_ffff, 0x01ff_ffff), 0xffff_ffff);
        assert_eq!(fade(0xffff_ffff, 255), 0xffff_ffff);
        assert_eq!(fade(0xffff_ffff, 0), 0);
    }
}
