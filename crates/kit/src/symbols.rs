//! Line symbols for toolbars, menus and sidebars, drawn from path data on a
//! 24-unit grid.

use crate::gfx::{Canvas, Color, Rect};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use tiny_skia::{Path, PathBuilder};

/// Path data. A leading '*' means the shape is filled instead of stroked.
fn data(name: &str) -> &'static str {
    match name {
        "search" => "M10.5 4a6.5 6.5 0 1 0 0 13a6.5 6.5 0 1 0 0-13 M15.4 15.4l5 5",
        "chevron-left" => "M14.5 5l-7 7l7 7",
        "chevron-right" => "M9.5 5l7 7l-7 7",
        "chevron-down" => "M5 9l7 7l7-7",
        "chevron-up" => "M5 15.5l7-7l7 7",
        "updown" => "M8 9.5l4-4l4 4 M8 14.5l4 4l4-4",
        "plus" => "M12 5v14 M5 12h14",
        "minus" => "M5 12h14",
        "xmark" => "M6 6l12 12 M18 6l-12 12",
        "check" => "M5 12.8l4.6 4.6l9.4-10.6",
        "folder" => "M3 7a2 2 0 0 1 2-2h4l2.4 2.4h7.6a2 2 0 0 1 2 2v7.6a2 2 0 0 1-2 2h-14a2 2 0 0 1-2-2z",
        "folder-plus" => "M3 7a2 2 0 0 1 2-2h4l2.4 2.4h7.6a2 2 0 0 1 2 2v7.6a2 2 0 0 1-2 2h-14a2 2 0 0 1-2-2z M12 10.4v5.4 M9.3 13.1h5.4",
        "doc" => "M7 3h7l5 5v11a2 2 0 0 1-2 2h-10a2 2 0 0 1-2-2v-14a2 2 0 0 1 2-2z M14 3v5h5",
        "doc-text" => "M7 3h7l5 5v11a2 2 0 0 1-2 2h-10a2 2 0 0 1-2-2v-14a2 2 0 0 1 2-2z M14 3v5h5 M8.5 13h7 M8.5 16.5h7",
        "house" => "M3.5 11.5l8.5-7.5l8.5 7.5 M6 9.8v9.2a1 1 0 0 0 1 1h10a1 1 0 0 0 1-1v-9.2 M10 20v-5.5h4v5.5",
        "desktop" => "M4 4h16a1.5 1.5 0 0 1 1.5 1.5v9.5a1.5 1.5 0 0 1-1.5 1.5h-16a1.5 1.5 0 0 1-1.5-1.5v-9.5a1.5 1.5 0 0 1 1.5-1.5z M8.5 20.5h7 M12 16.5v4",
        "dock" => "M4 4.5h16a1.5 1.5 0 0 1 1.5 1.5v12a1.5 1.5 0 0 1-1.5 1.5h-16a1.5 1.5 0 0 1-1.5-1.5v-12a1.5 1.5 0 0 1 1.5-1.5z M7 16h10",
        "download" => "M12 3.5v11.5 M7 10.5l5 5l5-5 M4.5 20h15",
        "trash" => "M4.5 6.5h15 M9.5 3.5h5 M6.5 6.5l1 12.6a1.6 1.6 0 0 0 1.6 1.4h5.8a1.6 1.6 0 0 0 1.6-1.4l1-12.6 M10.2 10.5v6 M13.8 10.5v6",
        "wifi" => "M2.8 9.3a13.4 13.4 0 0 1 18.4 0 M6 12.9a8.7 8.7 0 0 1 12 0 M9.2 16.4a4.1 4.1 0 0 1 5.6 0 M12 19.6h.01",
        "bluetooth" => "M7 7l10 10-5 5V2l5 5L7 17",
        "globe" => "M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18 M3 12h18 M12 3c4.8 5 4.8 13 0 18 M12 3c-4.8 5-4.8 13 0 18",
        "speaker" => "M3.5 9.5v5h3.6l4.9 4v-13l-4.9 4z M15.4 9a4.2 4.2 0 0 1 0 6 M18 6.3a8 8 0 0 1 0 11.4",
        "speaker-low" => "M5.5 9.5v5h3.6l4.9 4v-13l-4.9 4z M17.4 9a4.2 4.2 0 0 1 0 6",
        "speaker-off" => "M3.5 9.5v5h3.6l4.9 4v-13l-4.9 4z M16 9.5l5 5 M21 9.5l-5 5",
        "bell" => "M6 16.5v-6a6 6 0 0 1 12 0v6l1.6 1.7h-15.2z M10 21h4",
        "bluetooth" => "M7 7.5l10 9l-5 4.5v-18l5 4.5l-10 9",
        "moon" => "M20 14.4a8.4 8.4 0 1 1-10.4-10.4a7 7 0 0 0 10.4 10.4z",
        "sun" => "M12 8a4 4 0 1 0 0 8a4 4 0 1 0 0-8 M12 2.5v2 M12 19.5v2 M2.5 12h2 M19.5 12h2 M5.3 5.3l1.4 1.4 M17.3 17.3l1.4 1.4 M5.3 18.7l1.4-1.4 M17.3 6.7l1.4-1.4",
        "grid" => "M5 4.5h5.2v5.2h-5.2z M13.8 4.5h5.2v5.2h-5.2z M5 13.8h5.2v5.2h-5.2z M13.8 13.8h5.2v5.2h-5.2z",
        "list" => "M4 6.5h.01 M8.5 6.5h11.5 M4 12h.01 M8.5 12h11.5 M4 17.5h.01 M8.5 17.5h11.5",
        "columns" => "M4.5 5h15a1.5 1.5 0 0 1 1.5 1.5v11a1.5 1.5 0 0 1-1.5 1.5h-15a1.5 1.5 0 0 1-1.5-1.5v-11a1.5 1.5 0 0 1 1.5-1.5z M9 5v14 M15 5v14",
        "sidebar" => "M5 5h14a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2h-14a2 2 0 0 1-2-2v-10a2 2 0 0 1 2-2z M9 5v14",
        "pencil" => "M4 20l1-4.2l11-11l3.2 3.2l-11 11z M13.8 7l3.2 3.2",
        "compose" => "M19 12.5v6a1.5 1.5 0 0 1-1.5 1.5h-12a1.5 1.5 0 0 1-1.5-1.5v-12a1.5 1.5 0 0 1 1.5-1.5h6 M9.5 14.5l.6-2.8l8.6-8.6l2.2 2.2l-8.6 8.6z",
        "play" => "*M7 4.2v15.6a.8.8 0 0 0 1.2.7l12.6-7.8a.8.8 0 0 0 0-1.4l-12.6-7.8a.8.8 0 0 0-1.2.7z",
        "pause" => "*M6.5 4.5h3.6v15h-3.6z M13.9 4.5h3.6v15h-3.6z",
        "next" => "*M4 5v14l7.6-7z M11.8 5v14l7.6-7z",
        "prev" => "*M20 5v14l-7.6-7z M12.2 5v14l-7.6-7z",
        "stop" => "*M6 6h12v12h-12z",
        "record" => "*M12 5a7 7 0 1 0 0 14a7 7 0 1 0 0-14z",
        "note" => "M9 18v-12.4l10.5-2.1v12.4 M9 18a2.7 2.7 0 1 1-5.4 0a2.7 2.7 0 1 1 5.4 0 M19.5 15.9a2.7 2.7 0 1 1-5.4 0a2.7 2.7 0 1 1 5.4 0",
        "photo" => "M4.5 5h15a1.5 1.5 0 0 1 1.5 1.5v11a1.5 1.5 0 0 1-1.5 1.5h-15a1.5 1.5 0 0 1-1.5-1.5v-11a1.5 1.5 0 0 1 1.5-1.5z M3.5 17l5.2-5.6l4.2 4.2l2.6-2.4l5 4.4 M15.6 8.4a1.2 1.2 0 1 0 0 2.4a1.2 1.2 0 1 0 0-2.4",
        "film" => "M4.5 5h15a1.5 1.5 0 0 1 1.5 1.5v11a1.5 1.5 0 0 1-1.5 1.5h-15a1.5 1.5 0 0 1-1.5-1.5v-11a1.5 1.5 0 0 1 1.5-1.5z M7.5 5v14 M16.5 5v14 M3 9.7h4.5 M3 14.3h4.5 M16.5 9.7h4.5 M16.5 14.3h4.5",
        "clock" => "M12 3.5a8.5 8.5 0 1 0 0 17a8.5 8.5 0 1 0 0-17 M12 7.3v5l3.4 2",
        "calendar" => "M5 5.5h14a1.5 1.5 0 0 1 1.5 1.5v11.5a1.5 1.5 0 0 1-1.5 1.5h-14a1.5 1.5 0 0 1-1.5-1.5v-11.5a1.5 1.5 0 0 1 1.5-1.5z M3.5 10h17 M8 3.5v4 M16 3.5v4",
        "person" => "M12 4a4 4 0 1 0 0 8a4 4 0 1 0 0-8 M4.5 20.2c.6-7.6 14.4-7.6 15 0z",
        "lock" => "M7 11h10a1.5 1.5 0 0 1 1.5 1.5v6.5a1.5 1.5 0 0 1-1.5 1.5h-10a1.5 1.5 0 0 1-1.5-1.5v-6.5a1.5 1.5 0 0 1 1.5-1.5z M8.3 11v-3.7a3.7 3.7 0 0 1 7.4 0v3.7",
        "power" => "M12 3.5v8 M7 6.4a7.7 7.7 0 1 0 10 0",
        "restart" => "M19.7 12a7.7 7.7 0 1 1-2.4-5.6l2.4 2.3 M19.7 4v4.7h-4.7",
        "sleep" => "M5 6h6l-6 7h6 M14 11h5l-5 6h5",
        "cpu" => "M7 7h10v10h-10z M10 3.5v3.5 M14 3.5v3.5 M10 17v3.5 M14 17v3.5 M3.5 10h3.5 M3.5 14h3.5 M17 10h3.5 M17 14h3.5",
        "memory" => "M3.5 8h17v8h-17z M7 16v2.5 M12 16v2.5 M17 16v2.5 M7.5 11v2 M12 11v2 M16.5 11v2",
        "drive" => "M4 14l2.4-7.6a1.5 1.5 0 0 1 1.4-1h8.4a1.5 1.5 0 0 1 1.4 1l2.4 7.6 M4 14h16v3.5a1.5 1.5 0 0 1-1.5 1.5h-13a1.5 1.5 0 0 1-1.5-1.5z M16.6 16.5h.01",
        "info" => "M12 3.5a8.5 8.5 0 1 0 0 17a8.5 8.5 0 1 0 0-17 M12 11.2v5 M12 7.8h.01",
        "warning" => "M12 4l9 15.8h-18z M12 10v4.6 M12 17.2h.01",
        "share" => "M12 14.5v-11 M8.4 7l3.6-3.6l3.6 3.6 M7.5 10.5h-1.5a1 1 0 0 0-1 1v8a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-8a1 1 0 0 0-1-1h-1.5",
        "eye" => "M2.5 12c4.8-7.6 14.2-7.6 19 0c-4.8 7.6-14.2 7.6-19 0z M12 9.2a2.8 2.8 0 1 0 0 5.6a2.8 2.8 0 1 0 0-5.6",
        "star" => "M12 3.6l2.6 5.4l5.9.8l-4.3 4.1l1 5.9l-5.2-2.8l-5.2 2.8l1-5.9l-4.3-4.1l5.9-.8z",
        "terminal" => "M5 7l5 5l-5 5 M12.5 17.5h6.5",
        "apps" => "*M4 4h4.4v4.4h-4.4z M9.8 4h4.4v4.4h-4.4z M15.6 4h4.4v4.4h-4.4z M4 9.8h4.4v4.4h-4.4z M9.8 9.8h4.4v4.4h-4.4z M15.6 9.8h4.4v4.4h-4.4z M4 15.6h4.4v4.4h-4.4z M9.8 15.6h4.4v4.4h-4.4z M15.6 15.6h4.4v4.4h-4.4z",
        "window" => "M5 4.5h14a2 2 0 0 1 2 2v11a2 2 0 0 1-2 2h-14a2 2 0 0 1-2-2v-11a2 2 0 0 1 2-2z M3 9h18",
        "windows" => "M8 4h11a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2 M5 8h9a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2h-9a2 2 0 0 1-2-2v-7a2 2 0 0 1 2-2z",
        "keyboard" => "M4 6.5h16a1.5 1.5 0 0 1 1.5 1.5v8a1.5 1.5 0 0 1-1.5 1.5h-16a1.5 1.5 0 0 1-1.5-1.5v-8a1.5 1.5 0 0 1 1.5-1.5z M6 10h.01 M10 10h.01 M14 10h.01 M18 10h.01 M8 14h8",
        "mouse" => "M12 3a5.5 5.5 0 0 1 5.5 5.5v7a5.5 5.5 0 0 1-11 0v-7a5.5 5.5 0 0 1 5.5-5.5z M12 6.5v4",
        "contrast" => "M12 3.5a8.5 8.5 0 1 0 0 17a8.5 8.5 0 1 0 0-17 M12 3.5v17 M12 7.5l6.8-1.4 M12 11h8.4 M12 14.5l8 .4 M12 18l5.4 .4",
        "arrow-left" => "M19.5 12h-15 M11 5.5l-6.5 6.5l6.5 6.5",
        "arrow-right" => "M4.5 12h15 M13 5.5l6.5 6.5l-6.5 6.5",
        "arrow-up" => "M12 19.5v-15 M5.5 11l6.5-6.5l6.5 6.5",
        "arrow-down" => "M12 4.5v15 M5.5 13l6.5 6.5l6.5-6.5",
        "ellipsis" => "M5.5 12h.01 M12 12h.01 M18.5 12h.01",
        "copy" => "M9.5 8h9a1.5 1.5 0 0 1 1.5 1.5v9.5a1.5 1.5 0 0 1-1.5 1.5h-9a1.5 1.5 0 0 1-1.5-1.5v-9.5a1.5 1.5 0 0 1 1.5-1.5z M4.5 15.5a1.5 1.5 0 0 1-.5-1v-9.5a1.5 1.5 0 0 1 1.5-1.5h9a1.5 1.5 0 0 1 1 .5",
        "undo" => "M8.5 5l-4.5 4.5l4.5 4.5 M4 9.5h10a5.4 5.4 0 0 1 0 10.8h-3",
        "redo" => "M15.5 5l4.5 4.5l-4.5 4.5 M20 9.5h-10a5.4 5.4 0 0 0 0 10.8h3",
        "bag" => "M5.6 8h12.8l1 11a1.5 1.5 0 0 1-1.5 1.6h-11.8a1.5 1.5 0 0 1-1.5-1.6z M8.7 10.8v-3.6a3.3 3.3 0 0 1 6.6 0v3.6",
        "box" => "M4 7.8l8-4.3l8 4.3v8.4l-8 4.3l-8-4.3z M4 7.8l8 4.4l8-4.4 M12 12.2v8.3",
        "pulse" => "M2.5 12.5h4l2.5-7.5l5 14l2.6-6.5h4.9",
        "camera" => "M4.5 7.5h3l1.6-2.4h5.8l1.6 2.4h3a1.5 1.5 0 0 1 1.5 1.5v8.5a1.5 1.5 0 0 1-1.5 1.5h-15a1.5 1.5 0 0 1-1.5-1.5v-8.5a1.5 1.5 0 0 1 1.5-1.5z M12 9.8a3.4 3.4 0 1 0 0 6.8a3.4 3.4 0 1 0 0-6.8",
        "expand" => "M14.5 4h5.5v5.5 M9.5 20h-5.5v-5.5 M20 4l-6.5 6.5 M4 20l6.5-6.5",
        "brush" => "M19.8 4.2c-5 1.6-8.6 5-10.6 9l1.8 1.8c4-2 7.4-5.6 8.8-10.8z M8.4 14.6c-2.6-.2-3.8 1.4-4 5.4c4 0 6-1.4 5.6-3.8",
        "command" => "M9 9h6v6h-6z M9 9h-2.4a2.4 2.4 0 1 1 2.4-2.4z M15 9v-2.4a2.4 2.4 0 1 1 2.4 2.4z M15 15h2.4a2.4 2.4 0 1 1-2.4 2.4z M9 15v2.4a2.4 2.4 0 1 1-2.4-2.4z",
        "tools" => "M14.5 6.5a4.2 4.2 0 0 1 5.4-3l-2.6 2.6l.6 2l2 .6l2.6-2.6 M14.5 6.5a4.2 4.2 0 0 0 .4 3l-9.9 8.7a2 2 0 1 0 2.8 2.8l8.7-9.9a4.2 4.2 0 0 0 6-4.7",
        "gauge" => "M4.6 17.5a8.5 8.5 0 1 1 14.8 0 M12 13.5l3.8-4.6",
        "gamepad" => "M8 7.5h8a5 5 0 0 1 4.9 4l.9 4.3a2.4 2.4 0 0 1-4.2 1.9l-1.9-2.2h-7.4l-1.9 2.2a2.4 2.4 0 0 1-4.2-1.9l.9-4.3a5 5 0 0 1 4.9-4z M8.2 10v3 M6.7 11.5h3 M15 11.5h.01 M17 10.6h.01",
        _ => "M12 4a8 8 0 1 0 0 16a8 8 0 1 0 0-16",
    }
}

