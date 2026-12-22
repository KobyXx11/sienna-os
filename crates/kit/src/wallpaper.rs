//! Desktop pictures, generated in code so they're sharp at any size.

use crate::gfx::{Color, Image};

pub struct Preset {
    pub id: &'static str,
    pub name: &'static str,
}

pub const PRESETS: &[Preset] = &[
    Preset { id: "dunes", name: "Sienna Dunes" },
    Preset { id: "winter", name: "Winter Evening" },
    Preset { id: "waves", name: "Big Waves" },
    Preset { id: "ocean", name: "Deep Ocean" },
    Preset { id: "meadow", name: "Meadow" },
    Preset { id: "rose", name: "Rosewater" },
    Preset { id: "aurora", name: "Aurora" },
    Preset { id: "graphite", name: "Graphite" },
];

/// Renders a preset, or loads and crops a picture when `id` is a path.
pub fn render(id: &str, w: usize, h: usize, dark: bool) -> Image {
    if id.starts_with('/') {
        if let Some(i) = Image::load(std::path::Path::new(id)) {
            return i.cover(w, h);
        }
    }
    match id {
        "waves" => ribbons(w, h, if dark { &WAVES_DARK } else { &WAVES }, 2.1),
        "ocean" => ribbons(w, h, if dark { &OCEAN_DARK } else { &OCEAN }, 5.3),
        "meadow" => ribbons(w, h, if dark { &MEADOW_DARK } else { &MEADOW }, 8.4),
        "rose" => ribbons(w, h, if dark { &ROSE_DARK } else { &ROSE }, 3.7),
        "aurora" => aurora(w, h, dark),
        "winter" => winter(w, h, dark),
        "graphite" => ribbons(w, h, if dark { &GRAPHITE_DARK } else { &GRAPHITE }, 1.2),
        _ => dunes(w, h, dark),
    }
}

/// Runs a per-pixel function over the picture on all processor cores.
fn shade(w: usize, h: usize, f: impl Fn(usize, usize) -> [f32; 3] + Sync) -> Image {
    let mut img = Image::new(w, h);
    let n = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2);
    let rows = h.div_ceil(n);
    std::thread::scope(|s| {
        for (t, part) in img.px.chunks_mut(rows * w).enumerate() {
            let f = &f;
            s.spawn(move || {
                for (i, p) in part.iter_mut().enumerate() {
                    let (x, y) = (i % w, t * rows + i / w);
                    let c = f(x, y);
                    // A little noise hides colour banding in smooth gradients.
                    let g = (hash(x as u32, y as u32) - 0.5) * 1.6;
                    let q = |v: f32| (v * 255.0 + g).round().clamp(0.0, 255.0) as u32;
                    *p = q(c[2]) | q(c[1]) << 8 | q(c[0]) << 16 | 0xff00_0000;
                }
            });
        }
    });
    img
}

fn hash(x: u32, y: u32) -> f32 {
    let mut h = x.wrapping_mul(0x9E37_79B1) ^ y.wrapping_mul(0x85EB_CA77);
    h ^= h >> 15;
    h = h.wrapping_mul(0xC2B2_AE3D);
    h ^= h >> 13;
    (h & 0xffff) as f32 / 65535.0
}

