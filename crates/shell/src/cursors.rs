//! Mouse pointers, drawn in code.

use crate::render::Layer;
use sienna_kit::{symbols::parse_path, Canvas, Color};
use smithay::input::pointer::CursorIcon as C;

const SIDE: f32 = 32.0;

fn outlined(cv: &mut Canvas, d: &str, w: f32) {
    if let Some(p) = parse_path(d) {
        cv.stroke_path(&p, w, Color::WHITE);
        cv.fill_path(&p, Color::WHITE);
        cv.fill_path(&p, Color::hex(0x101012));
    }
}
fn lines(cv: &mut Canvas, d: &str, w: f32) {
    if let Some(p) = parse_path(d) {
        cv.stroke_path(&p, w + 2.2, Color::WHITE);
        cv.stroke_path(&p, w, Color::hex(0x101012));
    }
}

/// The picture for a pointer shape, and its hot spot.
pub fn draw(i: C, scale: f64) -> (Layer, (f32, f32)) {
    let mut l = Layer::default();
    let mut hot = (16.0, 16.0);
    l.paint(SIDE, SIDE, scale, |cv| match i {
        C::Text | C::VerticalText => lines(cv, "M12.5 8c2 0 3.5.6 3.5 2v12c0 1.4-1.5 2-3.5 2 M19.5 8c-2 0-3.5.6-3.5 2v12c0 1.4 1.5 2 3.5 2 M14 16h4", 1.3),
        C::Pointer => {
            hot = (12.5, 6.0);
            outlined(
                cv,
                "M11 7.4a1.6 1.6 0 0 1 3.2 0v6.4a1.4 1.4 0 0 1 2.7-.2a1.4 1.4 0 0 1 2.7.5a1.4 1.4 0 0 1 2.6.8v4.6c0 3.6-2 5.7-5.4 5.7c-3 0-4.4-1.2-5.6-3.4l-2.9-5c-.8-1.5 1-2.7 2.1-1.5l.6.8z",
                1.8,
            );
        }
        C::Crosshair => lines(cv, "M16 7v18 M7 16h18", 1.1),
        C::Move | C::AllScroll => lines(cv, "M16 6v20 M6 16h20 M13 9l3-3l3 3 M13 23l3 3l3-3 M9 13l-3 3l3 3 M23 13l3 3l-3 3", 1.5),
        C::EwResize | C::ColResize | C::EResize | C::WResize => lines(cv, "M6 16h20 M10 12l-4 4l4 4 M22 12l4 4l-4 4", 1.7),
        C::NsResize | C::RowResize | C::NResize | C::SResize => lines(cv, "M16 6v20 M12 10l4-4l4 4 M12 22l4 4l4-4", 1.7),
        C::NwseResize | C::NwResize | C::SeResize => lines(cv, "M9 9l14 14 M9 14.5v-5.5h5.5 M23 17.5v5.5h-5.5", 1.7),
        C::NeswResize | C::NeResize | C::SwResize => lines(cv, "M23 9l-14 14 M17.5 9h5.5v5.5 M9 17.5v5.5h5.5", 1.7),
        C::NotAllowed | C::NoDrop => {
            cv.circle(16.0, 16.0, 9.6, Color::WHITE);
            cv.circle(16.0, 16.0, 8.4, Color::hex(0xe5343a));
            cv.circle(16.0, 16.0, 5.8, Color::WHITE);
            cv.line(11.8, 11.8, 20.2, 20.2, 2.8, Color::hex(0xe5343a));
        }
        C::Wait | C::Progress => {
            let cols = [0xff5f57, 0xff9f0a, 0xffd60a, 0x34c759, 0x0a84ff, 0xbf5af2];
            for (n, k) in cols.iter().enumerate() {
                let a = n as f32 / 6.0 * std::f32::consts::TAU;
                let (s, c) = a.sin_cos();
                cv.circle(16.0 + s * 5.0, 16.0 - c * 5.0, 3.4, Color::hex(*k));
            }
            cv.stroke(sienna_kit::Rect::new(7.4, 7.4, 17.2, 17.2), 8.6, 1.0, Color::white(0.8));
        }
        C::Grab | C::Grabbing => outlined(cv, "M9 15.6c-1-1.6 1-2.8 2-1.4l.6.9v-3.4a1.35 1.35 0 0 1 2.7 0a1.35 1.35 0 0 1 2.7-.3a1.35 1.35 0 0 1 2.7.3a1.35 1.35 0 0 1 2.6.6v6.2c0 3.4-2 5.3-5.2 5.3c-2.8 0-4.2-1-5.4-3.2z", 1.8),
        _ => {
            hot = (8.0, 5.6);
            cv.save();
            cv.translate(0.6, 1.2);
            if let Some(p) = parse_path("M8 6v16.6l4-3.8l2.5 5.8l2.9-1.2l-2.5-5.7h5.6z") {
                cv.stroke_path(&p, 2.2, Color::black(0.16));
            }
            cv.restore();
            outlined(cv, "M8 6v16.6l4-3.8l2.5 5.8l2.9-1.2l-2.5-5.7h5.6z", 2.0);
            if i == C::Copy {
                cv.circle(23.5, 23.0, 6.6, Color::WHITE);
                cv.circle(23.5, 23.0, 5.6, Color::hex(0x28b440));
                cv.line(23.5, 19.8, 23.5, 26.2, 1.8, Color::WHITE);
                cv.line(20.3, 23.0, 26.7, 23.0, 1.8, Color::WHITE);
            }
        }
    });
    (l, hot)
}