/// Parses the subset of SVG path syntax used here (M L H V C A Z, both cases).
pub fn parse_path(d: &str) -> Option<Path> {
    let b = d.as_bytes();
    let mut i = 0;
    let mut pb = PathBuilder::new();
    let (mut x, mut y, mut sx, mut sy) = (0f32, 0f32, 0f32, 0f32);
    let mut cmd = b'M';
    fn num(b: &[u8], i: &mut usize) -> Option<f32> {
        while *i < b.len() && (b[*i] == b' ' || b[*i] == b',') {
            *i += 1;
        }
        let s = *i;
        if *i < b.len() && (b[*i] == b'-' || b[*i] == b'+') {
            *i += 1;
        }
        let mut dot = false;
        while *i < b.len() && (b[*i].is_ascii_digit() || (b[*i] == b'.' && !dot)) {
            dot |= b[*i] == b'.';
            *i += 1;
        }
        std::str::from_utf8(&b[s..*i]).ok()?.parse().ok()
    }
    loop {
        while i < b.len() && (b[i] == b' ' || b[i] == b',') {
            i += 1;
        }
        if i >= b.len() {
            break;
        }
        if b[i].is_ascii_alphabetic() {
            cmd = b[i];
            i += 1;
        }
        let rel = cmd.is_ascii_lowercase();
        let (ox, oy) = if rel { (x, y) } else { (0.0, 0.0) };
        match cmd.to_ascii_uppercase() {
            b'M' => {
                x = ox + num(b, &mut i)?;
                y = oy + num(b, &mut i)?;
                (sx, sy) = (x, y);
                pb.move_to(x, y);
                cmd = if rel { b'l' } else { b'L' };
            }
            b'L' => {
                x = ox + num(b, &mut i)?;
                y = oy + num(b, &mut i)?;
                pb.line_to(x, y);
            }
            b'H' => {
                x = ox + num(b, &mut i)?;
                pb.line_to(x, y);
            }
            b'V' => {
                y = oy + num(b, &mut i)?;
                pb.line_to(x, y);
            }
            b'C' => {
                let mut p = [0f32; 6];
                for (k, v) in p.iter_mut().enumerate() {
                    *v = num(b, &mut i)? + if k % 2 == 0 { ox } else { oy };
                }
                pb.cubic_to(p[0], p[1], p[2], p[3], p[4], p[5]);
                (x, y) = (p[4], p[5]);
            }
            b'A' => {
                let rx = num(b, &mut i)?;
                let ry = num(b, &mut i)?;
                let _rot = num(b, &mut i)?;
                let large = num(b, &mut i)? != 0.0;
                let sweep = num(b, &mut i)? != 0.0;
                let nx = ox + num(b, &mut i)?;
                let ny = oy + num(b, &mut i)?;
                arc(&mut pb, x, y, rx, ry, large, sweep, nx, ny);
                (x, y) = (nx, ny);
            }
            b'Z' => {
                pb.close();
                (x, y) = (sx, sy);
            }
            _ => return None,
        }
    }
    pb.finish()
}

