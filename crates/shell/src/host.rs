//! Talks to the Windows viewer when Sienna runs in its virtual machine.
//! Windows then draws the pointer, so it moves without any delay, and Sienna
//! changes its screen size to match the window.

use crate::state::Sienna;
use sienna_kit::Image;
use smithay::{
    backend::renderer::utils::with_renderer_surface_state,
    input::pointer::{CursorIcon, CursorImageStatus, CursorImageSurfaceData},
    reexports::{
        calloop::{generic::Generic, Interest, LoopHandle, Mode, PostAction},
        wayland_server::protocol::wl_surface::WlSurface,
    },
    wayland::{compositor::with_states, shm::with_buffer_contents},
};
use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::sync::Arc;

const PORT: &str = "/dev/virtio-ports/org.sienna.host";

#[derive(Clone, PartialEq, Debug)]
enum Shown {
    Hidden,
    Named(CursorIcon),
    Picture(u64),
}

pub struct Host {
    port: File,
    shown: Option<Shown>,
    pub until: Option<std::time::Instant>,
}

pub fn connect(lh: &LoopHandle<'static, Sienna>) {
    let Ok(port) = std::fs::OpenOptions::new().read(true).write(true).custom_flags(libc::O_NONBLOCK).open(PORT) else { return };
    let Ok(read) = port.try_clone() else { return };
    let mut keep = vec![];
    let _ = lh.insert_source(Generic::new(read, Interest::READ, Mode::Level), move |_, f, st| {
        let mut b = [0u8; 256];
        // Level-triggered: whatever is left over is offered again.
        let n = unsafe { f.get_mut() }.read(&mut b).unwrap_or(0);
        if n == 0 {
            // Nobody is watching. Look again shortly instead of spinning.
            std::thread::sleep(std::time::Duration::from_millis(5));
            return Ok(PostAction::Continue);
        }
        keep.extend_from_slice(&b[..n]);
        while let Some(k) = keep.first() {
            match k {
                b'R' if keep.len() < 5 => break,
                b'R' => {
                    if let Some(h) = &mut st.host {
                        h.until = Some(std::time::Instant::now() + std::time::Duration::from_secs(3));
                    }
                    keep.drain(..5);
                }
                b'V' => {
                    if st.host.is_some() {
                        // Already know.
                    } else if let Ok(port) = port.try_clone() {
                        st.host = Some(Host { port, shown: None, until: Some(std::time::Instant::now() + std::time::Duration::from_secs(3)) });
                    }
                    st.redraw = true;
                    keep.drain(..1);
                }
                _ => {
                    keep.drain(..1);
                }
            }
        }
        Ok(PostAction::Continue)
    });
}

/// Straight (not premultiplied) RGBA.
fn plain(img: &Image) -> Vec<u8> {
    img.px
        .iter()
        .flat_map(|p| {
            let [b, g, r, a] = p.to_le_bytes();
            let f = |v: u8| if a == 0 { 0 } else { (v as u32 * 255 / a as u32).min(255) as u8 };
            [f(r), f(g), f(b), a]
        })
        .collect()
}

fn surface_image(s: &WlSurface) -> Option<Image> {
    with_renderer_surface_state(s, |st| {
        let b = st.buffer()?;
        with_buffer_contents(b, |p, len, d| {
            let mut i = Image::new(d.width as usize, d.height as usize);
            for y in 0..i.h {
                for x in 0..i.w {
                    let at = d.offset as usize + y * d.stride as usize + x * 4;
                    if at + 4 <= len {
                        let c = unsafe { std::slice::from_raw_parts(p.add(at), 4) };
                        i.px[y * i.w + x] = u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
                    }
                }
            }
            i
        })
        .ok()
    })?
}

impl Sienna {
    /// Sends the pointer's shape when it changes. False if nobody is there.
    pub fn sync_host_cursor(&mut self) -> bool {
        let Some(mut h) = self.host.take() else { return false };
        let scale = self.scale;
        let (want, pic): (Shown, Option<(Image, (f32, f32))>) = if self.cursor_hidden && self.shell_cursor.is_none() {
            (Shown::Hidden, None)
        } else {
            match (&self.shell_cursor, &self.cursor) {
                (Some(i), _) | (None, CursorImageStatus::Named(i)) => (Shown::Named(*i), None),
                (None, CursorImageStatus::Hidden) => (Shown::Hidden, None),
                (None, CursorImageStatus::Surface(s)) => match surface_image(s) {
                    Some(i) if i.w <= 128 && i.h <= 128 && i.w > 0 => {
                        let hot = with_states(s, |st| st.data_map.get::<CursorImageSurfaceData>().map(|d| d.lock().unwrap().hotspot).unwrap_or_default());
                        (Shown::Picture(sienna_kit::ui::hash_id((&i.px, hot.x, hot.y))), Some((i, (hot.x as f32, hot.y as f32))))
                    }
                    _ => (Shown::Named(CursorIcon::Default), None),
                },
            }
        };
        if h.shown.as_ref() != Some(&want) {
            let pic = match &want {
                Shown::Named(i) => {
                    let (l, hot) = crate::cursors::draw(*i, scale);
                    Some((Arc::unwrap_or_clone(l.img), (hot.0 * scale as f32, hot.1 * scale as f32)))
                }
                _ => pic,
            };
            let mut m = vec![b'C'];
            match pic {
                Some((i, hot)) => {
                    for v in [i.w as f32, i.h as f32, hot.0, hot.1] {
                        m.extend((v.round().max(0.0) as u16).to_le_bytes());
                    }
                    m.extend(plain(&i));
                }
                None => m.extend([0; 8]),
            }
            // The port takes a few kilobytes at a time.
            let mut at = 0;
            let t = std::time::Instant::now();
            while at < m.len() && t.elapsed().as_millis() < 40 {
                match h.port.write(&m[at..]) {
                    Ok(n) if n > 0 => at += n,
                    _ => std::thread::sleep(std::time::Duration::from_micros(300)),
                }
            }
            h.shown = Some(want);
        }
        self.host = Some(h);
        true
    }
}
