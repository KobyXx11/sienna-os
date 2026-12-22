//! Building blocks for drawing the screen: pictures with rounded corners,
//! window shadows, frosted glass and the genie effect.

use crate::rend::{cut, put, render_to_image, Fail, Pen, Rend, Tex};

use sienna_kit::{Canvas, Color, Image, Rect};
use smithay::{
    backend::renderer::{
        element::{surface::WaylandSurfaceRenderElement, Element, Id, Kind, RenderElement, UnderlyingStorage},
        utils::{CommitCounter, DamageSet, OpaqueRegions},
        Texture,
    },
    render_elements,
    utils::{Buffer, Physical, Point, Rectangle, Scale, Size, Transform},
};
use std::{cell::RefCell, sync::Arc};

pub type PRect = Rectangle<i32, Physical>;

pub fn prect(r: Rect, s: f64) -> PRect {
    let x0 = (r.x as f64 * s).round() as i32;
    let y0 = (r.y as f64 * s).round() as i32;
    let x1 = (r.right() as f64 * s).round() as i32;
    let y1 = (r.bottom() as f64 * s).round() as i32;
    Rectangle::new((x0, y0).into(), ((x1 - x0).max(0), (y1 - y0).max(0)).into())
}

// -------------------------------------------------------------- elements

/// A picture somewhere on screen, optionally with rounded corners.
#[derive(Clone, Debug)]
pub struct TexElem {
    pub id: Id,
    pub commit: CommitCounter,
    pub tex: Tex,
    pub src: Rectangle<f64, Buffer>,
    pub dst: PRect,
    pub alpha: f32,
    pub opaque: bool,
    pub clip: Option<Clip>,
    pub kind: Kind,
}

/// A rounded rectangle in screen pixels that things are cut to.
#[derive(Clone, Debug)]
pub struct Clip {
    pub rect: [f32; 4],
    /// Top left, top right, bottom right, bottom left.
    pub radii: [f32; 4],
    /// Set for blurred glass: a small picture shown much larger, without
    /// anything see-through.
    pub smooth: bool,
}

impl Element for TexElem {
    fn id(&self) -> &Id {
        &self.id
    }
    fn current_commit(&self) -> CommitCounter {
        self.commit
    }
    fn src(&self) -> Rectangle<f64, Buffer> {
        self.src
    }
    fn geometry(&self, _: Scale<f64>) -> PRect {
        self.dst
    }
    fn opaque_regions(&self, _: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        if self.opaque && self.alpha >= 1.0 {
            match &self.clip {
                None => OpaqueRegions::from_slice(&[Rectangle::from_size(self.dst.size)]),
                Some(c) => OpaqueRegions::from_slice(&inner_bands(Rectangle::from_size(self.dst.size), self.dst.loc, c)),
            }
        } else {
            OpaqueRegions::default()
        }
    }
    fn alpha(&self) -> f32 {
        self.alpha
    }
    fn kind(&self) -> Kind {
        self.kind
    }
}

impl RenderElement<Rend> for TexElem {
    fn draw(&self, pen: &mut Pen<'_, '_>, src: Rectangle<f64, Buffer>, dst: PRect, damage: &[PRect], _: &[PRect]) -> Result<(), Fail> {
        let Some(c) = &self.clip else {
            return put(pen, &self.tex, src, dst, damage, self.alpha, false, None);
        };
        let (mid, edge) = split_damage(damage, dst.loc, c);
        put(pen, &self.tex, src, dst, &mid, self.alpha, c.smooth, None)?;
        put(pen, &self.tex, src, dst, &edge, self.alpha, c.smooth, Some(c))
    }
    fn underlying_storage(&self, _: &mut Rend) -> Option<UnderlyingStorage<'_>> {
        None
    }
}

