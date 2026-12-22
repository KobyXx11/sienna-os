//! App and file icons. Sienna's own icons are drawn here in code at any size;
//! other apps' icons are looked up in the system's icon folders.

use crate::gfx::{Align, Canvas, Color, Image, Paint, Radii, Rect};
use crate::symbols::{gear_path, parse_path};
use crate::text::TextStyle;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use tiny_skia::PathBuilder;

const fn c(v: u32) -> Color {
    Color::hex(v)
}

thread_local! {
    static CACHE: RefCell<HashMap<(String, u32), Rc<Image>>> = RefCell::new(HashMap::new());
}

/// Icon for an app or a file kind, `px` pixels square. `name` is either one of
/// Sienna's own icon names, an icon name from a .desktop file, or a file path.
pub fn icon(name: &str, px: u32) -> Rc<Image> {
    let px = px.clamp(8, 1024);
    let key = (cache_name(name), px);
    if let Some(i) = CACHE.with(|c| c.borrow().get(&key).cloned()) {
        return i;
    }
    let img = Rc::new(draw_icon(name, px));
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() > 600 {
            c.clear();
        }
        c.insert(key, img.clone());
    });
    img
}

/// The calendar and clock icons show the real date and time, so their cache
/// entries expire when those change.
fn cache_name(name: &str) -> String {
    match name {
        "sienna-calendar" => {
            let t = local_time();
            format!("{name}@{}-{}", t.tm_mon, t.tm_mday)
        }
        "sienna-clock" => {
            let t = local_time();
            format!("{name}@{}:{}", t.tm_hour, t.tm_min)
        }
        _ => name.to_string(),
    }
}

pub fn local_time() -> libc::tm {
    unsafe {
        let mut t: libc::time_t = 0;
        libc::time(&mut t);
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        tm
    }
}

pub fn is_builtin(name: &str) -> bool {
    name.starts_with("sienna-") || name.starts_with("file-") || name.starts_with("folder")
}

fn draw_icon(name: &str, px: u32) -> Image {
    let mut img = Image::new(px as usize, px as usize);
    if is_builtin(name) {
        // Everything below is drawn in a 100×100 space.
        let mut cv = Canvas::on_image(&mut img, px as f32 / 100.0);
        builtin(&mut cv, name);
        return img;
    }
    // Sienna's own icons keep a little space around them; give others the same.
    let inner = (px as f32 * 0.88).round() as u32;
    if let Some(i) = find_icon_file(name, inner).and_then(|p| load_icon(&p, inner)) {
        let (w, edge, n) = (px as usize, ((px - inner) / 2) as usize, inner as usize);
        for y in 0..n {
            img.px[(y + edge) * w + edge..][..n].copy_from_slice(&i.px[y * n..(y + 1) * n]);
        }
        return img;
    }
    let mut cv = Canvas::on_image(&mut img, px as f32 / 100.0);
    generic_app(&mut cv);
    img
}

fn load_icon(p: &Path, px: u32) -> Option<Image> {
    if p.extension().is_some_and(|e| e == "svg" || e == "svgz") {
        #[cfg(feature = "svg")]
        {
            let data = std::fs::read(p).ok()?;
            let tree = resvg::usvg::Tree::from_data(&data, &resvg::usvg::Options::default()).ok()?;
            let mut pm = resvg::tiny_skia::Pixmap::new(px, px)?;
            let k = px as f32 / tree.size().width().max(tree.size().height());
            resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(k, k), &mut pm.as_mut());
            let v = pm.data().chunks_exact(4).map(|c| u32::from_le_bytes([c[2], c[1], c[0], c[3]])).collect();
            return Some(Image { w: px as usize, h: px as usize, px: v });
        }
        #[cfg(not(feature = "svg"))]
        return None;
    }
    let i = Image::load(p)?;
    if i.w == i.h {
        return Some(i.resized(px as usize, px as usize));
    }
    // Keep the shape of icons that aren't square.
    let k = px as f32 / i.w.max(i.h) as f32;
    let (w, h) = (((i.w as f32 * k) as usize).max(1), ((i.h as f32 * k) as usize).max(1));
    let small = i.resized(w, h);
    let mut out = Image::new(px as usize, px as usize);
    let (ox, oy) = ((px as usize - w) / 2, (px as usize - h) / 2);
    for y in 0..h {
        out.px[(y + oy) * px as usize + ox..][..w].copy_from_slice(&small.px[y * w..(y + 1) * w]);
    }
    Some(out)
}