fn hx(v: u32) -> [f32; 3] {
    let c = Color::hex(v);
    [c.r, c.g, c.b]
}
fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}
fn smooth(a: f32, b: f32, v: f32) -> f32 {
    let t = ((v - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

struct Dune {
    base: f32,
    amp: f32,
    freq: f32,
    phase: f32,
    lit: u32,
    shade: u32,
    deep: u32,
}

/// Sand dunes at sunset (or by moonlight, for dark mode).
fn dunes(w: usize, h: usize, dark: bool) -> Image {
    let d = |base, amp, freq, phase, lit, shade, deep| Dune { base, amp, freq, phase, lit, shade, deep };
    let (sky, sun, glow, layers): ([u32; 4], (f32, f32), u32, Vec<Dune>) = if dark {
        (
            [0x0b1030, 0x1f1b4d, 0x4a2a66, 0xa04a63],
            (0.70, 0.40),
            0xffc9a8,
            vec![
                d(0.50, 0.030, 5.2, 0.6, 0x8d4a66, 0x5c3159, 0x45264c),
                d(0.575, 0.045, 3.9, 2.4, 0x853f51, 0x4b274a, 0x371f3e),
                d(0.665, 0.060, 2.9, 4.4, 0x74323b, 0x3a1d38, 0x2a172e),
                d(0.775, 0.070, 2.3, 0.9, 0x5e2529, 0x2a1527, 0x1d0f1d),
                d(0.90, 0.075, 1.8, 3.5, 0x431a1c, 0x1c0d17, 0x120810),
            ],
        )
    } else {
        (
            [0x4f7fc4, 0x9fb4dc, 0xf3c5b0, 0xffd9a3],
            (0.70, 0.37),
            0xfff1cf,
            vec![
                d(0.50, 0.030, 5.2, 0.6, 0xf7c49a, 0xe19d7e, 0xd98f74),
                d(0.575, 0.045, 3.9, 2.4, 0xf4ad78, 0xcf7a58, 0xc46c4d),
                d(0.665, 0.060, 2.9, 4.4, 0xec935a, 0xb85a3c, 0xa84c33),
                d(0.775, 0.070, 2.3, 0.9, 0xdd7a42, 0x9c4229, 0x873522),
                d(0.90, 0.075, 1.8, 3.5, 0xc8602f, 0x7d2f1d, 0x632216),
            ],
        )
    };
    let aspect = w as f32 / h as f32;
    // The height of each ridge only depends on x, so work it out once.
    let ridge: Vec<Vec<f32>> = layers
        .iter()
        .map(|l| {
            (0..w)
                .map(|x| {
                    let u = x as f32 / h as f32;
                    l.base
                        + l.amp * (u * l.freq + l.phase).sin()
                        + l.amp * 0.42 * (u * l.freq * 2.13 + l.phase * 1.7).sin()
                        + l.amp * 0.12 * (u * l.freq * 4.7 + l.phase * 2.9).sin()
                })
                .collect()
        })
        .collect();
    let sky = sky.map(hx);
    let glow = hx(glow);
    let sun = (sun.0 * aspect, sun.1);
    shade(w, h, move |px, py| {
        let (u, v) = (px as f32 / h as f32, py as f32 / h as f32);
        let mut c = if v < 0.26 {
            mix(sky[0], sky[1], smooth(0.0, 0.26, v))
        } else if v < 0.42 {
            mix(sky[1], sky[2], smooth(0.26, 0.42, v))
        } else {
            mix(sky[2], sky[3], smooth(0.42, 0.54, v))
        };
        let r = ((u - sun.0).powi(2) + (v - sun.1).powi(2)).sqrt();
        c = mix(c, glow, (-r * r * 14.0).exp() * if dark { 0.34 } else { 0.62 });
        c = mix(c, glow, smooth(0.0555, 0.0535, r) * if dark { 0.88 } else { 0.96 });
        for (i, l) in layers.iter().enumerate() {
            let top = ridge[i][px];
            let cov = ((v - top) * h as f32 + 0.5).clamp(0.0, 1.0);
            if cov <= 0.0 {
                continue;
            }
            let depth = v - top;
            // Each dune has a sunlit face and a shaded face, split by a crest
            // line that leans as it comes towards the viewer.
            let phase = u * l.freq * 1.05 + l.phase + 0.9 - depth * (9.0 - i as f32);
            let s = phase.sin() + 0.18 * (phase * 2.3 + 1.0).sin();
            let lit = smooth(-0.10, 0.16, s);
            let fall = smooth(0.0, 0.34, depth);
            let light = mix(hx(l.lit), hx(l.shade), fall * 0.62);
            let dim = mix(hx(l.shade), hx(l.deep), fall);
            let mut k = mix(dim, light, lit);
            // Wind ripples and a thin bright rim along the ridge.
            let rip = ((u * 95.0 + (v * 150.0 + (u * 13.0).sin() * 1.6)).sin() * 0.5 + 0.5) * 0.018 * lit;
            k = [k[0] + rip, k[1] + rip * 0.8, k[2] + rip * 0.6];
            k = mix(k, glow, (-depth * 190.0).exp() * 0.42 * (0.35 + 0.65 * lit));
            c = mix(c, k, cov);
        }
        c
    })
}

/// Snowy hills with fir trees, at the end of the day or by moonlight.
fn winter(w: usize, h: usize, dark: bool) -> Image {
    // Each hill: height, how wavy, how wide the waves are, where they start,
    // its colour in the light and in the shade, and its trees per screen height.
    type Hill = (f32, f32, f32, f32, u32, u32, f32);
    let (sky, glow, fir, hills): ([u32; 4], u32, u32, [Hill; 5]) = if dark {
        (
            [0x060b20, 0x101a3e, 0x26335f, 0x4a5687],
            0xe9eeff,
            0x0d1a30,
            [(0.52, 0.030, 5.0, 1.6, 0x6478aa, 0x3c4c7a, 0.0), (0.60, 0.040, 3.8, 0.4, 0x5a6fa4, 0x33436f, 46.0), (0.69, 0.055, 2.9, 2.4, 0x506599, 0x2a3963, 26.0), (0.80, 0.060, 2.2, 3.9, 0x465a8d, 0x222f55, 13.0), (0.93, 0.055, 1.8, 1.5, 0x3a4d7e, 0x1a2546, 0.0)],
        )
    } else {
        (
            [0x6f97cf, 0xaec5e6, 0xf2cfd2, 0xffdfc0],
            0xfff4dc,
            0x2f4f5c,
            [(0.52, 0.030, 5.0, 1.6, 0xeee6ee, 0xb9c4e0, 0.0), (0.60, 0.040, 3.8, 0.4, 0xf4ecf0, 0xb0c0e0, 46.0), (0.69, 0.055, 2.9, 2.4, 0xf8f2f4, 0xa8bbdf, 26.0), (0.80, 0.060, 2.2, 3.9, 0xfcf8f8, 0x9fb5dc, 13.0), (0.93, 0.055, 1.8, 1.5, 0xffffff, 0x95add8, 0.0)],
        )
    };
    let top = |l: &Hill, u: f32| l.0 + l.1 * (u * l.2 + l.3).sin() + l.1 * 0.4 * (u * l.2 * 2.2 + l.3 * 1.7).sin();
    let sky = sky.map(hx);
    let (glow, fir) = (hx(glow), hx(fir));
    let sun = (0.30 * w as f32 / h as f32, 0.36);
    shade(w, h, move |px, py| {
        let (u, v) = (px as f32 / h as f32, py as f32 / h as f32);
        let mut c = if v < 0.28 { mix(sky[0], sky[1], smooth(0.0, 0.28, v)) } else if v < 0.44 { mix(sky[1], sky[2], smooth(0.28, 0.44, v)) } else { mix(sky[2], sky[3], smooth(0.44, 0.58, v)) };
        if dark && v < 0.5 {
            let star = hash(px as u32 / 2 + 311, py as u32 / 2 + 19);
            if star > 0.9988 {
                c = mix(c, [1.0; 3], (star - 0.9988) * 600.0 * (1.0 - v * 2.0));
            }
        }
        let r = ((u - sun.0).powi(2) + (v - sun.1).powi(2)).sqrt();
        c = mix(c, glow, (-r * r * 16.0).exp() * if dark { 0.30 } else { 0.55 });
        c = mix(c, glow, smooth(0.0455, 0.0435, r) * 0.94);
        for (i, l) in hills.iter().enumerate() {
            // Fir trees stand on the ridge, one in most cells of a row.
            if l.6 > 0.0 {
                let cell = (u * l.6).floor();
                for n in [cell - 1.0, cell, cell + 1.0] {
                    let (a, b) = (hash((n + 900.0) as u32, i as u32 * 7 + 1), hash((n + 900.0) as u32, i as u32 * 7 + 2));
                    if a < 0.30 {
                        continue;
                    }
                    let at = (n + 0.2 + b * 0.6) / l.6;
                    let (tall, foot) = ((1.1 + a * 1.5) / l.6, top(l, at) + 0.004);
                    let k = (v - (foot - tall)) / tall;
                    if (0.0..1.0).contains(&k) {
                        // Branches in steps, each wider than the one above.
                        let step = (k * 5.0).fract();
                        let half = tall * 0.30 * (k * 0.62 + step * 0.20 + 0.03);
                        let cov = ((half - (u - at).abs()) * h as f32 + 0.5).clamp(0.0, 1.0);
                        let far = 0.42 - i as f32 * 0.12;
                        let snow = smooth(0.45, 0.05, step) * 0.55 * if u < at { 1.0 } else { 0.55 };
                        let tree = mix(mix(fir, sky[2], far.max(0.0)), hx(l.4), snow);
                        c = mix(c, tree, cov);
                    }
                }
            }
            let ridge = top(l, u);
            let cov = ((v - ridge) * h as f32 + 0.5).clamp(0.0, 1.0);
            if cov > 0.0 {
                let d = v - ridge;
                // Light from the low sun lies on the side that faces it.
                let slope = (top(l, u + 0.004) - top(l, u - 0.004)) / 0.008;
                let side = 1.0 - 2.0 * smooth(-0.5, 0.5, u - sun.0);
                let lit = smooth(-0.35, 0.35, slope * side) * 0.75 + 0.15;
                let mut k = mix(hx(l.5), hx(l.4), lit * (1.0 - smooth(0.0, 0.42, d) * 0.55));
                k = mix(k, glow, (-d * 150.0).exp() * 0.35);
                c = mix(c, k, cov);
            }
        }
        // Falling snow, near and far.
        for (n, (cell, size)) in [(0.045f32, 0.0010f32), (0.085, 0.0017), (0.16, 0.0030)].into_iter().enumerate() {
            let (x, y) = ((u / cell).floor(), (v / cell).floor());
            let r = |k: u32| hash(x as u32 * 31 + k + n as u32 * 911, y as u32 * 17 + k * 5);
            let (fx, fy) = ((x + 0.15 + r(1) * 0.7) * cell, (y + 0.15 + r(2) * 0.7) * cell);
            let d = ((u - fx).powi(2) + (v - fy).powi(2)).sqrt();
            let size = size * (0.6 + r(3) * 0.8);
            c = mix(c, [1.0; 3], smooth(size * 1.5, size * 0.5, d) * if dark { 0.55 } else { 0.85 });
        }
        c
    })
}

struct Ribbons {
    back: [u32; 2],
    bands: [(u32, u32); 6],
}

static WAVES: Ribbons = Ribbons {
    back: [0xbfe3ff, 0x6fb6ff],
    bands: [(0x4a8dff, 0x2448d8), (0x8f6bff, 0x4a2fd0), (0xff6fa8, 0xc42a86), (0xff8a5c, 0xe43d5a), (0xffc15a, 0xf77f3a), (0x3f2fb0, 0x1a1466)],
};
static WAVES_DARK: Ribbons = Ribbons {
    back: [0x0c1440, 0x1a2a78],
    bands: [(0x1e3fae, 0x0d1c63), (0x4b2fb0, 0x24146c), (0x9c2f7c, 0x4e1452), (0xb0403f, 0x611c36), (0xb8692e, 0x6b2a22), (0x1a1452, 0x0a0828)],
};
static OCEAN: Ribbons = Ribbons {
    back: [0xe6fbff, 0x9fe8f5],
    bands: [(0x7fdcf0, 0x3fb4dc), (0x46b8e8, 0x1c86cc), (0x2a93dc, 0x1064b4), (0x1b74c4, 0x0b4a98), (0x1358a4, 0x083678), (0x0c3f80, 0x052552)],
};
static OCEAN_DARK: Ribbons = Ribbons {
    back: [0x05203a, 0x0a3c5c],
    bands: [(0x0f5876, 0x08364f), (0x0c4a70, 0x062c48), (0x0a3c62, 0x05233c), (0x083052, 0x041b30), (0x062542, 0x031425), (0x041a30, 0x020d1a)],
};
static MEADOW: Ribbons = Ribbons {
    back: [0xeaf8d8, 0xc6ecc0],
    bands: [(0xb4e494, 0x7cc86c), (0x8bd070, 0x4cae58), (0x5cbc60, 0x2a924c), (0x3aa458, 0x187848), (0x248c50, 0x0e6040), (0x167046, 0x084632)],
};
static MEADOW_DARK: Ribbons = Ribbons {
    back: [0x0a261c, 0x12402c],
    bands: [(0x1c5a38, 0x103824), (0x174e32, 0x0c301f), (0x12422b, 0x09281a), (0x0e3624, 0x072015), (0x0b2b1d, 0x051910), (0x082016, 0x03110b)],
};
static ROSE: Ribbons = Ribbons {
    back: [0xfff1f0, 0xffd9dc],
    bands: [(0xffc6cc, 0xf99fb0), (0xffaeb8, 0xf07f9c), (0xf890a8, 0xdc5c88), (0xe87498, 0xc04478), (0xcc5a88, 0x9c3268), (0xa84478, 0x742454)],
};
static ROSE_DARK: Ribbons = Ribbons {
    back: [0x2c1024, 0x4a1a38],
    bands: [(0x6e2a4c, 0x421830), (0x60243f, 0x391428), (0x521e36, 0x301020), (0x43182c, 0x270c1a), (0x361324, 0x1f0914), (0x280e1b, 0x16060e)],
};
static GRAPHITE: Ribbons = Ribbons {
    back: [0xf4f5f7, 0xdcdfe4],
    bands: [(0xd2d6dc, 0xb4bac3), (0xbec3cb, 0x9aa1ac), (0xa4abb5, 0x7f8794), (0x8a92a0, 0x656e7c), (0x707887, 0x4d5563), (0x565e6c, 0x383f4b)],
};
static GRAPHITE_DARK: Ribbons = Ribbons {
    back: [0x26282d, 0x33363d],
    bands: [(0x3a3d45, 0x282a30), (0x33363d, 0x222429), (0x2c2f35, 0x1c1e22), (0x26282d, 0x17191c), (0x202226, 0x121316), (0x1a1c1f, 0x0d0e10)],
};

/// Broad overlapping sheets of colour with soft shadows between them.
fn ribbons(w: usize, h: usize, p: &'static Ribbons, seed: f32) -> Image {
    let edges: Vec<Vec<f32>> = (0..6)
        .map(|i| {
            let k = i as f32;
            (0..w)
                .map(|x| {
                    let u = x as f32 / w as f32;
                    let base = 0.20 + k * 0.135;
                    base + (0.20 - k * 0.012) * (u * (2.3 + 0.35 * k) + seed + k * 1.37).sin()
                        + 0.065 * (u * (5.1 + 0.6 * k) + seed * 2.0 + k * 2.1).sin()
                        - 0.10 * (u - 0.5)
                })
                .collect()
        })
        .collect();
    let slopes: Vec<Vec<f32>> = edges
        .iter()
        .map(|e| {
            (0..w)
                .map(|x| {
                    let (a, b) = (e[x.saturating_sub(2)], e[(x + 2).min(w - 1)]);
                    ((b - a) * h as f32 / 4.0).clamp(-2.0, 2.0)
                })
                .collect()
        })
        .collect();
    shade(w, h, move |px, py| {
        let (u, v) = (px as f32 / w as f32, py as f32 / h as f32);
        let mut c = mix(hx(p.back[0]), hx(p.back[1]), smooth(0.0, 0.6, v));
        for i in 0..6 {
            let e = edges[i][px];
            let norm = (1.0 + slopes[i][px].powi(2)).sqrt();
            let d = (v - e) / norm;
            // Shadow the sheet casts on whatever is behind it.
            if d < 0.0 {
                c = mix(c, [0.0, 0.0, 0.05], (d * 26.0).exp() * 0.20);
            }
            let cov = (d * h as f32 + 0.5).clamp(0.0, 1.0);
            if cov > 0.0 {
                let (a, b) = p.bands[i];
                let sheen = 0.5 + 0.5 * (u * 3.0 + i as f32 * 1.9 + v * 2.2 + seed).sin();
                let mut k = mix(hx(a), hx(b), smooth(0.0, 0.40, d));
                k = mix(k, hx(a), 0.35 * sheen);
                k = mix(k, [1.0, 1.0, 1.0], (-d * 240.0).exp() * 0.30);
                c = mix(c, k, cov);
            }
        }
        c
    })
}

fn aurora(w: usize, h: usize, dark: bool) -> Image {
    let k = if dark { 0.75 } else { 1.0 };
    shade(w, h, move |px, py| {
        let (u, v) = (px as f32 / w as f32, py as f32 / h as f32);
        let mut c = mix(hx(0x050b1e), hx(0x0c2a3c), smooth(0.0, 0.9, v));
        let star = hash(px as u32 / 2 + 911, py as u32 / 2 + 77);
        if star > 0.9986 && v < 0.75 {
            c = mix(c, [1.0, 1.0, 1.0], (star - 0.9986) * 500.0 * (1.0 - v));
        }
        for i in 0..4 {
            let f = i as f32;
            let sway = 0.10 * (u * 5.0 + f * 1.8).sin() + 0.05 * (u * 11.0 + f * 3.1).sin() + 0.02 * (u * 27.0 + f).sin();
            let foot = 0.62 - f * 0.085 + sway;
            let up = foot - v;
            if up > -0.05 {
                let rays = 0.62 + 0.38 * (u * 70.0 + (u * 17.0 + f).sin() * 4.0).sin() * (u * 31.0 + f * 2.0).sin();
                let body = smooth(-0.045, 0.02, up) * (-up.max(0.0) * (5.2 - f * 0.6)).exp();
                let col = mix(hx([0x2dffa0, 0x34f0c0, 0x4aa8ff, 0xb060ff][i]), hx([0x3a7bff, 0x8a5cff, 0xc04cff, 0xff4ca8][i]), smooth(0.0, 0.42, up));
                let a = body * rays * (0.42 - f * 0.06) * k;
                c = [c[0] + col[0] * a, c[1] + col[1] * a, c[2] + col[2] * a];
            }
        }
        // Hills at the bottom, so the light has something to stand on.
        for i in 0..3 {
            let f = i as f32;
            let top = 0.80 + f * 0.065 + 0.030 * (u * (7.0 - f) + f * 2.2).sin() + 0.012 * (u * 19.0 + f * 5.0).sin();
            let cov = ((v - top) * h as f32 + 0.5).clamp(0.0, 1.0);
            c = mix(c, mix(hx(0x0b2633), hx(0x02070c), (f + 1.0) / 3.0), cov);
        }
        c.map(|v| v.min(1.0))
    })
}