/// Endpoint-form elliptical arc, as cubic curves.
#[allow(clippy::too_many_arguments)]
fn arc(pb: &mut PathBuilder, x0: f32, y0: f32, rx: f32, ry: f32, large: bool, sweep: bool, x1: f32, y1: f32) {
    if rx <= 0.0 || ry <= 0.0 || (x0 == x1 && y0 == y1) {
        pb.line_to(x1, y1);
        return;
    }
    let (dx, dy) = ((x0 - x1) / 2.0, (y0 - y1) / 2.0);
    let k = (dx / rx).powi(2) + (dy / ry).powi(2);
    let (rx, ry) = if k > 1.0 { (rx * k.sqrt(), ry * k.sqrt()) } else { (rx, ry) };
    let num = (rx * ry).powi(2) - (rx * dy).powi(2) - (ry * dx).powi(2);
    let den = (rx * dy).powi(2) + (ry * dx).powi(2);
    let mut c = (num.max(0.0) / den.max(1e-9)).sqrt();
    if large == sweep {
        c = -c;
    }
    let (cxp, cyp) = (c * rx * dy / ry, -c * ry * dx / rx);
    let (cx, cy) = (cxp + (x0 + x1) / 2.0, cyp + (y0 + y1) / 2.0);
    let a0 = ((dy - cyp) / ry).atan2((dx - cxp) / rx);
    let a1 = ((-dy - cyp) / ry).atan2((-dx - cxp) / rx);
    let mut da = a1 - a0;
    let tau = std::f32::consts::TAU;
    if sweep && da < 0.0 {
        da += tau;
    }
    if !sweep && da > 0.0 {
        da -= tau;
    }
    let n = (da.abs() / (std::f32::consts::FRAC_PI_2 + 0.001)).ceil().max(1.0);
    let step = da / n;
    let t = 4.0 / 3.0 * (step / 4.0).tan();
    let mut a = a0;
    for _ in 0..n as i32 {
        let b = a + step;
        let (s0, c0) = a.sin_cos();
        let (s1, c1) = b.sin_cos();
        pb.cubic_to(
            cx + rx * (c0 - t * s0),
            cy + ry * (s0 + t * c0),
            cx + rx * (c1 + t * s1),
            cy + ry * (s1 - t * c1),
            cx + rx * c1,
            cy + ry * s1,
        );
        a = b;
    }
}

