//! Text shaping, measuring and glyph lookup, with a small cache so labels that
//! don't change cost almost nothing to draw again.

use crate::gfx::{Align, Color};
use cosmic_text::{
    Attrs, Buffer, CacheKey, Ellipsize, EllipsizeHeightLimit, Family, FeatureTag, FontFeatures, FontSystem, LayoutGlyph,
    Metrics, Shaping, Style, SwashCache, SwashImage, Weight, Wrap,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

pub const UI_FONT: &str = "Inter Variable";
pub const MONO_FONT: &str = "JetBrains Mono";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    pub size: f32,
    pub weight: u16,
    pub color: Color,
    pub mono: bool,
    pub italic: bool,
    /// Same-width digits, for clocks and tables.
    pub tabular: bool,
    pub line_height: f32,
}

impl TextStyle {
    pub fn new(size: f32, color: Color) -> Self {
        Self { size, weight: 400, color, mono: false, italic: false, tabular: false, line_height: 1.3 }
    }
    pub fn weight(mut self, w: u16) -> Self {
        self.weight = w;
        self
    }
    pub fn medium(self) -> Self {
        self.weight(500)
    }
    pub fn semibold(self) -> Self {
        self.weight(600)
    }
    pub fn bold(self) -> Self {
        self.weight(700)
    }
    pub fn color(mut self, c: Color) -> Self {
        self.color = c;
        self
    }
    pub fn size(mut self, s: f32) -> Self {
        self.size = s;
        self
    }
    pub fn mono(mut self) -> Self {
        self.mono = true;
        self
    }
    pub fn italic(mut self) -> Self {
        self.italic = true;
        self
    }
    pub fn tabular(mut self) -> Self {
        self.tabular = true;
        self
    }
    pub fn line_height(mut self, l: f32) -> Self {
        self.line_height = l;
        self
    }
    pub fn attrs(&self) -> Attrs<'static> {
        attrs(self)
    }
}

pub fn attrs(st: &TextStyle) -> Attrs<'static> {
    let mut a = Attrs::new()
        .family(Family::Name(if st.mono { MONO_FONT } else { UI_FONT }))
        .weight(Weight(st.weight))
        .style(if st.italic { Style::Italic } else { Style::Normal });
    if !st.mono {
        // Inter is spaced a little loosely for interface sizes.
        a = a.letter_spacing(if st.size >= 20.0 { -0.018 } else { -0.008 });
        if st.tabular {
            let mut f = FontFeatures::new();
            f.enable(FeatureTag::new(b"tnum"));
            a = a.font_features(f);
        }
    } else {
        // Keep "->" and "!=" as typed instead of joining them into symbols.
        let mut f = FontFeatures::new();
        for t in [b"calt", b"liga", b"clig"] {
            f.disable(FeatureTag::new(t));
        }
        a = a.font_features(f);
    }
    a
}

pub struct Run {
    pub baseline: f32,
    pub width: f32,
    pub glyphs: Vec<LayoutGlyph>,
}

pub struct Layout {
    pub runs: Vec<Run>,
    pub width: f32,
    pub height: f32,
    pub line_height: f32,
    pub first_baseline: f32,
}

pub struct Engine {
    pub fonts: FontSystem,
    swash: SwashCache,
    cache: HashMap<u64, (Rc<Layout>, u32)>,
    tick: u32,
}