/// Finds the best file for an icon name, the way desktops look them up.
pub fn find_icon_file(name: &str, px: u32) -> Option<PathBuf> {
    if name.is_empty() {
        return None;
    }
    if name.starts_with('/') {
        return Path::new(name).exists().then(|| PathBuf::from(name));
    }
    let home = std::env::var("HOME").unwrap_or_default();
    let roots = [
        format!("{home}/.local/share/icons/hicolor"),
        format!("{home}/.local/share/flatpak/exports/share/icons/hicolor"),
        "/var/lib/flatpak/exports/share/icons/hicolor".into(),
        "/usr/share/icons/hicolor".into(),
        "/usr/local/share/icons/hicolor".into(),
        "/usr/share/icons/Adwaita".into(),
    ];
    let mut sizes = [512, 256, 192, 128, 96, 72, 64, 48, 36, 32, 24, 22, 16];
    // Nearest size at or above what we need first, then the biggest smaller one.
    sizes.sort_by_key(|s| if *s >= px { *s - px } else { 10_000 - *s });
    for r in &roots {
        for s in sizes {
            for p in [format!("{r}/{s}x{s}/apps/{name}.png"), format!("{r}/{s}x{s}@2/apps/{name}.png")] {
                if Path::new(&p).exists() {
                    return Some(p.into());
                }
            }
        }
        for p in [format!("{r}/scalable/apps/{name}.svg"), format!("{r}/symbolic/apps/{name}-symbolic.svg")] {
            if Path::new(&p).exists() {
                return Some(p.into());
            }
        }
    }
    for e in ["png", "svg", "xpm"] {
        for d in ["/usr/share/pixmaps", "/usr/share/icons"] {
            let p = format!("{d}/{name}.{e}");
            if e != "xpm" && Path::new(&p).exists() {
                return Some(p.into());
            }
        }
    }
    None
}

// ---------------------------------------------------------------- app icons

/// Continuous-curvature rounded square, like the shape of a pebble.
fn squircle(r: Rect) -> tiny_skia::Path {
    let mut pb = PathBuilder::new();
    let n = 180;
    let e = 2.0 / 5.2;
    for i in 0..n {
        let t = i as f32 / n as f32 * std::f32::consts::TAU;
        let (s, c) = t.sin_cos();
        let x = r.cx() + r.w / 2.0 * c.abs().powf(e) * c.signum();
        let y = r.cy() + r.h / 2.0 * s.abs().powf(e) * s.signum();
        if i == 0 {
            pb.move_to(x, y)
        } else {
            pb.line_to(x, y)
        }
    }
    pb.close();
    pb.finish().unwrap()
}

const BODY: Rect = Rect::new(9.5, 8.5, 81.0, 81.0);

fn body(cv: &mut Canvas, p: Paint) {
    cv.shadow(BODY.inset(1.5).offset(0.0, 1.8), 18.0, 5.0, Color::black(0.34));
    cv.fill_path(&squircle(BODY), p);
}

/// A faint light edge that makes the icon look like it has thickness.
fn gloss(cv: &mut Canvas) {
    let edge = Paint::Linear {
        from: (0.0, 0.0),
        to: (0.0, 1.0),
        stops: vec![(0.0, Color::white(0.55)), (0.25, Color::white(0.12)), (0.8, Color::white(0.05)), (1.0, Color::white(0.22))],
    };
    cv.stroke_path(&squircle(BODY.inset(0.5)), 0.9, edge);
}