/// Splits damage into the plain middle and the few pixels at the rounded
/// corners, which take longer. Anything outside the shape is dropped.
fn split_damage(damage: &[PRect], loc: Point<i32, Physical>, c: &Clip) -> (Vec<PRect>, Vec<PRect>) {
    let shape: PRect = Rectangle::new(
        (c.rect[0].round() as i32 - loc.x, c.rect[1].round() as i32 - loc.y).into(),
        (c.rect[2].round() as i32, c.rect[3].round() as i32).into(),
    );
    let (w, h) = (shape.size.w, shape.size.h);
    let r = |i: usize| (c.radii[i].ceil() as i32).min(w).min(h);
    let at = |x: i32, y: i32, s: i32| -> PRect { Rectangle::new((shape.loc.x + x, shape.loc.y + y).into(), (s, s).into()) };
    let corners: Vec<PRect> = [at(0, 0, r(0)), at(w - r(1), 0, r(1)), at(w - r(2), h - r(2), r(2)), at(0, h - r(3), r(3))].into_iter().filter(|c| c.size.w > 0).collect();
    let inside: Vec<PRect> = damage.iter().filter_map(|d| d.intersection(shape)).filter(|d| !d.is_empty()).collect();
    let edge = inside.iter().flat_map(|d| corners.iter().filter_map(|c| d.intersection(*c))).filter(|d| !d.is_empty()).collect();
    (Rectangle::subtract_rects_many(inside, corners), edge)
}

/// The parts of an opaque rectangle that rounded corners can't touch.
fn inner_bands(r: PRect, loc: Point<i32, Physical>, c: &Clip) -> Vec<PRect> {
    let top = c.radii[0].max(c.radii[1]).ceil() as i32;
    let bot = c.radii[2].max(c.radii[3]).ceil() as i32;
    let side = top.max(bot);
    let cr: PRect = Rectangle::new(
        (c.rect[0].ceil() as i32 - loc.x, c.rect[1].ceil() as i32 - loc.y).into(),
        (c.rect[2].floor() as i32, c.rect[3].floor() as i32).into(),
    );
    let mid = Rectangle::new((cr.loc.x, cr.loc.y + top).into(), (cr.size.w, (cr.size.h - top - bot).max(0)).into());
    let tall = Rectangle::new((cr.loc.x + side, cr.loc.y).into(), ((cr.size.w - 2 * side).max(0), cr.size.h).into());
    [mid, tall].into_iter().filter_map(|b| r.intersection(b)).filter(|b| !b.is_empty()).collect()
}

/// A client's surface, cut to the window's rounded shape.
#[derive(Debug)]
pub struct ClipSurface {
    pub inner: WaylandSurfaceRenderElement<Rend>,
    pub clip: Clip,
}

impl Element for ClipSurface {
    fn id(&self) -> &Id {
        self.inner.id()
    }
    fn current_commit(&self) -> CommitCounter {
        self.inner.current_commit()
    }
    fn src(&self) -> Rectangle<f64, Buffer> {
        self.inner.src()
    }
    fn transform(&self) -> Transform {
        self.inner.transform()
    }
    fn geometry(&self, s: Scale<f64>) -> PRect {
        self.inner.geometry(s)
    }
    fn location(&self, s: Scale<f64>) -> Point<i32, Physical> {
        self.inner.location(s)
    }
    fn damage_since(&self, s: Scale<f64>, c: Option<CommitCounter>) -> DamageSet<i32, Physical> {
        self.inner.damage_since(s, c)
    }
    fn opaque_regions(&self, s: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        let loc = self.inner.geometry(s).loc;
        let v: Vec<PRect> = self.inner.opaque_regions(s).iter().flat_map(|r| inner_bands(*r, loc, &self.clip)).collect();
        OpaqueRegions::from_slice(&v)
    }
    fn alpha(&self) -> f32 {
        self.inner.alpha()
    }
    fn kind(&self) -> Kind {
        self.inner.kind()
    }
}

impl RenderElement<Rend> for ClipSurface {
    fn draw(&self, pen: &mut Pen<'_, '_>, src: Rectangle<f64, Buffer>, dst: PRect, damage: &[PRect], opaque: &[PRect]) -> Result<(), Fail> {
        let (mid, edge) = split_damage(damage, dst.loc, &self.clip);
        if !mid.is_empty() {
            RenderElement::<Rend>::draw(&self.inner, pen, src, dst, &mid, opaque)?;
        }
        if edge.is_empty() {
            return Ok(());
        }
        cut(pen, &self.clip, |pen| RenderElement::<Rend>::draw(&self.inner, pen, src, dst, &edge, &[]))
    }
    fn underlying_storage(&self, _: &mut Rend) -> Option<UnderlyingStorage<'_>> {
        None
    }
}

/// A stretchable shadow made from one small picture (nine-patch, no middle).
#[derive(Debug, Clone)]
pub struct ShadowElem {
    pub id: Id,
    pub commit: CommitCounter,
    pub tex: Tex,
    pub corner: i32,
    /// Below 1 for thumbnails, which need a smaller shadow.
    pub shrink: f64,
    pub dst: PRect,
    pub alpha: f32,
}