impl Engine {
    fn new() -> Self {
        Self { fonts: FontSystem::new(), swash: SwashCache::new(), cache: HashMap::new(), tick: 0 }
    }
    pub fn glyph(&mut self, k: CacheKey) -> Option<&SwashImage> {
        self.swash.get_image(&mut self.fonts, k).as_ref()
    }
    fn layout(&mut self, s: &str, st: &TextStyle, width: Option<f32>, wrap: bool, align: Align) -> Rc<Layout> {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        s.hash(&mut h);
        ((st.size * 16.0) as u32, st.weight, st.mono, st.italic, st.tabular, (st.line_height * 64.0) as u32).hash(&mut h);
        (width.map(|w| (w * 4.0) as i32), wrap, align as u8).hash(&mut h);
        let key = h.finish();
        self.tick = self.tick.wrapping_add(1);
        if let Some(e) = self.cache.get_mut(&key) {
            e.1 = self.tick;
            return e.0.clone();
        }
        let m = Metrics::new(st.size, st.size * st.line_height);
        let mut b = Buffer::new_empty(m);
        if wrap {
            b.set_wrap(Wrap::WordOrGlyph);
            b.set_size(width, None);
        } else {
            b.set_wrap(Wrap::None);
            b.set_size(width.map(|w| w.max(1.0)), None);
            if width.is_some() {
                b.set_ellipsize(Ellipsize::End(EllipsizeHeightLimit::Lines(1)));
            }
        }
        let al = match (wrap, align) {
            (true, Align::Center) => Some(cosmic_text::Align::Center),
            (true, Align::Right) => Some(cosmic_text::Align::Right),
            _ => Some(cosmic_text::Align::Left),
        };
        let clean;
        let s = if !wrap && s.contains(['\n', '\r', '\t']) {
            clean = s.replace(['\n', '\r', '\t'], " ");
            &clean
        } else {
            s
        };
        b.set_text(s, &attrs(st), Shaping::Advanced, al);
        b.shape_until_scroll(&mut self.fonts, false);
        let l = Rc::new(from_buffer(&b));
        if self.cache.len() > 4000 {
            let old = self.tick.wrapping_sub(2000);
            self.cache.retain(|_, v| v.1 > old);
        }
        self.cache.insert(key, (l.clone(), self.tick));
        l
    }
}

pub fn from_buffer(b: &Buffer) -> Layout {
    let mut l = Layout { runs: vec![], width: 0.0, height: 0.0, line_height: b.metrics().line_height, first_baseline: 0.0 };
    for r in b.layout_runs() {
        if l.runs.is_empty() {
            l.first_baseline = r.line_y;
        }
        l.width = l.width.max(r.line_w);
        l.height = l.height.max(r.line_top + r.line_height);
        l.runs.push(Run { baseline: r.line_y, width: r.line_w, glyphs: r.glyphs.to_vec() });
    }
    l
}

thread_local! {
    static ENGINE: RefCell<Engine> = RefCell::new(Engine::new());
}

pub fn with<R>(f: impl FnOnce(&mut Engine) -> R) -> R {
    ENGINE.with(|e| f(&mut e.borrow_mut()))
}

/// A single line, shortened with "…" when it's wider than `max`.
pub fn line(s: &str, st: &TextStyle, max: Option<f32>, _scale: f32) -> Rc<Layout> {
    with(|e| {
        let l = e.layout(s, st, None, false, Align::Left);
        match max {
            Some(m) if l.width > m + 0.5 => e.layout(s, st, Some(m), false, Align::Left),
            _ => l,
        }
    })
}

pub fn wrapped(s: &str, st: &TextStyle, width: f32, align: Align, _scale: f32) -> Rc<Layout> {
    with(|e| e.layout(s, st, Some(width), true, align))
}

pub fn width(s: &str, st: &TextStyle) -> f32 {
    if s.is_empty() {
        return 0.0;
    }
    line(s, st, None, 1.0).width
}

/// Where the caret sits before each character: (byte index, x).
pub fn caret_stops(s: &str, st: &TextStyle) -> Vec<(usize, f32)> {
    let mut v = vec![(0, 0.0)];
    let l = line(s, st, None, 1.0);
    if let Some(r) = l.runs.first() {
        for g in &r.glyphs {
            // A ligature covers several characters; spread the stops across it.
            let part = s.get(g.start..g.end).unwrap_or("");
            let n = part.chars().count().max(1) as f32;
            for (i, (o, c)) in part.char_indices().enumerate() {
                v.push((g.start + o + c.len_utf8(), g.x + g.w * (i + 1) as f32 / n));
            }
        }
    }
    v
}
