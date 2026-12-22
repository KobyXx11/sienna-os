//! Puts several pictures on one sheet: montage OUT COLS CELL_WIDTH IN...
use sienna_kit::*;
use std::path::Path;
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let (cols, w): (usize, usize) = (a[1].parse().unwrap(), a[2].parse().unwrap());
    let v: Vec<Image> = a[3..].iter().map(|p| Image::load(Path::new(p)).unwrap_or_else(|| Image::new(16, 10))).collect();
    let h = v.iter().map(|i| w * i.h / i.w).max().unwrap_or(1);
    let mut out = Image::new(cols * (w + 6), v.len().div_ceil(cols) * (h + 6));
    let mut cv = Canvas::on_image(&mut out, 1.0);
    for (k, i) in v.iter().enumerate() {
        let hh = w * i.h / i.w;
        cv.image(&i.resized(w, hh), Rect::new((k % cols * (w + 6)) as f32, (k / cols * (h + 6)) as f32, w as f32, hh as f32), 0.0, 1.0);
    }
    out.save_png(Path::new(&a[0])).unwrap();
}