fn path(cv: &mut Canvas, d: &str, p: impl Into<Paint>) {
    if let Some(q) = parse_path(d) {
        cv.fill_path(&q, p)
    }
}
fn stroke(cv: &mut Canvas, d: &str, w: f32, p: impl Into<Paint>) {
    if let Some(q) = parse_path(d) {
        cv.stroke_path(&q, w, p)
    }
}

fn builtin(cv: &mut Canvas, name: &str) {
    match name {
        "sienna-files" => {
            body(cv, Paint::vertical(c(0x6fd0ff), c(0x1673ee)));
            path(cv, "M24 35a4 4 0 0 1 4-4h14.5a4 4 0 0 1 2.9 1.2l3.4 3.6h23.2a4 4 0 0 1 4 4v8h-52z", c(0xbfe0ff));
            cv.shadow(Rect::new(25.0, 43.0, 50.0, 26.0), 4.0, 4.0, Color::black(0.22));
            cv.fill(Rect::new(22.5, 42.0, 55.0, 28.0), 5.0, Paint::vertical(Color::WHITE, c(0xdcebff)));
            cv.fill(Rect::new(37.0, 60.5, 26.0, 3.4), 1.7, c(0x9cc5f7));
            gloss(cv);
        }
        "sienna-launcher" => {
            body(cv, Paint::vertical(c(0xfafbfd), c(0xcfd4dd)));
            let cols = [0xff5f57, 0xff9f0a, 0xffd60a, 0x34c759, 0x30b0c7, 0x0a84ff, 0x5e5ce6, 0xbf5af2, 0x8e8e93];
            for (i, k) in cols.iter().enumerate() {
                let (x, y) = (24.5 + (i % 3) as f32 * 18.0, 23.5 + (i / 3) as f32 * 18.0);
                let k = c(*k);
                cv.fill(Rect::new(x, y, 15.0, 15.0), 4.2, Paint::vertical(k.mix(Color::WHITE, 0.22), k));
            }
            gloss(cv);
        }
        "sienna-terminal" => {
            body(cv, Paint::vertical(c(0xd8dade), c(0x8a8d94)));
            cv.fill(BODY.inset(4.6), 14.5, Paint::vertical(c(0x34363c), c(0x101114)));
            stroke(cv, "M25 33l9.5 8l-9.5 8", 4.6, c(0x4be36a));
            cv.fill(Rect::new(39.0, 47.6, 17.0, 4.2), 1.6, Color::WHITE);
            gloss(cv);
        }
        "sienna-editor" => {
            body(cv, Paint::vertical(Color::WHITE, c(0xe3e6ec)));
            for i in 0..5 {
                let w = [46.0, 40.0, 46.0, 34.0, 24.0][i];
                cv.fill(Rect::new(24.0, 25.0 + i as f32 * 9.4, w, 3.4), 1.7, c(0xb4bccb));
            }
            // Pencil lying across the page.
            path(cv, "M46 74l3.6-12.4l25.2-25.2a4 4 0 0 1 5.6 0l3.2 3.2a4 4 0 0 1 0 5.6l-25.2 25.2z", Paint::diagonal(c(0xffc53d), c(0xff8a1f)));
            path(cv, "M46 74l3.6-12.4l8.8 8.8z", c(0xf6dcb6));
            path(cv, "M46 74l1.5-5l3.5 3.5z", c(0x3a3a3c));
            path(cv, "M70.8 40.4l4-4a4 4 0 0 1 5.6 0l3.2 3.2a4 4 0 0 1 0 5.6l-4 4z", c(0xff6b81));
            gloss(cv);
        }
        "sienna-notes" => {
            body(cv, Paint::vertical(Color::WHITE, c(0xeeeef0)));
            cv.save();
            cv.clip_rect(Rect::new(0.0, 0.0, 100.0, 29.0));
            cv.fill_path(&squircle(BODY), Paint::vertical(c(0xffdf5e), c(0xffc21a)));
            cv.restore();
            for i in 0..15 {
                cv.circle(15.0 + i as f32 * 5.0, 34.0, 0.9, c(0xc7c7cc));
            }
            for i in 0..4 {
                cv.fill(Rect::new(19.0, 43.0 + i as f32 * 10.6, 62.0, 1.5), 0.7, c(0xd1d1d6));
            }
            gloss(cv);
        }
        "sienna-calculator" => {
            body(cv, Paint::vertical(c(0x4a4c52), c(0x1d1e21)));
            cv.fill(Rect::new(21.0, 19.0, 58.0, 15.0), 3.6, Paint::vertical(c(0x0f1012), c(0x26282c)));
            cv.fill(Rect::new(66.0, 23.0, 8.0, 7.0), 2.5, Color::white(0.9));
            for r in 0..4 {
                for q in 0..4 {
                    let col = if q == 3 { c(0xff9f0a) } else if r == 0 { c(0xb9bbc1) } else { c(0x6c6e75) };
                    cv.fill(Rect::new(21.0 + q as f32 * 15.2, 38.5 + r as f32 * 11.4, 12.4, 9.2), 4.0, col);
                }
            }
            gloss(cv);
        }
        "sienna-calendar" => {
            body(cv, Paint::vertical(Color::WHITE, c(0xf0f0f3)));
            let t = local_time();
            let m = ["JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC"][t.tm_mon.clamp(0, 11) as usize];
            cv.text(Rect::new(10.0, 16.0, 80.0, 17.0), m, &TextStyle::new(14.5, c(0xff3b30)).semibold(), Align::Center);
            cv.text(Rect::new(10.0, 31.0, 80.0, 52.0), &t.tm_mday.to_string(), &TextStyle::new(46.0, c(0x1c1c1e)).weight(300), Align::Center);
            gloss(cv);
        }
        "sienna-clock" => {
            body(cv, Paint::vertical(c(0x3a3a3c), c(0x0c0c0d)));
            let (cx, cy) = (50.0, 49.0);
            cv.circle(cx, cy, 33.0, Color::WHITE);
            for i in 0..12 {
                let (s, k) = (i as f32 / 12.0 * std::f32::consts::TAU).sin_cos();
                let len = if i % 3 == 0 { 5.5 } else { 3.2 };
                cv.line(cx + s * 29.5, cy - k * 29.5, cx + s * (29.5 - len), cy - k * (29.5 - len), 1.8, c(0x3a3a3c));
            }
            let t = local_time();
            let mut hand = |a: f32, len: f32, w: f32, col: Color| {
                let (s, k) = (a * std::f32::consts::TAU).sin_cos();
                cv.line(cx - s * 4.0, cy + k * 4.0, cx + s * len, cy - k * len, w, col);
            };
            hand((t.tm_hour % 12) as f32 / 12.0 + t.tm_min as f32 / 720.0, 16.5, 3.6, c(0x1c1c1e));
            hand(t.tm_min as f32 / 60.0, 25.0, 2.8, c(0x1c1c1e));
            hand(0.59, 25.0, 1.2, c(0xff9500));
            cv.circle(cx, cy, 2.4, c(0xff9500));
            gloss(cv);
        }
        "sienna-photos" => {
            body(cv, Paint::vertical(c(0x6cc4ff), c(0xffe3c2)));
            cv.circle(66.0, 32.0, 8.0, Paint::vertical(c(0xfff3a8), c(0xffc53d)));
            cv.save();
            cv.clip_rect(Rect::new(0.0, 0.0, 100.0, 78.0));
            path(cv, "M13.5 70l19-26a3 3 0 0 1 4.8 0l24 34h-48z", Paint::vertical(c(0x7a6ff0), c(0x4b3fb5)));
            path(cv, "M40 78l19-23a3 3 0 0 1 4.6 0l26 23z", Paint::vertical(c(0xc2603c), c(0x8f3a22)));
            cv.restore();
            cv.save();
            cv.clip_rect(Rect::new(0.0, 70.0, 100.0, 30.0));
            cv.fill_path(&squircle(BODY), Paint::vertical(c(0xe58a4f), c(0xb5502d)));
            cv.restore();
            gloss(cv);
        }
        "sienna-music" => {
            body(cv, Paint::vertical(c(0xff7a93), c(0xee2348)));
            stroke(cv, "M41 65v-32l25-5.4v31.4", 5.0, Color::WHITE);
            path(cv, "M41 30l27.5-6v10.5l-27.5 6z", Color::WHITE);
            cv.circle(35.6, 65.5, 7.8, Color::WHITE);
            cv.circle(60.6, 59.5, 7.8, Color::WHITE);
            gloss(cv);
        }
        "sienna-settings" => {
            body(cv, Paint::vertical(c(0xc5c8ce), c(0x75787f)));
            if let Some(p) = gear_path(50.0, 49.0, 33.0, 26.5, 16, 0.0) {
                cv.fill_path(&p, Paint::vertical(c(0x55585e), c(0x2f3135)));
            }
            cv.circle(50.0, 49.0, 22.5, Paint::vertical(c(0xeceef2), c(0xb8bcc4)));
            if let Some(p) = gear_path(50.0, 49.0, 18.5, 14.0, 10, 6.0) {
                cv.fill_path(&p, Paint::vertical(c(0x5e6167), c(0x3a3c41)));
            }
            gloss(cv);
        }
        "sienna-store" => {
            body(cv, Paint::vertical(c(0x3fc4ff), c(0x1465f0)));
            path(cv, "M29 40h42l3.2 30a4.5 4.5 0 0 1-4.5 5h-39.4a4.5 4.5 0 0 1-4.5-5z", Paint::vertical(Color::WHITE, c(0xdbeaff)));
            stroke(cv, "M39 46.5v-12a11 11 0 0 1 22 0v12", 4.2, Color::WHITE);
            stroke(cv, "M39 47v-7 M61 47v-7", 4.2, c(0x3f97f7));
            stroke(cv, "M39.5 58a12.5 9.5 0 0 0 21 0", 3.8, c(0x1f78f3));
            gloss(cv);
        }
        "sienna-activity" => {
            body(cv, Paint::vertical(c(0xeef0f4), c(0xb9bec8)));
            cv.fill(BODY.inset(6.0), 13.0, Paint::vertical(c(0x23262c), c(0x0c0d10)));
            for i in 1..5 {
                let y = 14.5 + i as f32 * 13.8;
                cv.line(17.0, y, 83.0, y, 0.5, Color::white(0.12));
                let x = 15.5 + i as f32 * 13.8;
                cv.line(x, 16.0, x, 82.0, 0.5, Color::white(0.12));
            }
            stroke(cv, "M18 52h12l5-11l8 29l9-44l7 34l4-8h19", 3.6, Paint::vertical(c(0x7dffa0), c(0x22c55e)));
            gloss(cv);
        }
        "sienna-winapps" => {
            body(cv, Paint::vertical(c(0x39c0ff), c(0x0b5bd0)));
            cv.shadow(Rect::new(23.0, 28.0, 54.0, 42.0), 5.0, 5.0, Color::black(0.25));
            cv.fill(Rect::new(22.0, 26.0, 56.0, 44.0), 5.5, Color::WHITE);
            cv.fill(Rect::new(22.0, 26.0, 56.0, 10.5), Radii::top(5.5), c(0xd3e6ff));
            for i in 0..3 {
                cv.circle(64.0 + i as f32 * 4.6, 31.2, 1.5, c(0x2f86e8));
            }
            path(cv, "M43 43.5v18.5a1.6 1.6 0 0 0 2.4 1.4l16-9.2a1.6 1.6 0 0 0 0-2.8l-16-9.3a1.6 1.6 0 0 0-2.4 1.4z", Paint::vertical(c(0x33a9ff), c(0x0b63d8)));
            gloss(cv);
        }
        "sienna-paint" => {
            body(cv, Paint::vertical(Color::WHITE, c(0xe9ebf0)));
            for (i, k) in [0xff453a, 0xff9f0a, 0xffd60a, 0x32d74b, 0x0a84ff, 0xbf5af2].iter().enumerate() {
                let y = 26.0 + i as f32 * 7.2;
                stroke(cv, &format!("M20 {}c12-9 20 7 32 0c8-5 14-3 20 0", y + 4.0), 6.6, c(*k));
            }
            path(cv, "M83 24l4.6 4.6l-25 27l-7.6-1.4l-1-6.6z", Paint::diagonal(c(0x8a5a36), c(0x5c3a20)));
            path(cv, "M54 47.6l8.6 8c-3.4 8-10.6 11.4-19.6 9.4c5.6-3 5.6-13 11-17.4z", c(0x2c2c2e));
            gloss(cv);
        }
        "sienna-chess" => {
            body(cv, Paint::vertical(c(0xf3dcc0), c(0xc98f5e)));
            for i in 0..16 {
                if (i % 4 + i / 4) % 2 == 0 {
                    cv.rect(Rect::new(20.0 + (i % 4) as f32 * 15.0, 19.0 + (i / 4) as f32 * 15.0, 15.0, 15.0), c(0x9a5b35));
                }
            }
            path(cv, "M37 70h26v-5l-5-4c0-6 6-9 5-19c-1-9-9-14-18-14l1 5l-10 11l3 6l8-3c1 6-6 8-6 14l-4 4z", c(0xfffaf3));
            cv.circle(48.0, 38.5, 1.8, c(0x5c3a20));
            gloss(cv);
        }
        "sienna-video" => {
            body(cv, Paint::vertical(c(0x8d6bff), c(0x4a26c9)));
            path(cv, "M38 30.5v37a3 3 0 0 0 4.6 2.6l29-18.5a3 3 0 0 0 0-5.1l-29-18.6a3 3 0 0 0-4.6 2.6z", Paint::vertical(Color::WHITE, c(0xe0d6ff)));
            gloss(cv);
        }
        "sienna-browser" => {
            body(cv, Paint::vertical(Color::WHITE, c(0xe5e8ee)));
            cv.circle(50.0, 49.0, 32.0, Paint::vertical(c(0x35c4ff), c(0x1462e8)));
            for i in 0..24 {
                let (s, k) = (i as f32 / 24.0 * std::f32::consts::TAU).sin_cos();
                cv.line(50.0 + s * 29.0, 49.0 - k * 29.0, 50.0 + s * 26.0, 49.0 - k * 26.0, 1.0, Color::white(0.8));
            }
            path(cv, "M70 29l-15 25l-10-10z", c(0xff4d42));
            path(cv, "M30 69l15-25l10 10z", Color::WHITE);
            gloss(cv);
        }
        "sienna-claude" => {
            body(cv, Paint::vertical(c(0xe08a68), c(0xc4623f)));
            for i in 0..12 {
                let (s, k) = (i as f32 / 12.0 * std::f32::consts::TAU).sin_cos();
                let far = if i % 2 == 0 { 27.0 } else { 23.0 };
                cv.line(50.0 + s * 7.0, 49.0 - k * 7.0, 50.0 + s * far, 49.0 - k * far, 5.0, c(0xfff6ef));
            }
            gloss(cv);
        }
        "sienna-logo" | "sienna-about" => {
            body(cv, Paint::vertical(c(0xffb067), c(0xa5371f)));
            cv.symbol("logo", Rect::new(24.0, 23.0, 52.0, 52.0), Color::WHITE, 1.0);
            gloss(cv);
        }
        "sienna-trash" | "sienna-trash-full" => trash(cv, name.ends_with("full")),
        "folder" => folder(cv, None),
        n if n.starts_with("folder-") => folder(cv, Some(&n[7..])),
        n if n.starts_with("file-") => file(cv, &n[5..]),
        _ => generic_app(cv),
    }
}

