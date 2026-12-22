//! The canvas: anti-aliased shapes, gradients, shadows, images and text drawn
//! on the CPU into premultiplied RGBA pixels. Used by the desktop and by apps.

use crate::text::{self, TextStyle};
use std::rc::Rc;

// ---------------------------------------------------------------- geometry

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn cx(&self) -> f32 {
        self.x + self.w / 2.0
    }
    pub fn cy(&self) -> f32 {
        self.y + self.h / 2.0
    }
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
    pub fn inset(&self, d: f32) -> Rect {
        self.inset_xy(d, d)
    }
    pub fn inset_xy(&self, dx: f32, dy: f32) -> Rect {
        Rect::new(self.x + dx, self.y + dy, (self.w - 2.0 * dx).max(0.0), (self.h - 2.0 * dy).max(0.0))
    }
    pub fn offset(&self, dx: f32, dy: f32) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.w, self.h)
    }
    /// A w×h rect in the middle of this one.
    pub fn centered(&self, w: f32, h: f32) -> Rect {
        Rect::new(self.x + (self.w - w) / 2.0, self.y + (self.h - h) / 2.0, w, h)
    }
    pub fn intersect(&self, o: &Rect) -> Rect {
        let x = self.x.max(o.x);
        let y = self.y.max(o.y);
        Rect::new(x, y, (self.right().min(o.right()) - x).max(0.0), (self.bottom().min(o.bottom()) - y).max(0.0))
    }
    // "Rect cut" layout: slice a piece off one side, and shrink what's left.
    pub fn cut_left(&mut self, w: f32) -> Rect {
        let w = w.min(self.w);
        let r = Rect::new(self.x, self.y, w, self.h);
        self.x += w;
        self.w -= w;
        r
    }
    pub fn cut_right(&mut self, w: f32) -> Rect {
        let w = w.min(self.w);
        self.w -= w;
        Rect::new(self.x + self.w, self.y, w, self.h)
    }
    pub fn cut_top(&mut self, h: f32) -> Rect {
        let h = h.min(self.h);
        let r = Rect::new(self.x, self.y, self.w, h);
        self.y += h;
        self.h -= h;
        r
    }
    pub fn cut_bottom(&mut self, h: f32) -> Rect {
        let h = h.min(self.h);
        self.h -= h;
        Rect::new(self.x, self.y + self.h, self.w, h)
    }
    pub fn cols(&self, n: usize, gap: f32) -> Vec<Rect> {
        let w = (self.w - gap * (n.saturating_sub(1)) as f32) / n.max(1) as f32;
        (0..n).map(|i| Rect::new(self.x + i as f32 * (w + gap), self.y, w, self.h)).collect()
    }
}

// ------------------------------------------------------------------ colour

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const WHITE: Color = Color::rgba(1.0, 1.0, 1.0, 1.0);
    pub const BLACK: Color = Color::rgba(0.0, 0.0, 0.0, 1.0);
    pub const CLEAR: Color = Color::rgba(0.0, 0.0, 0.0, 0.0);

    pub const fn rgba(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }
    pub const fn hex(v: u32) -> Self {
        Self {
            r: ((v >> 16) & 255) as f32 / 255.0,
            g: ((v >> 8) & 255) as f32 / 255.0,
            b: (v & 255) as f32 / 255.0,
            a: 1.0,
        }
    }
    pub const fn white(a: f32) -> Self {
        Self::rgba(1.0, 1.0, 1.0, a)
    }
    pub const fn black(a: f32) -> Self {
        Self::rgba(0.0, 0.0, 0.0, a)
    }
    pub const fn alpha(self, a: f32) -> Self {
        Self { a, ..self }
    }
    pub fn fade(self, k: f32) -> Self {
        Self { a: self.a * k, ..self }
    }
    pub fn mix(self, o: Color, t: f32) -> Self {
        let l = |a: f32, b: f32| a + (b - a) * t;
        Self::rgba(l(self.r, o.r), l(self.g, o.g), l(self.b, o.b), l(self.a, o.a))
    }
    pub fn luma(self) -> f32 {
        0.2126 * self.r + 0.7152 * self.g + 0.0722 * self.b
    }
    /// Premultiplied, packed as 0xAARRGGBB. Software OpenGL is fastest with this order.
    pub fn pack(self) -> u32 {
        let a = self.a.clamp(0.0, 1.0);
        let c = |v: f32| (v.clamp(0.0, 1.0) * a * 255.0 + 0.5) as u32;
        c(self.b) | c(self.g) << 8 | c(self.r) << 16 | ((a * 255.0 + 0.5) as u32) << 24
    }
    pub fn from_hex_str(s: &str) -> Option<Self> {
        u32::from_str_radix(s.trim_start_matches('#'), 16).ok().map(Color::hex)
    }
}

#[inline(always)]
pub fn over(dst: u32, src: u32) -> u32 {
    let ia = 255 - (src >> 24);
    if ia == 0 {
        return src;
    }
    src.wrapping_add(mul(dst, ia))
}

/// Multiplies all four channels by k/255.
#[inline(always)]
pub fn mul(p: u32, k: u32) -> u32 {
    let rb = (p & 0x00ff_00ff) * k + 0x0080_0080;
    let ag = ((p >> 8) & 0x00ff_00ff) * k + 0x0080_0080;
    let rb = ((rb + ((rb >> 8) & 0x00ff_00ff)) >> 8) & 0x00ff_00ff;
    let ag = (ag + ((ag >> 8) & 0x00ff_00ff)) & 0xff00_ff00;
    rb | ag
}