impl Element for ShadowElem {
    fn id(&self) -> &Id {
        &self.id
    }
    fn current_commit(&self) -> CommitCounter {
        self.commit
    }
    fn src(&self) -> Rectangle<f64, Buffer> {
        Rectangle::from_size(self.tex.size().to_f64())
    }
    fn geometry(&self, _: Scale<f64>) -> PRect {
        self.dst
    }
    fn alpha(&self) -> f32 {
        self.alpha
    }
}

impl RenderElement<Rend> for ShadowElem {
    fn draw(&self, pen: &mut Pen<'_, '_>, _: Rectangle<f64, Buffer>, dst: PRect, damage: &[PRect], _: &[PRect]) -> Result<(), Fail> {
        let c = ((self.corner as f64 * self.shrink).round() as i32).min(dst.size.w / 2).min(dst.size.h / 2);
        let k = self.corner as f64;
        let t = self.tex.size().w as f64;
        let (w, h) = (dst.size.w, dst.size.h);
        let xs = [(0, c, 0.0, k), (c, w - 2 * c, k, t - 2.0 * k), (w - c, c, t - k, k)];
        let ys = [(0, c, 0.0, k), (c, h - 2 * c, k, t - 2.0 * k), (h - c, c, t - k, k)];
        for (j, y) in ys.iter().enumerate() {
            for (i, x) in xs.iter().enumerate() {
                if (i, j) == (1, 1) || x.1 <= 0 || y.1 <= 0 {
                    continue;
                }
                let part: PRect = Rectangle::new((x.0, y.0).into(), (x.1, y.1).into());
                let dmg: Vec<PRect> = damage
                    .iter()
                    .filter_map(|d| d.intersection(part))
                    .map(|mut d| {
                        d.loc -= part.loc;
                        d
                    })
                    .collect();
                if dmg.is_empty() {
                    continue;
                }
                let src = Rectangle::new((x.2, y.2).into(), (x.3, y.3).into());
                let to = Rectangle::new(dst.loc + part.loc, part.size);
                put(pen, &self.tex, src, to, &dmg, self.alpha, false, None)?;
            }
        }
        Ok(())
    }
}

/// A window picture being poured into (or out of) the dock.
#[derive(Debug, Clone)]
pub struct GenieElem {
    pub id: Id,
    pub commit: CommitCounter,
    pub tex: Tex,
    /// Where the window is, and the small spot in the dock it goes to.
    pub from: Rect,
    pub to: Rect,
    /// 0 = normal window, 1 = fully in the dock.
    pub t: f32,
    pub area: PRect,
    pub scale: f64,
}

impl Element for GenieElem {
    fn id(&self) -> &Id {
        &self.id
    }
    fn current_commit(&self) -> CommitCounter {
        self.commit
    }
    fn src(&self) -> Rectangle<f64, Buffer> {
        Rectangle::from_size(self.tex.size().to_f64())
    }
    fn geometry(&self, _: Scale<f64>) -> PRect {
        self.area
    }
}

fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl RenderElement<Rend> for GenieElem {
    fn draw(&self, pen: &mut Pen<'_, '_>, _: Rectangle<f64, Buffer>, dst: PRect, _damage: &[PRect], _: &[PRect]) -> Result<(), Fail> {
        // First the sides bend towards the dock icon, then the whole thing
        // slides down along that funnel.
        let bend = ease(self.t / 0.42);
        let slide = ease((self.t - 0.22) / 0.78);
        let (f, to) = (self.from, self.to);
        let end = to.y + to.h * 0.5;
        let tex = self.tex.size();
        let span = (end - f.y).max(1.0);
        let slices = 72;
        let side = |y: f32| -> (f32, f32) {
            let k = ease((y - f.y) / span) * bend;
            (f.x + (to.x - f.x) * k, f.right() + (to.right() - f.right()) * k)
        };
        let s = self.scale as f32;
        for i in 0..slices {
            let (a, b) = (i as f32 / slices as f32, (i + 1) as f32 / slices as f32);
            let y0 = f.y + a * f.h + slide * span;
            let y1 = f.y + b * f.h + slide * span;
            let (y0, y1) = (y0.min(end), y1.min(end));
            let (px0, px1) = ((y0 * s).round() as i32, (y1 * s).round() as i32);
            if px1 <= px0 {
                continue;
            }
            let (l, r) = side((y0 + y1) / 2.0);
            let (lx, rx) = ((l * s).round() as i32, (r * s).round() as i32);
            let to: PRect = Rectangle::new((lx, px0).into(), ((rx - lx).max(1), px1 - px0).into());
            let src = Rectangle::new((0.0, a as f64 * tex.h as f64).into(), (tex.w as f64, (b - a) as f64 * tex.h as f64).into());
            let to = Rectangle::new(to.loc - self.area.loc + dst.loc, to.size);
            put(pen, &self.tex, src, to, &[Rectangle::from_size(to.size)], 1.0, false, None)?;
        }
        Ok(())
    }
}