fn generic_app(cv: &mut Canvas) {
    body(cv, Paint::vertical(c(0xfbfbfd), c(0xd9dce3)));
    cv.symbol("box", Rect::new(26.0, 25.0, 48.0, 48.0), c(0x8b93a3), 0.8);
    gloss(cv);
}

fn trash(cv: &mut Canvas, full: bool) {
    cv.shadow(Rect::new(27.0, 26.0, 46.0, 62.0), 8.0, 7.0, Color::black(0.3));
    if full {
        for (x, y, r, k) in [(38.0, 22.0, 9.0, 0xffffff), (52.0, 18.0, 10.5, 0xf1f3f6), (64.0, 23.0, 8.0, 0xffffff)] {
            path(
                cv,
                &format!(
                    "M{} {}l{} {}l{} {}l{} {}l{} {}l{} {}z",
                    x - r, y, r * 0.6, -r * 0.8, r * 0.9, r * 0.1, r * 0.5, r * 0.8, -r * 0.5, r * 0.9, -r * 1.1, 0.0
                ),
                Paint::diagonal(c(k), c(0xc9ced6)),
            );
        }
    }
    let glass = Paint::Linear {
        from: (0.0, 0.0),
        to: (1.0, 0.0),
        stops: vec![
            (0.0, Color::rgba(0.80, 0.83, 0.87, 0.92)),
            (0.25, Color::rgba(0.97, 0.98, 0.99, 0.92)),
            (0.7, Color::rgba(0.88, 0.90, 0.93, 0.92)),
            (1.0, Color::rgba(0.70, 0.74, 0.79, 0.92)),
        ],
    };
    path(cv, "M23 25h54l-5.4 58a6 6 0 0 1-6 5.4h-31.2a6 6 0 0 1-6-5.4z", glass);
    for i in 0..6 {
        let x = 32.5 + i as f32 * 7.0;
        let d = (x - 50.0) * 0.13;
        cv.line(x, 34.0, x - d, 80.0, 1.7, Color::rgba(0.45, 0.50, 0.57, 0.55));
    }
    cv.fill(Rect::new(20.0, 20.5, 60.0, 7.5), 3.7, Paint::vertical(c(0xffffff), c(0xc3c9d2)));
    cv.stroke(Rect::new(20.0, 20.5, 60.0, 7.5), 3.7, 0.6, Color::black(0.12));
}