/// A cog wheel, which is easier to compute than to write down.
pub fn gear_path(cx: f32, cy: f32, r_out: f32, r_in: f32, teeth: usize, hole: f32) -> Option<Path> {
    let mut pb = PathBuilder::new();
    let step = std::f32::consts::TAU / teeth as f32;
    for i in 0..teeth {
        let a = i as f32 * step;
        for (j, (da, r)) in [(-0.32, r_in), (-0.2, r_out), (0.2, r_out), (0.32, r_in)].iter().enumerate() {
            let (s, c) = (a + da * step).sin_cos();
            let (x, y) = (cx + r * s, cy - r * c);
            if i == 0 && j == 0 {
                pb.move_to(x, y)
            } else {
                pb.line_to(x, y)
            }
        }
    }
    pb.close();
    if hole > 0.0 {
        // Wound the other way round, so it's cut out.
        let k = 0.5523 * hole;
        pb.move_to(cx + hole, cy);
        pb.cubic_to(cx + hole, cy - k, cx + k, cy - hole, cx, cy - hole);
        pb.cubic_to(cx - k, cy - hole, cx - hole, cy - k, cx - hole, cy);
        pb.cubic_to(cx - hole, cy + k, cx - k, cy + hole, cx, cy + hole);
        pb.cubic_to(cx + k, cy + hole, cx + hole, cy + k, cx + hole, cy);
        pb.close();
    }
    pb.finish()
}