render_elements! {
    pub Elem<=Rend>;
    Clipped=ClipSurface,
    Plain=WaylandSurfaceRenderElement<Rend>,
    Tex=TexElem,
    Shadow=ShadowElem,
    Genie=GenieElem,
}

// ------------------------------------------------- pictures made on the CPU

/// A picture drawn by the desktop itself.
pub struct Layer {
    pub img: Arc<Image>,
    /// The same picture ready for drawing, until it changes.
    tex: RefCell<Option<Tex>>,
    pub id: Id,
    pub commit: CommitCounter,
}

impl Default for Layer {
    fn default() -> Self {
        Self { img: Arc::default(), tex: RefCell::default(), id: Id::new(), commit: CommitCounter::default() }
    }
}

impl Layer {
    /// Redraws the picture at the given size in points.
    pub fn paint(&mut self, w: f32, h: f32, scale: f64, f: impl FnOnce(&mut Canvas)) {
        self.tex.take();
        let (pw, ph) = (((w as f64 * scale).round() as usize).max(1), ((h as f64 * scale).round() as usize).max(1));
        if self.img.w != pw || self.img.h != ph {
            self.img = Arc::new(Image::new(pw, ph));
        }
        let mut cv = Canvas::on_image(Arc::make_mut(&mut self.img), scale as f32);
        cv.clear(Color::CLEAR);
        f(&mut cv);
        self.touch();
    }
    pub fn set(&mut self, img: Image) {
        self.img = Arc::new(img);
        self.touch();
    }
    pub fn touch(&mut self) {
        self.tex.take();
        self.commit.increment();
    }
    pub fn is_empty(&self) -> bool {
        self.img.w == 0
    }
    pub fn texture(&self) -> Option<Tex> {
        (self.img.w > 0).then(|| self.tex.borrow_mut().get_or_insert_with(|| Tex::new(self.img.clone())).clone())
    }
    /// The whole picture at a place on screen, one pixel to one pixel.
    pub fn element(&self, x: f32, y: f32, scale: f64, alpha: f32) -> Option<TexElem> {
        let (w, h) = (self.img.w as i32, self.img.h as i32);
        let loc = Point::from(((x as f64 * scale).round() as i32, (y as f64 * scale).round() as i32));
        self.element_in(Rectangle::new(loc, (w, h).into()), alpha)
    }
    pub fn element_in(&self, dst: PRect, alpha: f32) -> Option<TexElem> {
        let tex = self.texture()?;
        Some(TexElem {
            id: self.id.clone(),
            commit: self.commit,
            src: Rectangle::from_size(tex.size().to_f64()),
            tex,
            dst,
            alpha,
            opaque: false,
            clip: None,
            kind: Kind::Unspecified,
        })
    }
}

// ------------------------------------------------------- shared resources

pub const BLUR_DOWN: f64 = 8.0;

pub struct ShadowTex {
    pub tex: Tex,
    pub corner: i32,
    /// How far the shadow reaches past the window, in pixels.
    pub reach: i32,
}

pub struct Gfx {
    pub shadow_active: ShadowTex,
    pub shadow_idle: ShadowTex,
    pub shadow_panel: ShadowTex,
    /// Blurred wallpaper alone, behind window sidebars.
    pub wall_blur: Layer,
    /// Blurred wallpaper and windows, behind the dock, menus and panels.
    pub scene_blur: Layer,
    scale: f64,
}

fn shadow_tex(radius: f32, blur: f32, offset: f32, alpha: f32, scale: f64) -> ShadowTex {
    let s = scale as f32;
    let reach = ((blur * 1.5 + offset) * s).ceil() as i32;
    let corner = reach + ((radius + blur * 0.9 + offset) * s).ceil() as i32;
    let side = (corner * 2 + 1) as usize;
    let mut img = Image::new(side, side);
    {
        let mut cv = Canvas::on_image(&mut img, 1.0);
        let inner = Rect::new(reach as f32, reach as f32, (side as i32 - 2 * reach) as f32, (side as i32 - 2 * reach) as f32);
        // The shadow falls a little lower than the window; the outline doesn't.
        cv.shadow(inner.offset(0.0, (offset * s).round()), radius * s, blur * s, Color::black(alpha));
        // Thin dark outline that keeps light windows visible on light backgrounds.
        cv.stroke(inner.inset(-1.0), radius * s + 1.0, 1.0, Color::black(0.13));
    }
    ShadowTex { tex: Tex::new(Arc::new(img)), corner, reach }
}