fn folder(cv: &mut Canvas, emblem: Option<&str>) {
    cv.shadow(Rect::new(9.0, 26.0, 82.0, 56.0), 6.0, 5.0, Color::black(0.24));
    path(cv, "M7 27a6 6 0 0 1 6-6h21.5a6 6 0 0 1 4.3 1.8l4.6 4.7h43.6a6 6 0 0 1 6 6v40h-86z", Paint::vertical(c(0x51aef2), c(0x3c97de)));
    cv.fill(Rect::new(7.0, 33.0, 86.0, 49.0), 6.0, Paint::vertical(c(0x8fd3fb), c(0x57b0ef)));
    cv.fill(Rect::new(7.0, 33.0, 86.0, 1.2), 0.6, Color::white(0.55));
    if let Some(e) = emblem {
        cv.symbol(e, Rect::new(34.0, 41.0, 32.0, 32.0), c(0x2f86cf), 1.25);
    }
}

/// A sheet of paper with a coloured tag saying what's in it.
fn file(cv: &mut Canvas, kind: &str) {
    let sheet = "M22 12a5 5 0 0 1 5-5h32l20 20v61a5 5 0 0 1-5 5h-47a5 5 0 0 1-5-5z";
    cv.shadow(Rect::new(23.0, 9.0, 55.0, 83.0), 5.0, 5.0, Color::black(0.26));
    path(cv, sheet, Paint::vertical(Color::WHITE, c(0xf1f2f5)));
    path(cv, "M59 7l20 20h-15a5 5 0 0 1-5-5z", Paint::diagonal(c(0xe3e6eb), c(0xc4c9d2)));
    stroke(cv, sheet, 0.6, Color::black(0.12));
    let (col, sym): (u32, &str) = match kind {
        "text" => (0x8e8e93, "doc-text"),
        "code" => (0x5e5ce6, "terminal"),
        "image" => (0x34a853, "photo"),
        "audio" => (0xff2d55, "note"),
        "video" => (0xaf52de, "film"),
        "pdf" => (0xff3b30, "doc-text"),
        "archive" => (0xb5822e, "box"),
        "exe" => (0x0a84ff, "window"),
        "package" => (0x30b0c7, "box"),
        "font" => (0x636366, "doc"),
        _ => (0xaeb4bf, "doc"),
    };
    if matches!(kind, "text" | "code") {
        for i in 0..6 {
            let w: f32 = [30.0, 41.0, 36.0, 41.0, 25.0, 34.0][i];
            let col = if kind == "code" { [0x5e5ce6, 0x30b0c7, 0xff9f0a, 0x34a853, 0xff375f, 0x5e5ce6][i] } else { 0xb9bec8 };
            let x = if kind == "code" && (1..5).contains(&i) { 36.0 } else { 30.0 };
            cv.fill(Rect::new(x, 36.0 + i as f32 * 8.0, w.min(72.0 - x), 3.2), 1.6, c(col).alpha(0.75));
        }
        return;
    }
    let k = c(col);
    cv.fill(Rect::new(31.0, 37.0, 38.0, 38.0), 9.0, Paint::vertical(k.mix(Color::WHITE, 0.2), k));
    cv.symbol(sym, Rect::new(37.0, 43.0, 26.0, 26.0), Color::WHITE, 1.15);
}