type Parsed = Rc<(Option<Path>, bool)>;

thread_local! {
    static CACHE: RefCell<HashMap<String, Parsed>> = RefCell::new(HashMap::new());
}

fn get(name: &str) -> Parsed {
    CACHE.with(|c| {
        if let Some(p) = c.borrow().get(name) {
            return p.clone();
        }
        let p = Rc::new(match name {
            "gear" => (gear_path(12.0, 12.0, 9.4, 7.0, 8, 3.1), true),
            "logo" => (logo_path(), true),
            _ => {
                let d = data(name);
                match d.strip_prefix('*') {
                    Some(d) => (parse_path(d), true),
                    None => (parse_path(d), false),
                }
            }
        });
        c.borrow_mut().insert(name.to_string(), p.clone());
        p
    })
}

/// Sienna's mark: a sun split by two dune lines.
fn logo_path() -> Option<Path> {
    parse_path(concat!(
        "M3.2 10.2a9 9 0 0 1 17.7 .4c-3.2-1.9-5.7-1.5-8.6 .2c-3.2 1.8-6 1.7-9.1-.6z ",
        "M3 12.9c3.4 2 6.6 1.9 9.9 0c2.8-1.6 5.2-1.8 8.1 .1a9 9 0 0 1-.7 2.8c-2.9-1.4-5.2-1-7.8 .4c-2.9 1.6-5.7 1.7-8.8 .1a9 9 0 0 1-.7-3.4z ",
        "M5 18.1c3.2 .9 6 .5 8.7-.9c1.9-1 3.6-1.2 5.5-.6a9 9 0 0 1-14.2 1.5z"
    ))
}

impl Canvas<'_> {
    /// Draws a symbol centred in `r`. `weight` 1.0 is regular.
    pub fn symbol(&mut self, name: &str, r: Rect, c: Color, weight: f32) {
        if name.is_empty() {
            return;
        }
        let p = get(name);
        let Some(path) = &p.0 else { return };
        let k = r.w.min(r.h) / 24.0;
        if k <= 0.0 || !self.visible(r) {
            return;
        }
        let t = tiny_skia::Transform::from_scale(k, k)
            .post_translate(r.x + (r.w - 24.0 * k) / 2.0, r.y + (r.h - 24.0 * k) / 2.0);
        let Some(path) = path.clone().transform(t) else { return };
        if p.1 {
            self.fill_path(&path, c);
        } else {
            self.stroke_path(&path, 1.75 * weight * k, c);
        }
    }
}