// ------------------------------------------------------------------- paint

#[derive(Clone, Debug)]
pub enum Paint {
    Solid(Color),
    /// Gradient between two points given in unit coordinates of the shape.
    Linear { from: (f32, f32), to: (f32, f32), stops: Vec<(f32, Color)> },
    Radial { center: (f32, f32), radius: f32, stops: Vec<(f32, Color)> },
}

impl From<Color> for Paint {
    fn from(c: Color) -> Self {
        Paint::Solid(c)
    }
}

impl Paint {
    pub fn vertical(a: Color, b: Color) -> Paint {
        Paint::Linear { from: (0.0, 0.0), to: (0.0, 1.0), stops: vec![(0.0, a), (1.0, b)] }
    }
    pub fn diagonal(a: Color, b: Color) -> Paint {
        Paint::Linear { from: (0.0, 0.0), to: (1.0, 1.0), stops: vec![(0.0, a), (1.0, b)] }
    }
}

fn stop_color(stops: &[(f32, Color)], t: f32) -> Color {
    if stops.is_empty() {
        return Color::CLEAR;
    }
    if t <= stops[0].0 {
        return stops[0].1;
    }
    for w in stops.windows(2) {
        if t <= w[1].0 {
            let span = (w[1].0 - w[0].0).max(1e-5);
            return w[0].1.mix(w[1].1, (t - w[0].0) / span);
        }
    }
    stops[stops.len() - 1].1
}

enum Shader {
    Solid(u32),
    Vertical { lut: Vec<u32>, y0: f32, k: f32 },
    Linear { lut: Vec<u32>, x0: f32, y0: f32, dx: f32, dy: f32 },
    Radial { lut: Vec<u32>, cx: f32, cy: f32, ir: f32 },
}