/// Icon name for a file, going by its name.
pub fn for_file(path: &Path, is_dir: bool) -> String {
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    if is_dir {
        let home = std::env::var("HOME").unwrap_or_default();
        let top = path.parent().is_some_and(|p| p == Path::new(&home));
        return match (top, name.as_str()) {
            (true, "Desktop") => "folder-desktop",
            (true, "Documents") => "folder-doc",
            (true, "Downloads") => "folder-download",
            (true, "Pictures") => "folder-photo",
            (true, "Music") => "folder-note",
            (true, "Videos") => "folder-film",
            (true, "Applications") => "folder-apps",
            _ => "folder",
        }
        .into();
    }
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "txt" | "md" | "log" | "rtf" | "csv" | "odt" | "doc" | "docx" => "file-text",
        "rs" | "c" | "h" | "cpp" | "py" | "js" | "ts" | "json" | "toml" | "yaml" | "yml" | "html" | "css" | "sh" | "xml" | "lua" | "go"
        | "java" | "conf" | "ini" => "file-code",
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "ico" | "tiff" | "avif" => "file-image",
        "mp3" | "wav" | "flac" | "ogg" | "m4a" | "opus" | "aac" => "file-audio",
        "mp4" | "mkv" | "webm" | "mov" | "avi" | "m4v" => "file-video",
        "pdf" => "file-pdf",
        "zip" | "tar" | "gz" | "xz" | "zst" | "7z" | "rar" | "bz2" | "iso" => "file-archive",
        "exe" | "msi" | "bat" | "cmd" | "lnk" => "file-exe",
        "deb" | "rpm" | "appimage" | "flatpak" | "flatpakref" => "file-package",
        "ttf" | "otf" | "woff" | "woff2" => "file-font",
        _ => "file-plain",
    }
    .into()
}
