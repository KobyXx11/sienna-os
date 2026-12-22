//! A socket for automated tests: send it lines like "click 100 200" and it
//! acts as if the user did that. Only opened when SIENNA_CONTROL is set.

use crate::input::{LEFT, RIGHT};
use crate::state::Sienna;
use smithay::{
    backend::input::{AxisSource, KeyState, Keycode},
    reexports::calloop::{channel, LoopHandle},
};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::sync::mpsc;

type Msg = (String, mpsc::Sender<String>);

pub fn listen(path: &str, lh: &LoopHandle<'static, Sienna>) -> std::io::Result<()> {
    let _ = std::fs::remove_file(path);
    let sock = UnixListener::bind(path)?;
    let (tx, rx) = channel::channel::<Msg>();
    std::thread::spawn(move || {
        for c in sock.incoming().flatten() {
            let tx = tx.clone();
            std::thread::spawn(move || {
                let Ok(mut w) = c.try_clone() else { return };
                for l in BufReader::new(c).lines().map_while(Result::ok) {
                    let mut p = l.split_whitespace();
                    // Waiting happens here, so the desktop keeps running.
                    if p.next() == Some("wait") {
                        let ms = p.next().and_then(|m| m.parse().ok()).unwrap_or(100);
                        std::thread::sleep(std::time::Duration::from_millis(ms));
                        let _ = writeln!(w, "ok");
                        continue;
                    }
                    let (a, b) = mpsc::channel();
                    if tx.send((l, a)).is_err() {
                        return;
                    }
                    let r = b.recv().unwrap_or_else(|_| "gone".into());
                    if writeln!(w, "{r}").is_err() {
                        return;
                    }
                }
            });
        }
    });
    lh.insert_source(rx, |ev, _, st| {
        if let channel::Event::Msg((l, reply)) = ev {
            let r = run(st, &l);
            let _ = reply.send(r);
        }
    })
    .map_err(|e| std::io::Error::other(e.to_string()))?;
    Ok(())
}

fn key(st: &mut Sienna, code: u32, down: bool) {
    st.on_key(Keycode::new(code + 8), if down { KeyState::Pressed } else { KeyState::Released });
}

/// Linux key code and shift state for a character on a US keyboard.
fn code_for(c: char) -> Option<(u32, bool)> {
    let rows = [("1234567890-=", "!@#$%^&*()_+", 2), ("qwertyuiop[]", "QWERTYUIOP{}", 16), ("asdfghjkl;'`", "ASDFGHJKL:\"~", 30), ("\\zxcvbnm,./", "|ZXCVBNM<>?", 43)];
    for (a, b, base) in rows {
        if let Some(i) = a.find(c) {
            return Some((base + i as u32, false));
        }
        if let Some(i) = b.find(c) {
            return Some((base + i as u32, true));
        }
    }
    match c {
        ' ' => Some((57, false)),
        '\n' => Some((28, false)),
        '\t' => Some((15, false)),
        _ => None,
    }
}

fn named(k: &str) -> Option<u32> {
    Some(match k {
        "ctrl" => 29,
        "shift" => 42,
        "alt" => 56,
        "super" => 125,
        "enter" => 28,
        "esc" => 1,
        "tab" => 15,
        "space" => 57,
        "backspace" => 14,
        "delete" => 111,
        "up" => 103,
        "down" => 108,
        "left" => 105,
        "right" => 106,
        "home" => 102,
        "end" => 107,
        "pageup" => 104,
        "pagedown" => 109,
        "print" => 99,
        k if k.starts_with('f') && k.len() > 1 => {
            let n: u32 = k[1..].parse().ok()?;
            if n <= 10 { 58 + n } else { 76 + n }
        }
        k => code_for(k.chars().next()?)?.0,
    })
}