impl Shader {
    fn new(p: &Paint, r: (f32, f32, f32, f32), opacity: f32) -> Shader {
        let lut = |stops: &[(f32, Color)]| -> Vec<u32> {
            (0..=512).map(|i| stop_color(stops, i as f32 / 512.0).fade(opacity).pack()).collect()
        };
        match p {
            Paint::Solid(c) => Shader::Solid(c.fade(opacity).pack()),
            Paint::Linear { from, to, stops } => {
                let (ax, ay) = (r.0 + from.0 * r.2, r.1 + from.1 * r.3);
                let (bx, by) = (r.0 + to.0 * r.2, r.1 + to.1 * r.3);
                let (dx, dy) = (bx - ax, by - ay);
                let len2 = (dx * dx + dy * dy).max(1e-3);
                if dx.abs() < 1e-3 {
                    Shader::Vertical { lut: lut(stops), y0: ay, k: 512.0 / dy }
                } else {
                    Shader::Linear { lut: lut(stops), x0: ax, y0: ay, dx: dx / len2 * 512.0, dy: dy / len2 * 512.0 }
                }
            }
            Paint::Radial { center, radius, stops } => Shader::Radial {
                lut: lut(stops),
                cx: r.0 + center.0 * r.2,
                cy: r.1 + center.1 * r.3,
                ir: 512.0 / (radius * r.2.max(r.3)).max(1e-3),
            },
        }
    }
    /// Colour for a whole row, if it doesn't change along x.
    fn row(&self, y: f32) -> Option<u32> {
        match self {
            Shader::Solid(c) => Some(*c),
            Shader::Vertical { lut, y0, k } => Some(lut[((y - y0) * k).clamp(0.0, 512.0) as usize]),
            _ => None,
        }
    }
    #[inline]
    fn at(&self, x: f32, y: f32) -> u32 {
        match self {
            Shader::Solid(c) => *c,
            Shader::Vertical { lut, y0, k } => lut[((y - y0) * k).clamp(0.0, 512.0) as usize],
            Shader::Linear { lut, x0, y0, dx, dy } => {
                lut[((x - x0) * dx + (y - y0) * dy).clamp(0.0, 512.0) as usize]
            }
            Shader::Radial { lut, cx, cy, ir } => {
                let d = ((x - cx) * (x - cx) + (y - cy) * (y - cy)).sqrt();
                lut[(d * ir).clamp(0.0, 512.0) as usize]
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Radii {
    pub tl: f32,
    pub tr: f32,
    pub br: f32,
    pub bl: f32,
}

impl Radii {
    pub const fn new(tl: f32, tr: f32, br: f32, bl: f32) -> Self {
        Self { tl, tr, br, bl }
    }
    pub const fn top(r: f32) -> Self {
        Self::new(r, r, 0.0, 0.0)
    }
    pub const fn bottom(r: f32) -> Self {
        Self::new(0.0, 0.0, r, r)
    }
    pub const fn left(r: f32) -> Self {
        Self::new(r, 0.0, 0.0, r)
    }
    pub const fn right(r: f32) -> Self {
        Self::new(0.0, r, r, 0.0)
    }
}

impl From<f32> for Radii {
    fn from(r: f32) -> Self {
        Radii::new(r, r, r, r)
    }
}

// ------------------------------------------------------------------- image

/// Premultiplied RGBA picture.
#[derive(Clone, Debug, Default)]
pub struct Image {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u32>,
}

impl Image {
    pub fn new(w: usize, h: usize) -> Self {
        Self { w, h, px: vec![0; w * h] }
    }
    pub fn from_rgba(img: &image::RgbaImage) -> Self {
        let px = img
            .pixels()
            .map(|p| {
                let [r, g, b, a] = p.0;
                let p = b as u32 | (g as u32) << 8 | (r as u32) << 16 | 0xff00_0000;
                mul(p, a as u32)
            })
            .collect();
        Self { w: img.width() as usize, h: img.height() as usize, px }
    }
    pub fn load(path: &std::path::Path) -> Option<Self> {
        let img = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?.decode().ok()?;
        Some(Self::from_rgba(&img.to_rgba8()))
    }
    pub fn from_pixmap(pm: &tiny_skia::Pixmap) -> Self {
        let px = pm.data().chunks_exact(4).map(|c| u32::from_le_bytes([c[2], c[1], c[0], c[3]])).collect();
        Self { w: pm.width() as usize, h: pm.height() as usize, px }
    }
    pub fn bytes(&self) -> &[u8] {
        // Plain old data: a u32 slice viewed as bytes.
        unsafe { std::slice::from_raw_parts(self.px.as_ptr() as *const u8, self.px.len() * 4) }
    }
    /// Good-quality resize: averages when shrinking, blends when growing.
    pub fn resized(&self, w: usize, h: usize) -> Image {
        if w == 0 || h == 0 || self.w == 0 || self.h == 0 {
            return Image::new(w, h);
        }
        if w == self.w && h == self.h {
            return self.clone();
        }
        // Two passes; weights are area coverage when shrinking, linear when growing.
        fn weights(src: usize, dst: usize) -> Vec<(usize, Vec<f32>)> {
            let k = src as f32 / dst as f32;
            let support = k.max(1.0);
            (0..dst)
                .map(|i| {
                    let c = (i as f32 + 0.5) * k - 0.5;
                    let lo = (c - support).ceil().max(0.0) as usize;
                    let hi = ((c + support).floor() as i64).clamp(lo as i64, src as i64 - 1) as usize;
                    let mut ws: Vec<f32> =
                        (lo..=hi).map(|s| (1.0 - (s as f32 - c).abs() / support).max(0.0)).collect();
                    let sum: f32 = ws.iter().sum();
                    if sum > 0.0 {
                        ws.iter_mut().for_each(|w| *w /= sum);
                    } else {
                        ws = vec![1.0];
                    }
                    (lo, ws)
                })
                .collect()
        }
        let wx = weights(self.w, w);
        let wy = weights(self.h, h);
        let mut tmp = vec![[0f32; 4]; w * self.h];
        for y in 0..self.h {
            let row = &self.px[y * self.w..(y + 1) * self.w];
            for (x, (lo, ws)) in wx.iter().enumerate() {
                let mut acc = [0f32; 4];
                for (i, k) in ws.iter().enumerate() {
                    let p = row[lo + i].to_le_bytes();
                    for c in 0..4 {
                        acc[c] += p[c] as f32 * k;
                    }
                }
                tmp[y * w + x] = acc;
            }
        }
        let mut out = Image::new(w, h);
        for (y, (lo, ws)) in wy.iter().enumerate() {
            for x in 0..w {
                let mut acc = [0f32; 4];
                for (i, k) in ws.iter().enumerate() {
                    let p = tmp[(lo + i) * w + x];
                    for c in 0..4 {
                        acc[c] += p[c] * k;
                    }
                }
                let b = acc.map(|v| (v + 0.5).clamp(0.0, 255.0) as u8);
                out.px[y * w + x] = u32::from_le_bytes(b);
            }
        }
        out
    }
    /// Scales to cover w×h, cropping what sticks out.
    pub fn cover(&self, w: usize, h: usize) -> Image {
        let k = (w as f32 / self.w.max(1) as f32).max(h as f32 / self.h.max(1) as f32);
        let (nw, nh) = (((self.w as f32 * k).round() as usize).max(w), ((self.h as f32 * k).round() as usize).max(h));
        let big = self.resized(nw, nh);
        let (ox, oy) = ((nw - w) / 2, (nh - h) / 2);
        let mut out = Image::new(w, h);
        for y in 0..h {
            out.px[y * w..(y + 1) * w].copy_from_slice(&big.px[(y + oy) * nw + ox..(y + oy) * nw + ox + w]);
        }
        out
    }
    pub fn save_png(&self, path: &std::path::Path) -> Result<(), String> {
        let mut out = image::RgbaImage::new(self.w as u32, self.h as u32);
        for (p, q) in self.px.iter().zip(out.pixels_mut()) {
            let [b, g, r, a] = p.to_le_bytes();
            let un = |v: u8| if a == 0 { 0 } else { ((v as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8 };
            q.0 = [un(r), un(g), un(b), a];
        }
        out.save(path).map_err(|e| e.to_string())
    }
    /// Three box blurs, close to a Gaussian. `r` is in pixels.
    pub fn blur(&mut self, r: usize) {
        if r == 0 || self.w == 0 || self.h == 0 {
            return;
        }
        for _ in 0..3 {
            box_blur_h(&mut self.px, self.w, self.h, r);
            let mut t = vec![0u32; self.px.len()];
            transpose(&self.px, &mut t, self.w, self.h);
            box_blur_h(&mut t, self.h, self.w, r);
            transpose(&t, &mut self.px, self.h, self.w);
        }
    }
    /// Pushes colours away from grey, like the vibrancy behind frosted panels.
    pub fn saturate(&mut self, k: f32) {
        for p in &mut self.px {
            let [b, g, r, a] = p.to_le_bytes();
            let l = 0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32;
            let f = |v: u8| (l + (v as f32 - l) * k).clamp(0.0, a as f32) as u8;
            *p = u32::from_le_bytes([f(b), f(g), f(r), a]);
        }
    }
    pub fn average(&self) -> Color {
        let step = (self.px.len() / 4096).max(1);
        let (mut s, mut n) = ([0f32; 3], 0f32);
        for p in self.px.iter().step_by(step) {
            let b = p.to_le_bytes();
            (0..3).for_each(|i| s[i] += b[i] as f32);
            n += 255.0;
        }
        Color::rgba(s[2] / n.max(1.0), s[1] / n.max(1.0), s[0] / n.max(1.0), 1.0)
    }
}

fn transpose(src: &[u32], dst: &mut [u32], w: usize, h: usize) {
    const B: usize = 16;
    for by in (0..h).step_by(B) {
        for bx in (0..w).step_by(B) {
            for y in by..(by + B).min(h) {
                for x in bx..(bx + B).min(w) {
                    dst[x * h + y] = src[y * w + x];
                }
            }
        }
    }
}

fn box_blur_h(px: &mut [u32], w: usize, h: usize, r: usize) {
    let n = (2 * r + 1) as u32;
    let k = (1u64 << 32) / n as u64 + 1;
    let mut line = vec![0u32; w];
    for y in 0..h {
        let row = &mut px[y * w..(y + 1) * w];
        line.copy_from_slice(row);
        let at = |i: isize| line[i.clamp(0, w as isize - 1) as usize].to_le_bytes();
        let mut s = [0u32; 4];
        for i in -(r as isize)..=(r as isize) {
            let p = at(i);
            (0..4).for_each(|c| s[c] += p[c] as u32);
        }
        for x in 0..w {
            row[x] = u32::from_le_bytes([0, 1, 2, 3].map(|c| (((s[c] as u64 * k) >> 32) as u32).min(255) as u8));
            let (a, b) = (at(x as isize + r as isize + 1), at(x as isize - r as isize));
            (0..4).for_each(|c| s[c] = s[c] + a[c] as u32 - b[c] as u32);
        }
    }
}

// ------------------------------------------------------------------ canvas

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug)]
struct Clip {
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
}

pub struct Canvas<'a> {
    px: &'a mut [u32],
    pub width: usize,
    pub height: usize,
    /// Physical pixels per logical point.
    pub scale: f32,
    tx: f32,
    ty: f32,
    clip: Clip,
    stack: Vec<(Clip, f32, f32, f32)>,
    opacity: f32,
}

impl<'a> Canvas<'a> {
    pub fn new(px: &'a mut [u32], width: usize, height: usize, scale: f32) -> Self {
        assert!(px.len() >= width * height);
        let clip = Clip { x0: 0, y0: 0, x1: width as i32, y1: height as i32 };
        Self { px, width, height, scale, tx: 0.0, ty: 0.0, clip, stack: vec![], opacity: 1.0 }
    }
    pub fn on_bytes(data: &'a mut [u8], width: usize, height: usize, scale: f32) -> Self {
        let (a, px, _) = unsafe { data.align_to_mut::<u32>() };
        assert!(a.is_empty(), "pixel buffer is not aligned");
        Self::new(px, width, height, scale)
    }
    pub fn on_image(img: &'a mut Image, scale: f32) -> Self {
        let (w, h) = (img.w, img.h);
        Self::new(&mut img.px, w, h, scale)
    }
    pub fn clear(&mut self, c: Color) {
        let c = c.pack();
        self.px[..self.width * self.height].fill(c);
    }

    // -- state
    pub fn save(&mut self) {
        self.stack.push((self.clip, self.tx, self.ty, self.opacity));
    }
    pub fn restore(&mut self) {
        if let Some((c, x, y, o)) = self.stack.pop() {
            self.clip = c;
            self.tx = x;
            self.ty = y;
            self.opacity = o;
        }
    }
    pub fn translate(&mut self, dx: f32, dy: f32) {
        self.tx += dx * self.scale;
        self.ty += dy * self.scale;
    }
    pub fn fade(&mut self, k: f32) {
        self.opacity *= k;
    }
    pub fn clip_rect(&mut self, r: Rect) {
        let (x, y, w, h) = self.phys(r);
        self.clip.x0 = self.clip.x0.max(x.round() as i32);
        self.clip.y0 = self.clip.y0.max(y.round() as i32);
        self.clip.x1 = self.clip.x1.min((x + w).round() as i32);
        self.clip.y1 = self.clip.y1.min((y + h).round() as i32);
    }
    /// The visible area, in current logical coordinates.
    pub fn clip_bounds(&self) -> Rect {
        let s = self.scale;
        Rect::new(
            (self.clip.x0 as f32 - self.tx) / s,
            (self.clip.y0 as f32 - self.ty) / s,
            (self.clip.x1 - self.clip.x0).max(0) as f32 / s,
            (self.clip.y1 - self.clip.y0).max(0) as f32 / s,
        )
    }
    pub fn visible(&self, r: Rect) -> bool {
        let c = self.clip_bounds();
        r.x < c.right() && r.right() > c.x && r.y < c.bottom() && r.bottom() > c.y
    }
    fn phys(&self, r: Rect) -> (f32, f32, f32, f32) {
        let s = self.scale;
        (r.x * s + self.tx, r.y * s + self.ty, r.w * s, r.h * s)
    }
    /// Rounds a coordinate to a whole physical pixel, for crisp hairlines.
    pub fn snap(&self, v: f32) -> f32 {
        (v * self.scale).round() / self.scale
    }
    pub fn hairline(&self) -> f32 {
        1.0 / self.scale.max(1.0)
    }

    #[inline]
    fn put(&mut self, i: usize, c: u32, cov: f32) {
        if cov >= 0.998 {
            self.px[i] = over(self.px[i], c);
        } else if cov > 0.002 {
            self.px[i] = over(self.px[i], mul(c, (cov * 255.0 + 0.5) as u32));
        }
    }

    // -- shapes
    pub fn rect(&mut self, r: Rect, p: impl Into<Paint>) {
        self.fill(r, 0.0, p)
    }

    /// Filled rounded rectangle.
    pub fn fill(&mut self, r: Rect, radii: impl Into<Radii>, p: impl Into<Paint>) {
        let (x, y, w, h) = self.phys(r);
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let paint = p.into();
        let sh = Shader::new(&paint, (x, y, w, h), self.opacity);
        if let Shader::Solid(c) = sh {
            if c == 0 {
                return;
            }
        }
        let rr = RRect::new(x, y, w, h, radii.into(), self.scale);
        let (x0, x1) = ((x.floor() as i32).max(self.clip.x0), ((x + w).ceil() as i32).min(self.clip.x1));
        let (y0, y1) = ((y.floor() as i32).max(self.clip.y0), ((y + h).ceil() as i32).min(self.clip.y1));
        if x0 >= x1 {
            return;
        }
        for py in y0..y1 {
            let fy = py as f32 + 0.5;
            let row = py as usize * self.width;
            // Pixels near the left and right edges need per-pixel coverage; the
            // middle of the row shares one value.
            let (zl, zr) = rr.zones(fy);
            let l_end = ((x + zl).ceil() as i32 + 1).clamp(x0, x1);
            let r_start = ((x + w - zr).floor() as i32 - 1).clamp(l_end, x1);
            for px in (x0..l_end).chain(r_start..x1) {
                let fx = px as f32 + 0.5;
                let cov = rr.coverage(fx, fy);
                if cov > 0.0 {
                    let c = sh.at(fx, fy);
                    self.put(row + px as usize, c, cov);
                }
            }
            if l_end < r_start {
                let cov = (0.5 - ((fy - rr.cy).abs() - rr.hh)).clamp(0.0, 1.0);
                let (a, b) = (row + l_end as usize, row + r_start as usize);
                match sh.row(fy) {
                    Some(c) if cov >= 0.998 && c >> 24 == 255 => self.px[a..b].fill(c),
                    Some(c) => {
                        let c = if cov >= 0.998 { c } else { mul(c, (cov * 255.0 + 0.5) as u32) };
                        if c != 0 {
                            for d in &mut self.px[a..b] {
                                *d = over(*d, c);
                            }
                        }
                    }
                    None => {
                        for (i, d) in self.px[a..b].iter_mut().enumerate() {
                            let c = sh.at(l_end as f32 + i as f32 + 0.5, fy);
                            *d = over(*d, if cov >= 0.998 { c } else { mul(c, (cov * 255.0 + 0.5) as u32) });
                        }
                    }
                }
            }
        }
    }

    /// Outline drawn just inside the edge of the rounded rectangle.
    pub fn stroke(&mut self, r: Rect, radii: impl Into<Radii>, width: f32, c: impl Into<Paint>) {
        let (x, y, w, h) = self.phys(r);
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let bw = width * self.scale;
        let paint = c.into();
        let sh = Shader::new(&paint, (x, y, w, h), self.opacity);
        let rr = RRect::new(x, y, w, h, radii.into(), self.scale);
        let (x0, x1) = ((x.floor() as i32).max(self.clip.x0), ((x + w).ceil() as i32).min(self.clip.x1));
        let (y0, y1) = ((y.floor() as i32).max(self.clip.y0), ((y + h).ceil() as i32).min(self.clip.y1));
        for py in y0..y1 {
            let fy = py as f32 + 0.5;
            let row = py as usize * self.width;
            let (zl, zr) = rr.zones(fy);
            let edge_row = fy < y + bw + 1.0 || fy > y + h - bw - 1.0;
            let (l_end, r_start) = if edge_row {
                (x1, x1)
            } else {
                let l = ((x + zl.max(bw)).ceil() as i32 + 1).clamp(x0, x1.max(x0));
                (l, ((x + w - zr.max(bw)).floor() as i32 - 1).clamp(l, x1.max(l)))
            };
            for px in (x0..l_end).chain(r_start..x1) {
                let fx = px as f32 + 0.5;
                let d = rr.distance(fx, fy);
                let cov = (0.5 - d).clamp(0.0, 1.0) - (0.5 - (d + bw)).clamp(0.0, 1.0);
                if cov > 0.0 {
                    let c = sh.at(fx, fy);
                    self.put(row + px as usize, c, cov);
                }
            }
        }
    }

    pub fn circle(&mut self, cx: f32, cy: f32, r: f32, p: impl Into<Paint>) {
        self.fill(Rect::new(cx - r, cy - r, r * 2.0, r * 2.0), r, p)
    }

    /// Line with round ends.
    pub fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, width: f32, c: Color) {
        let s = self.scale;
        let (ax, ay) = (x0 * s + self.tx, y0 * s + self.ty);
        let (bx, by) = (x1 * s + self.tx, y1 * s + self.ty);
        let hw = width * s / 2.0;
        let c = c.fade(self.opacity).pack();
        let (dx, dy) = (bx - ax, by - ay);
        let l2 = (dx * dx + dy * dy).max(1e-6);
        let px0 = ((ax.min(bx) - hw - 1.0).floor() as i32).max(self.clip.x0);
        let px1 = ((ax.max(bx) + hw + 1.0).ceil() as i32).min(self.clip.x1);
        let py0 = ((ay.min(by) - hw - 1.0).floor() as i32).max(self.clip.y0);
        let py1 = ((ay.max(by) + hw + 1.0).ceil() as i32).min(self.clip.y1);
        for py in py0..py1 {
            for px in px0..px1 {
                let (fx, fy) = (px as f32 + 0.5 - ax, py as f32 + 0.5 - ay);
                let t = ((fx * dx + fy * dy) / l2).clamp(0.0, 1.0);
                let (ex, ey) = (fx - t * dx, fy - t * dy);
                let cov = (hw + 0.5 - (ex * ex + ey * ey).sqrt()).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.put(py as usize * self.width + px as usize, c, cov);
                }
            }
        }
    }

    pub fn polyline(&mut self, pts: &[(f32, f32)], width: f32, c: Color) {
        let mut pb = tiny_skia::PathBuilder::new();
        for (i, p) in pts.iter().enumerate() {
            if i == 0 {
                pb.move_to(p.0, p.1)
            } else {
                pb.line_to(p.0, p.1)
            }
        }
        if let Some(p) = pb.finish() {
            self.stroke_path(&p, width, c);
        }
    }

    /// Soft shadow of a rounded rectangle.
    pub fn shadow(&mut self, r: Rect, radius: f32, blur: f32, c: Color) {
        let (x, y, w, h) = self.phys(r);
        let sigma = (blur * self.scale / 2.0).max(0.5);
        let ext = sigma * 3.0;
        let rad = (radius * self.scale + sigma * 0.8).min(w.min(h) / 2.0);
        let rr = RRect::new(x, y, w, h, Radii::from(rad), 1.0);
        let base = c.fade(self.opacity).pack();
        // Fraction of a Gaussian inside the edge, by distance to it.
        let lut: Vec<u32> = (0..=256)
            .map(|i| {
                let d = (i as f32 / 256.0 * 2.0 - 1.0) * ext;
                mul(base, (255.0 * (0.5 - 0.5 * erf(d / (sigma * std::f32::consts::SQRT_2)))) as u32)
            })
            .collect();
        let y0 = ((y - ext).floor() as i32).max(self.clip.y0);
        let y1 = ((y + h + ext).ceil() as i32).min(self.clip.y1);
        let x0 = ((x - ext).floor() as i32).max(self.clip.x0);
        let x1 = ((x + w + ext).ceil() as i32).min(self.clip.x1);
        for py in y0..y1 {
            let fy = py as f32 + 0.5;
            for px in x0..x1 {
                let d = rr.distance(px as f32 + 0.5, fy);
                if d < ext {
                    let c = lut[(((d / ext).max(-1.0) + 1.0) * 128.0) as usize];
                    let i = py as usize * self.width + px as usize;
                    self.px[i] = over(self.px[i], c);
                }
            }
        }
    }

    // -- images
    pub fn image(&mut self, img: &Image, dst: Rect, radii: impl Into<Radii>, alpha: f32) {
        let (x, y, w, h) = self.phys(dst);
        if w <= 0.0 || h <= 0.0 || img.w == 0 || img.h == 0 {
            return;
        }
        let k = ((alpha * self.opacity).clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
        if k == 0 {
            return;
        }
        let radii = radii.into();
        let square = radii == Radii::default();
        let exact = (w - img.w as f32).abs() < 0.6 && (h - img.h as f32).abs() < 0.6;
        let (x, y) = if exact { (x.round(), y.round()) } else { (x, y) };
        let rr = RRect::new(x, y, w, h, radii, self.scale);
        let y0 = (y.floor() as i32).max(self.clip.y0);
        let y1 = ((y + h).ceil() as i32).min(self.clip.y1);
        let x0 = (x.floor() as i32).max(self.clip.x0);
        let x1 = ((x + w).ceil() as i32).min(self.clip.x1);
        let (sx, sy) = (img.w as f32 / w, img.h as f32 / h);
        for py in y0..y1 {
            let fy = py as f32 + 0.5;
            let row = py as usize * self.width;
            let v = (fy - y) * sy - 0.5;
            for px in x0..x1 {
                let fx = px as f32 + 0.5;
                let c = if exact {
                    let (ix, iy) = (px - x as i32, py - y as i32);
                    if ix < 0 || iy < 0 || ix as usize >= img.w || iy as usize >= img.h {
                        continue;
                    }
                    img.px[iy as usize * img.w + ix as usize]
                } else {
                    sample(img, (fx - x) * sx - 0.5, v)
                };
                if c == 0 {
                    continue;
                }
                let c = if k == 255 { c } else { mul(c, k) };
                if square && exact {
                    self.px[row + px as usize] = over(self.px[row + px as usize], c);
                } else {
                    let cov = rr.coverage(fx, fy);
                    self.put(row + px as usize, c, cov);
                }
            }
        }
    }

    /// Draws an alpha mask (0..255 per pixel) tinted with a colour, at physical pixels.
    fn mask(&mut self, m: &[u8], mw: usize, mh: usize, x: i32, y: i32, c: u32) {
        let x0 = x.max(self.clip.x0);
        let x1 = (x + mw as i32).min(self.clip.x1);
        for py in y.max(self.clip.y0)..(y + mh as i32).min(self.clip.y1) {
            let src = &m[(py - y) as usize * mw..];
            let row = py as usize * self.width;
            for px in x0..x1 {
                let a = src[(px - x) as usize] as u32;
                if a != 0 {
                    let d = &mut self.px[row + px as usize];
                    *d = over(*d, if a == 255 { c } else { mul(c, a) });
                }
            }
        }
    }

    // -- vector paths (icons, charts), rasterised by tiny-skia
    pub fn fill_path(&mut self, path: &tiny_skia::Path, p: impl Into<Paint>) {
        self.path_with(path, None, p.into())
    }
    pub fn stroke_path(&mut self, path: &tiny_skia::Path, width: f32, c: impl Into<Paint>) {
        self.path_with(path, Some(width), c.into())
    }
    fn path_with(&mut self, path: &tiny_skia::Path, stroke: Option<f32>, paint: Paint) {
        let b = path.bounds();
        let pad = stroke.unwrap_or(0.0) * 1.5 + 1.0;
        let (x, y, w, h) = self.phys(Rect::new(b.x() - pad, b.y() - pad, b.width() + 2.0 * pad, b.height() + 2.0 * pad));
        let ix0 = (x.floor() as i32).max(self.clip.x0);
        let iy0 = (y.floor() as i32).max(self.clip.y0);
        let ix1 = ((x + w).ceil() as i32).min(self.clip.x1);
        let iy1 = ((y + h).ceil() as i32).min(self.clip.y1);
        if ix0 >= ix1 || iy0 >= iy1 {
            return;
        }
        let (mw, mh) = ((ix1 - ix0) as u32, (iy1 - iy0) as u32);
        let Some(mut mask) = tiny_skia::Mask::new(mw, mh) else { return };
        let t = tiny_skia::Transform::from_scale(self.scale, self.scale)
            .post_translate(self.tx - ix0 as f32, self.ty - iy0 as f32);
        match stroke {
            None => mask.fill_path(path, tiny_skia::FillRule::Winding, true, t),
            Some(sw) => {
                let st = tiny_skia::Stroke {
                    width: sw,
                    line_cap: tiny_skia::LineCap::Round,
                    line_join: tiny_skia::LineJoin::Round,
                    ..Default::default()
                };
                let Some(out) = path.stroke(&st, self.scale.max(1.0)) else { return };
                mask.fill_path(&out, tiny_skia::FillRule::Winding, true, t);
            }
        }
        let br = self.phys(Rect::new(b.x(), b.y(), b.width(), b.height()));
        let sh = Shader::new(&paint, br, self.opacity);
        if let Shader::Solid(c) = sh {
            self.mask(mask.data(), mw as usize, mh as usize, ix0, iy0, c);
            return;
        }
        for my in 0..mh as i32 {
            for mx in 0..mw as i32 {
                let a = mask.data()[(my * mw as i32 + mx) as usize] as u32;
                if a != 0 {
                    let (px, py) = (ix0 + mx, iy0 + my);
                    let c = mul(sh.at(px as f32 + 0.5, py as f32 + 0.5), a);
                    let d = &mut self.px[py as usize * self.width + px as usize];
                    *d = over(*d, c);
                }
            }
        }
    }

    // -- text
    /// One line of text, vertically centred in `r`, shortened with "…" if too long.
    pub fn text(&mut self, r: Rect, s: &str, st: &TextStyle, align: Align) -> f32 {
        if s.is_empty() || r.w <= 0.0 {
            return 0.0;
        }
        let l = text::line(s, st, Some(r.w), self.scale);
        let x = match align {
            Align::Left => r.x,
            Align::Center => r.x + (r.w - l.width) / 2.0,
            Align::Right => r.right() - l.width,
        };
        // Centres the capital letters, which looks right for labels.
        let base = r.cy() + st.size * 0.3636;
        self.layout(&l, x, base - l.first_baseline, st.color);
        l.width
    }
    /// One line at a position; `y` is the top of the line box.
    pub fn text_at(&mut self, x: f32, y: f32, s: &str, st: &TextStyle) -> f32 {
        let l = text::line(s, st, None, self.scale);
        self.layout(&l, x, y, st.color);
        l.width
    }
    /// Wrapped text from the top of `r`. Returns the height used.
    pub fn paragraph(&mut self, r: Rect, s: &str, st: &TextStyle, align: Align) -> f32 {
        let l = text::wrapped(s, st, r.w, align, self.scale);
        self.layout(&l, r.x, r.y, st.color);
        l.height
    }
    pub fn layout(&mut self, l: &Rc<text::Layout>, x: f32, y: f32, color: Color) {
        let s = self.scale;
        let (ox, oy) = (x * s + self.tx, y * s + self.ty);
        if oy > self.clip.y1 as f32 || oy + l.height * s < self.clip.y0 as f32 {
            return;
        }
        let base = color.fade(self.opacity).pack();
        let op = self.opacity;
        let dark_on_light = color.luma() < 0.5;
        text::with(|t| {
            for run in &l.runs {
                let by = (oy + run.baseline * s).round();
                if by < self.clip.y0 as f32 - 2.0 * l.line_height * s || by > self.clip.y1 as f32 + 2.0 * l.line_height * s {
                    continue;
                }
                for g in &run.glyphs {
                    let pg = g.physical((ox, by), s);
                    if pg.x > self.clip.x1 {
                        continue;
                    }
                    let c = g.color_opt.map(|c| {
                        let [r, gr, b, a] = c.as_rgba();
                        Color::rgba(r as f32 / 255.0, gr as f32 / 255.0, b as f32 / 255.0, a as f32 / 255.0 * op).pack()
                    });
                    let Some(img) = t.glyph(pg.cache_key) else { continue };
                    let (gx, gy) = (pg.x + img.placement.left, pg.y - img.placement.top);
                    let (gw, gh) = (img.placement.width as usize, img.placement.height as usize);
                    match img.content {
                        cosmic_text::SwashContent::Mask => {
                            self.glyph_mask(&img.data, gw, gh, gx, gy, c.unwrap_or(base), dark_on_light)
                        }
                        cosmic_text::SwashContent::Color => self.glyph_color(&img.data, gw, gh, gx, gy, op * color.a),
                        cosmic_text::SwashContent::SubpixelMask => {}
                    }
                }
            }
        });
    }
    #[allow(clippy::too_many_arguments)]
    fn glyph_mask(&mut self, m: &[u8], mw: usize, mh: usize, x: i32, y: i32, c: u32, dark: bool) {
        let x0 = x.max(self.clip.x0);
        let x1 = (x + mw as i32).min(self.clip.x1);
        for py in y.max(self.clip.y0)..(y + mh as i32).min(self.clip.y1) {
            let src = &m[(py - y) as usize * mw..];
            let row = py as usize * self.width;
            for px in x0..x1 {
                let a = src[(px - x) as usize] as u32;
                if a == 0 {
                    continue;
                }
                // Blending in sRGB thins dark text a little; lift the mid tones.
                let a = if dark { a + (a * (255 - a)) / 900 } else { a };
                let d = &mut self.px[row + px as usize];
                *d = over(*d, mul(c, a.min(255)));
            }
        }
    }
    fn glyph_color(&mut self, m: &[u8], mw: usize, mh: usize, x: i32, y: i32, op: f32) {
        let k = (op.clamp(0.0, 1.0) * 255.0) as u32;
        for py in y.max(self.clip.y0)..(y + mh as i32).min(self.clip.y1) {
            for px in x.max(self.clip.x0)..(x + mw as i32).min(self.clip.x1) {
                let i = ((py - y) as usize * mw + (px - x) as usize) * 4;
                let a = m[i + 3] as u32;
                if a != 0 {
                    let p = m[i + 2] as u32 | (m[i + 1] as u32) << 8 | (m[i] as u32) << 16 | 0xff00_0000;
                    let d = &mut self.px[py as usize * self.width + px as usize];
                    *d = over(*d, mul(p, a * k / 255));
                }
            }
        }
    }
}

#[inline]
fn sample(img: &Image, u: f32, v: f32) -> u32 {
    let (w, h) = (img.w as i32, img.h as i32);
    let (x, y) = (u.floor(), v.floor());
    let (fx, fy) = (((u - x) * 256.0) as u32, ((v - y) * 256.0) as u32);
    let (x0, y0) = ((x as i32).clamp(0, w - 1), (y as i32).clamp(0, h - 1));
    let (x1, y1) = ((x as i32 + 1).clamp(0, w - 1), (y as i32 + 1).clamp(0, h - 1));
    let p = |x: i32, y: i32| img.px[(y * w + x) as usize];
    let lerp = |a: u32, b: u32, t: u32| -> u32 {
        let m = 0x00ff_00ff;
        let rb = ((a & m) * (256 - t) + (b & m) * t) >> 8 & m;
        let ag = (((a >> 8) & m) * (256 - t) + ((b >> 8) & m) * t) & 0xff00_ff00;
        rb | ag
    };
    lerp(lerp(p(x0, y0), p(x1, y0), fx), lerp(p(x0, y1), p(x1, y1), fx), fy)
}

/// Signed-distance rounded rectangle, in physical pixels.
struct RRect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    cx: f32,
    cy: f32,
    hw: f32,
    hh: f32,
    r: Radii,
}

impl RRect {
    fn new(x: f32, y: f32, w: f32, h: f32, r: Radii, scale: f32) -> Self {
        let m = w.min(h) / 2.0;
        let c = |v: f32| (v * scale).clamp(0.0, m);
        let r = Radii::new(c(r.tl), c(r.tr), c(r.br), c(r.bl));
        Self { x, y, w, h, cx: x + w / 2.0, cy: y + h / 2.0, hw: w / 2.0, hh: h / 2.0, r }
    }
    #[inline]
    fn distance(&self, px: f32, py: f32) -> f32 {
        let (dx, dy) = (px - self.cx, py - self.cy);
        let r = match (dx < 0.0, dy < 0.0) {
            (true, true) => self.r.tl,
            (false, true) => self.r.tr,
            (false, false) => self.r.br,
            (true, false) => self.r.bl,
        };
        let (qx, qy) = (dx.abs() - self.hw + r, dy.abs() - self.hh + r);
        if qx > 0.0 && qy > 0.0 {
            (qx * qx + qy * qy).sqrt() - r
        } else {
            qx.max(qy) - r
        }
    }
    #[inline]
    fn coverage(&self, px: f32, py: f32) -> f32 {
        (0.5 - self.distance(px, py)).clamp(0.0, 1.0)
    }
    /// How far in from the left and right edges a row needs per-pixel work.
    fn zones(&self, py: f32) -> (f32, f32) {
        let _ = self.x;
        let z = |rt: f32, rb: f32| {
            let mut v = 0.0f32;
            if py < self.y + rt {
                v = v.max(rt);
            }
            if py > self.y + self.h - rb {
                v = v.max(rb);
            }
            v
        };
        let l = z(self.r.tl, self.r.bl);
        let r = z(self.r.tr, self.r.br);
        (l.min(self.w), r.min(self.w))
    }
}

pub fn erf(x: f32) -> f32 {
    let t = 1.0 / (1.0 + 0.3275911 * x.abs());
    let y = 1.0
        - (((((1.061405429 * t - 1.453152027) * t) + 1.421413741) * t - 0.284496736) * t + 0.254829592) * t * (-x * x).exp();
    if x < 0.0 {
        -y
    } else {
        y
    }
}