impl Gfx {
    pub fn new(scale: f64) -> Self {
        Self {
            shadow_active: shadow_tex(11.0, 44.0, 16.0, 0.42, scale),
            shadow_idle: shadow_tex(11.0, 26.0, 8.0, 0.28, scale),
            shadow_panel: shadow_tex(12.0, 26.0, 7.0, 0.26, scale),
            wall_blur: Layer::default(),
            scene_blur: Layer::default(),
            scale,
        }
    }

    pub fn clip_for(&self, r: Rect, radii: [f32; 4], scale: f64) -> Clip {
        let p = prect(r, scale);
        let s = scale as f32;
        Clip {
            rect: [p.loc.x as f32, p.loc.y as f32, p.size.w as f32, p.size.h as f32],
            radii: radii.map(|v| v * s),
            smooth: false,
        }
    }

    pub fn shadow(&self, id: &Id, r: Rect, which: &ShadowTex, scale: f64, alpha: f32) -> ShadowElem {
        // The picture is made for the screen's own scale; shrink it for thumbnails.
        let k = scale / self.scale;
        let p = prect(r, scale);
        let reach = (which.reach as f64 * k).round() as i32;
        ShadowElem {
            id: id.clone(),
            commit: CommitCounter::default(),
            tex: which.tex.clone(),
            corner: which.corner,
            shrink: k,
            dst: Rectangle::new((p.loc.x - reach, p.loc.y - reach).into(), (p.size.w + reach * 2, p.size.h + reach * 2).into()),
            alpha,
        }
    }

    /// Rendens and enriches a small picture of the screen, the way frosted
    /// glass does.
    pub fn frost(img: &mut Image, dark: bool) {
        img.blur(3);
        img.saturate(1.55);
        let k = if dark { 0.80 } else { 1.0 };
        for p in &mut img.px {
            let [r, g, b, _] = p.to_le_bytes();
            let f = |v: u8| ((v as f32 * k) + if dark { 0.0 } else { 6.0 }).min(255.0) as u8;
            *p = u32::from_le_bytes([f(r), f(g), f(b), 255]);
        }
    }

    /// Draws the scene small, blurs it, and keeps it for panels to show.
    /// Returns true when the result differs from last time.
    pub fn update_scene(&mut self, r: &mut Rend, screen: Size<i32, Physical>, elems: &[Elem], dark: bool) -> bool {
        let size: Size<i32, Physical> =
            (((screen.w as f64 / BLUR_DOWN).ceil() as i32).max(1), ((screen.h as f64 / BLUR_DOWN).ceil() as i32).max(1)).into();
        let Some(mut img) = render_to_image(r, size, elems) else { return false };
        Self::frost(&mut img, dark);
        if img.px == self.scene_blur.img.px {
            return false;
        }
        self.scene_blur.set(img);
        true
    }

    /// Part of a blurred picture of the whole screen, shown behind a panel.
    pub fn glass(&self, wall_only: bool, id: &Id, rect: Rect, clip: Option<Clip>, scale: f64, alpha: f32) -> Option<TexElem> {
        let clip = if wall_only { clip } else { Some(clip.unwrap_or_else(|| self.clip_for(rect, [0.0; 4], scale))) };
        let layer = if wall_only { &self.wall_blur } else { &self.scene_blur };
        let tex = layer.texture()?;
        let dst = prect(rect, scale);
        // From points to pixels of the small blurred picture.
        // The wallpaper's blur is kept at full size, as it never changes.
        let k = if wall_only { self.scale } else { self.scale / BLUR_DOWN };
        let clip = clip.map(|c| Clip { smooth: !wall_only, ..c });
        let src = Rectangle::new((rect.x as f64 * k, rect.y as f64 * k).into(), (rect.w as f64 * k, rect.h as f64 * k).into());
        Some(TexElem { id: id.clone(), commit: layer.commit, tex, src, dst, alpha, opaque: true, clip, kind: Kind::Unspecified })
    }
}