fn run(st: &mut Sienna, l: &str) -> String {
    let (cmd, rest) = l.split_once(' ').unwrap_or((l, ""));
    let a: Vec<f32> = rest.split_whitespace().filter_map(|v| v.parse().ok()).collect();
    let btn = if rest.contains("right") { RIGHT } else { LEFT };
    match (cmd, a.as_slice()) {
        ("move", [x, y, ..]) => st.on_motion(*x, *y),
        ("down", _) => st.on_button(btn, true),
        ("up", _) => st.on_button(btn, false),
        ("click" | "rclick" | "dclick", [x, y, ..]) => {
            let b = if cmd == "rclick" { RIGHT } else { LEFT };
            st.on_motion(*x, *y);
            for _ in 0..if cmd == "dclick" { 2 } else { 1 } {
                st.on_button(b, true);
                st.frame();
                st.on_button(b, false);
                st.frame();
            }
        }
        ("scroll", [v, ..]) => st.on_axis((0.0, 0.0), (*v as f64, *v as f64 * 8.0), AxisSource::Wheel),
        ("type", _) => {
            for c in rest.replace("\\n", "\n").chars() {
                let Some((k, sh)) = code_for(c) else { continue };
                if sh {
                    key(st, 42, true);
                }
                key(st, k, true);
                key(st, k, false);
                if sh {
                    key(st, 42, false);
                }
            }
        }
        // As if these files had come from Windows: "arrive X Y /path /path"
        ("arrive", [x, y, ..]) => {
            let files = rest.split_whitespace().skip(2).map(std::path::PathBuf::from).collect();
            st.outside_drop(files, *x, *y);
        }
        ("hold" | "release", _) => {
            let Some(k) = named(rest.trim()) else { return format!("unknown key {rest}") };
            key(st, k, cmd == "hold");
        }
        ("key", _) => {
            let ks: Option<Vec<u32>> = rest.trim().split('+').map(named).collect();
            let Some(ks) = ks else { return format!("unknown key {rest}") };
            for k in &ks {
                key(st, *k, true);
            }
            for k in ks.iter().rev() {
                key(st, *k, false);
            }
        }
        ("shot", _) => {
            st.shots.push(rest.trim().into());
            st.queue_redraw();
            st.frame();
        }
        ("windows", _) => {
            let v: Vec<_> = st
                .wins
                .iter()
                .map(|w| {
                    serde_json::json!({"id": w.id, "app": w.app_id, "title": w.title, "x": w.rect.x, "y": w.rect.y, "w": w.rect.w, "h": w.rect.h,
                        "focused": st.focus == Some(w.id), "min": w.minimized, "max": w.maximized, "full": w.fullscreen, "mapped": w.mapped, "deco": format!("{:?}", w.deco)})
                })
                .collect();
            return serde_json::to_string(&v).unwrap_or_default();
        }
        ("launch", _) => {
            let v: Vec<String> = rest.split_whitespace().map(String::from).collect();
            if st.apps.iter().any(|a| a.id == rest) {
                st.launch(rest, &[]); // A name with spaces in it.
            } else if let Some(id) = v.first() {
                st.launch(id, &v[1..]);
            }
        }
        ("bench", _) => {
            // Drags the front window in circles and reports how long frames take.
            let Some(id) = st.focus else { return "no window".into() };
            let start = st.win(id).map(|w| w.rect).unwrap_or_default();
            let mut t = vec![];
            st.screenery.spent = [0.0; 4];
            for i in 0..90 {
                let a = i as f32 * 0.21;
                if let Some(w) = st.win_mut(id) {
                    w.rect.x = (start.x + a.cos() * 60.0).round();
                    w.rect.y = (start.y + a.sin() * 40.0).round();
                }
                st.queue_redraw();
                let s = std::time::Instant::now();
                st.frame();
                t.push(s.elapsed().as_secs_f64() * 1000.0);
            }
            if let Some(w) = st.win_mut(id) {
                w.rect = start;
            }
            t.sort_by(f64::total_cmp);
            let p = st.screenery.spent.map(|v| v / 90.0);
            return format!("frame time: middle {:.1} ms, slowest tenth {:.1} ms (panels {:.1}, windows {:.1}, glass {:.1}, drawing {:.1})", t[45], t[81], p[0], p[1], p[2], p[3]);
        }
        ("gpu", _) => return st.backend.as_mut().map(|b| b.describe()).unwrap_or_default(),
        ("close", [id, ..]) => st.close_window(*id as u64),
        ("quit", _) => st.stop = true,
        _ => return format!("unknown command {l}"),
    }
    "ok".into()
}
