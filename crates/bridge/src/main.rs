//! sienna-bridge: runs next to the virtual machine inside WSL. It gets the
//! screen and sound straight from QEMU and sends them to the Windows viewer
//! on standard output; mouse and keyboard come back on standard input.
//!
//! Every message is one byte for its kind, four for its length, then the data.

mod send;

use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use zbus::blocking::{connection::Builder, Connection};
use zbus::zvariant::Fd;

const RUN: &str = "/run/sienna";

// ------------------------------------------------------------- the screen

struct Map(*mut libc::c_void, usize, usize);
unsafe impl Send for Map {}
impl Drop for Map {
    fn drop(&mut self) {
        unsafe { libc::munmap(self.0, self.1) };
    }
}

enum Pixels {
    None,
    Own(Vec<u8>),
    Shared(Map),
}

#[derive(Clone, Copy)]
struct R(i32, i32, i32, i32); // left, top, right, bottom
impl R {
    fn join(self, o: R) -> R {
        R(self.0.min(o.0), self.1.min(o.1), self.2.max(o.2), self.3.max(o.3))
    }
    fn touches(self, o: R) -> bool {
        self.0 <= o.2 && o.0 <= self.2 && self.1 <= o.3 && o.1 <= self.3
    }
}

struct Screen {
    px: Pixels,
    w: usize,
    h: usize,
    stride: usize,
    resized: bool,
    dirty: Vec<R>,
}

struct Shared(Mutex<Screen>, Condvar);

impl Shared {
    fn damage(&self, x: i32, y: i32, w: i32, h: i32) {
        let mut s = self.0.lock().unwrap();
        let mut r = R(x.max(0), y.max(0), (x + w).min(s.w as i32), (y + h).min(s.h as i32));
        if r.2 <= r.0 || r.3 <= r.1 {
            return;
        }
        while let Some(i) = s.dirty.iter().position(|d| d.touches(r)) {
            r = r.join(s.dirty.remove(i));
        }
        s.dirty.push(r);
        if s.dirty.len() > 8 {
            let all = s.dirty.drain(..).reduce(R::join).unwrap();
            s.dirty.push(all);
        }
        self.1.notify_one();
    }
    fn replace(&self, px: Pixels, w: u32, h: u32, stride: u32) {
        let mut s = self.0.lock().unwrap();
        s.resized |= s.w != w as usize || s.h != h as usize;
        (s.px, s.w, s.h, s.stride) = (px, w as usize, h as usize, stride as usize);
        s.dirty = vec![R(0, 0, w as i32, h as i32)];
        self.1.notify_one();
    }
}

struct Listener(Arc<Shared>);

#[zbus::interface(name = "org.qemu.Display1.Listener")]
impl Listener {
    fn scanout(&mut self, width: u32, height: u32, stride: u32, _pixman_format: u32, data: Vec<u8>) {
        if data.len() >= stride as usize * height as usize {
            self.0.replace(Pixels::Own(data), width, height, stride);
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn update(&mut self, x: i32, y: i32, width: i32, height: i32, stride: u32, _pixman_format: u32, data: Vec<u8>) {
        {
            let mut s = self.0 .0.lock().unwrap();
            let (sw, sh, st) = (s.w as i32, s.h as i32, s.stride);
            if x < 0 || y < 0 || x + width > sw || y + height > sh || data.len() < stride as usize * height as usize {
                return;
            }
            if let Pixels::Own(px) = &mut s.px {
                let n = width as usize * 4;
                for r in 0..height as usize {
                    let to = (y as usize + r) * st + x as usize * 4;
                    px[to..to + n].copy_from_slice(&data[r * stride as usize..][..n]);
                }
            }
        }
        self.0.damage(x, y, width, height);
    }
    fn disable(&mut self) {}
    fn mouse_set(&mut self, _x: i32, _y: i32, _on: i32) {}
    fn cursor_define(&mut self, _w: i32, _h: i32, _hx: i32, _hy: i32, _data: Vec<u8>) {}
    #[zbus(property)]
    fn interfaces(&self) -> Vec<String> {
        vec!["org.qemu.Display1.Listener.Unix.Map".into()]
    }
}

/// The fast path: the screen is memory shared with QEMU.
struct MapListener(Arc<Shared>);

#[zbus::interface(name = "org.qemu.Display1.Listener.Unix.Map")]
impl MapListener {
    fn scanout_map(&mut self, handle: zbus::zvariant::OwnedFd, offset: u32, width: u32, height: u32, stride: u32, _pixman_format: u32) -> zbus::fdo::Result<()> {
        let fd: OwnedFd = handle.into();
        let len = offset as usize + stride as usize * height as usize;
        let p = unsafe { libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_SHARED, fd.as_raw_fd(), 0) };
        if p == libc::MAP_FAILED {
            return Err(zbus::fdo::Error::Failed("mmap".into()));
        }
        self.0.replace(Pixels::Shared(Map(p, len, offset as usize)), width, height, stride);
        Ok(())
    }
    fn update_map(&mut self, x: i32, y: i32, width: i32, height: i32) {
        self.0.damage(x, y, width, height);
    }
}

// -------------------------------------------------------------- the sound

struct Sound(mpsc::Sender<(u8, Vec<u8>)>);

#[zbus::interface(name = "org.qemu.Display1.AudioOutListener")]
impl Sound {
    #[allow(clippy::too_many_arguments)]
    fn init(&mut self, _id: u64, bits: u8, signed: bool, float: bool, freq: u32, nchannels: u8, _frame: u32, _second: u32, _be: bool) {
        let mut m = freq.to_le_bytes().to_vec();
        m.extend([nchannels, bits, signed as u8, float as u8]);
        let _ = self.0.send((4, m));
    }
    fn fini(&mut self, _id: u64) {}
    fn set_enabled(&mut self, _id: u64, _enabled: bool) {}
    fn set_volume(&mut self, _id: u64, _mute: bool, _volume: Vec<u8>) {}
    fn write(&mut self, _id: u64, data: Vec<u8>) {
        let _ = self.0.send((5, data));
    }
    #[zbus(property)]
    fn interfaces(&self) -> Vec<String> {
        vec![]
    }
}

// ------------------------------------------------------------------ main

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if let [what, size] = &a[..] {
        // "Swap to Sienna" asks for this the first time.
        std::process::exit(if what == "send-disk" && size.parse().is_ok_and(send::run) { 0 } else { 1 });
    }
    if let Err(e) = run() {
        eprintln!("sienna-bridge: {e}");
        // Most likely the viewer is gone. Its machine mustn't go on alone.
        if machine().is_some_and(is_on) {
            power_down();
        }
        std::process::exit(1);
    }
}

/// Hands one end of a socket to QEMU and answers it on the other.
fn serve(bus: &Connection, path: &str, iface: &str, method: &str, make: impl FnOnce(Builder<'static>) -> zbus::Result<Builder<'static>> + Send + 'static) -> Result<Connection, Box<dyn std::error::Error>> {
    let (ours, theirs) = UnixStream::pair()?;
    // This side logs in to QEMU on the new socket, and then answers its calls.
    let t = std::thread::spawn(move || -> zbus::Result<Connection> { make(Builder::async_io_unix_stream(ours).p2p())?.build() });
    bus.call_method(Some("org.qemu"), path, Some(iface), method, &(Fd::from(OwnedFd::from(theirs)),))?;
    Ok(t.join().map_err(|_| "listener thread failed")??)
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let (tx, rx) = mpsc::channel::<(u8, Vec<u8>)>();
    let addr = format!("unix:path={RUN}/bus");
    let start = Instant::now();
    let bus = loop {
        let c = Builder::address(addr.as_str())?.build();
        match c {
            Ok(c) if c.call_method(Some("org.qemu"), "/org/qemu/Display1/Console_0", Some("org.freedesktop.DBus.Peer"), "Ping", &()).is_ok() => break c,
            _ if start.elapsed() > Duration::from_secs(15) => return Err("the virtual machine didn't start".into()),
            _ => std::thread::sleep(Duration::from_millis(60)),
        }
    };
    let shared = Arc::new(Shared(Mutex::new(Screen { px: Pixels::None, w: 0, h: 0, stride: 0, resized: false, dirty: vec![] }), Condvar::new()));
    let (a, b) = (shared.clone(), shared.clone());
    let _screen = serve(&bus, "/org/qemu/Display1/Console_0", "org.qemu.Display1.Console", "RegisterListener", move |c| {
        c.serve_at("/org/qemu/Display1/Listener", Listener(a))?.serve_at("/org/qemu/Display1/Listener", MapListener(b))
    })?;
    let t = tx.clone();
    let _sound = serve(&bus, "/org/qemu/Display1/Audio", "org.qemu.Display1.Audio", "RegisterOutListener", move |c| c.serve_at("/org/qemu/Display1/AudioOutListener", Sound(t)));
    if let Err(e) = &_sound {
        eprintln!("sienna-bridge: no sound: {e}");
    }
    let host = UnixStream::connect(format!("{RUN}/host.sock")).ok();
    if let Some(h) = &host {
        let (h, t) = (h.try_clone()?, tx.clone());
        std::thread::spawn(move || from_guest(h, t));
    }
    let files = UnixStream::connect(format!("{RUN}/files.sock")).ok();
    if let Some(f) = &files {
        let (mut f, t) = (f.try_clone()?, tx.clone());
        // What Sienna says about files it's getting goes back as it is.
        std::thread::spawn(move || {
            let mut head = [0u8; 5];
            while f.read_exact(&mut head).is_ok() {
                let mut d = vec![0; (u32::from_le_bytes(head[1..].try_into().unwrap()) as usize).min(64 << 10)];
                if f.read_exact(&mut d).is_err() || t.send((8, d)).is_err() {
                    return;
                }
            }
        });
    }
    let kbus = bus.clone();
    std::thread::spawn(move || {
        input(kbus, host, files);
        // The viewer is gone: shut Sienna down properly.
        power_down();
    });
    let t = tx.clone();
    std::thread::spawn(move || {
        // QEMU leaves the bus when the machine turns off.
        while bus.call_method(Some("org.qemu"), "/org/qemu/Display1/Console_0", Some("org.freedesktop.DBus.Peer"), "Ping", &()).is_ok() {
            std::thread::sleep(Duration::from_millis(250));
        }
        let _ = t.send((7, vec![]));
    });
    let s = shared.clone();
    std::thread::spawn(move || sender(rx, s));
    screen_loop(shared)
}

static OUT: Mutex<()> = Mutex::new(());

fn send(kind: u8, parts: &[&[u8]]) -> std::io::Result<()> {
    let _one = OUT.lock().unwrap();
    let n: usize = parts.iter().map(|p| p.len()).sum();
    let mut o = std::io::stdout().lock();
    let mut head = [kind, 0, 0, 0, 0];
    head[1..].copy_from_slice(&(n as u32).to_le_bytes());
    o.write_all(&head)?;
    for p in parts {
        o.write_all(p)?;
    }
    o.flush()
}

/// Sound, pointer shapes and the goodbye message.
fn sender(rx: mpsc::Receiver<(u8, Vec<u8>)>, _s: Arc<Shared>) {
    while let Ok((k, d)) = rx.recv() {
        if send(k, &[&d]).is_err() || k == 7 {
            std::process::exit(0);
        }
    }
}

fn screen_loop(s: Arc<Shared>) -> Result<(), Box<dyn std::error::Error>> {
    let mut raw = vec![];
    let mut packed = vec![];
    let mut prev: Vec<u8> = vec![];
    loop {
        let (size, rects) = {
            let mut g = s.0.lock().unwrap();
            while g.dirty.is_empty() {
                g = s.1.wait(g).unwrap();
            }
            (std::mem::take(&mut g.resized).then_some((g.w as u16, g.h as u16)), std::mem::take(&mut g.dirty))
        };
        if let Some((w, h)) = size {
            send(1, &[&w.to_le_bytes(), &h.to_le_bytes()])?;
            prev = vec![1; w as usize * h as usize * 4];
        }
        for R(mut x0, mut y0, mut x1, mut y1) in rects {
            {
                let g = s.0.lock().unwrap();
                if x1 as usize > g.w || y1 as usize > g.h || prev.len() != g.w * g.h * 4 {
                    continue;
                }
                let px: &[u8] = match &g.px {
                    Pixels::None => continue,
                    Pixels::Own(v) => v,
                    Pixels::Shared(m) => unsafe { std::slice::from_raw_parts((m.0 as *const u8).add(m.2), m.1 - m.2) },
                };
                let (mut l, mut r, mut t, mut b) = (usize::MAX, 0, usize::MAX, 0);
                let (a, z) = (x0 as usize * 4, x1 as usize * 4);
                for y in y0 as usize..y1 as usize {
                    let new = &px[y * g.stride + a..y * g.stride + z];
                    let old = &mut prev[y * g.w * 4 + a..y * g.w * 4 + z];
                    if new == old {
                        continue;
                    }
                    t = t.min(y);
                    b = y + 1;
                    if let Some(i) = new.chunks(16).zip(old.chunks(16)).position(|(p, q)| p != q) {
                        l = l.min(a + i * 16);
                    }
                    let n = new.len().div_ceil(16);
                    if let Some(i) = (0..n).rev().find(|i| new[i * 16..new.len().min(i * 16 + 16)] != old[i * 16..new.len().min(i * 16 + 16)]) {
                        r = r.max((a + i * 16 + 16).min(z));
                    }
                    old.copy_from_slice(new);
                }
                if b == 0 {
                    continue;
                }
                (x0, y0, x1, y1) = ((l / 4) as i32, t as i32, (r / 4) as i32, b as i32);
                raw.clear();
                for y in t..b {
                    raw.extend_from_slice(&prev[y * g.w * 4 + l..y * g.w * 4 + r]);
                }
            }
            packed.resize(lz4_flex::block::get_maximum_output_size(raw.len()), 0);
            let n = lz4_flex::block::compress_into(&raw, &mut packed)?;
            let mut head = [0u8; 8];
            for (i, v) in [x0, y0, x1 - x0, y1 - y0].iter().enumerate() {
                head[i * 2..i * 2 + 2].copy_from_slice(&(*v as u16).to_le_bytes());
            }
            send(2, &[&head, &packed[..n]])?;
        }
    }
}

/// Pointer shapes from Sienna's desktop: 'C', size, hot spot, then pixels.
fn from_guest(mut h: UnixStream, tx: mpsc::Sender<(u8, Vec<u8>)>) {
    let mut k = [0u8; 1];
    while h.read_exact(&mut k).is_ok() {
        if k[0] != b'C' {
            continue;
        }
        let mut head = [0u8; 8];
        if h.read_exact(&mut head).is_err() {
            return;
        }
        let v = |i: usize| u16::from_le_bytes([head[i], head[i + 1]]) as usize;
        let (w, hh) = (v(0), v(2));
        if w > 256 || hh > 256 {
            return;
        }
        let mut d = head.to_vec();
        d.resize(8 + w * hh * 4, 0);
        if h.read_exact(&mut d[8..]).is_err() || tx.send((3, d)).is_err() {
            return;
        }
    }
}

fn input(bus: Connection, mut host: Option<UnixStream>, files: Option<UnixStream>) {
    // Files have a thread of their own, so the mouse never waits for them.
    let (send_file, file) = mpsc::channel::<Vec<u8>>();
    if let Some(mut f) = files {
        std::thread::spawn(move || file.into_iter().all(|m| f.write_all(&m).is_ok()));
    }
    let con = "/org/qemu/Display1/Console_0";
    let call = |iface: &str, m: &str, a: &(dyn Fn(&mut Vec<u32>))| {
        let mut v = vec![];
        a(&mut v);
        let i = format!("org.qemu.Display1.{iface}");
        // Don't wait for answers: input should never queue up behind them.
        let msg = zbus::message::Message::method_call(con, m).and_then(|b| b.destination("org.qemu")).and_then(|b| b.interface(i)).and_then(|b| b.with_flags(zbus::message::Flags::NoReplyExpected));
        let msg = msg.and_then(|b| if v.len() == 2 { b.build(&(v[0], v[1])) } else { b.build(&(v[0],)) });
        if let Ok(m) = msg {
            let _ = bus.send(&m);
        }
    };
    let mut r = BufReader::new(std::io::stdin().lock());
    if let Some(mut h) = host.as_ref().and_then(|h| h.try_clone().ok()) {
        // "A viewer is here". Repeated, since the desktop may start later.
        std::thread::spawn(move || while h.write_all(b"V").is_ok() { std::thread::sleep(Duration::from_secs(1)) });
    }
    let mut head = [0u8; 5];
    while r.read_exact(&mut head).is_ok() {
        let n = u32::from_le_bytes(head[1..].try_into().unwrap()) as usize;
        if n > 1 << 20 {
            return;
        }
        let mut d = vec![0u8; n];
        if r.read_exact(&mut d).is_err() {
            return;
        }
        let u = |i: usize| u16::from_le_bytes([d[i], d[i + 1]]) as u32;
        match (head[0], n) {
            (1, 4) => {
                // Skip ahead to the newest position when several are waiting.
                if r.buffer().first() == Some(&1) && r.buffer().len() >= 9 {
                    continue;
                }
                call("Mouse", "SetAbsPosition", &|v| v.extend([u(0), u(2)]))
            }
            (2, 2) => call("Mouse", if d[1] != 0 { "Press" } else { "Release" }, &|v| v.push(d[0] as u32)),
            (3, 3) => call("Keyboard", if d[2] != 0 { "Press" } else { "Release" }, &|v| v.push(u(0))),
            (4, 4) => {
                let (w, h) = (u(0), u(2));
                let _ = bus.call_method(Some("org.qemu"), con, Some("org.qemu.Display1.Console"), "SetUIInfo", &(0u16, 0u16, 0i32, 0i32, w, h));
                if let Some(s) = &mut host {
                    let mut m = vec![b'R'];
                    m.extend_from_slice(&d);
                    let _ = s.write_all(&m);
                }
            }
            (10..=13, _) => {
                let _ = send_file.send([&head[..], &d].concat());
            }
            (5, 0) => qmp("system_powerdown"),
            (6, 0) => qmp("quit"),
            _ => {}
        }
    }
}

fn qmp(cmd: &str) {
    let Ok(mut s) = UnixStream::connect(format!("{RUN}/qmp.sock")) else { return };
    let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
    let mut r = BufReader::new(s.try_clone().unwrap());
    let mut l = String::new();
    let _ = r.read_line(&mut l);
    for c in ["qmp_capabilities", cmd] {
        let _ = writeln!(s, "{}", serde_json::json!({ "execute": c }));
        let _ = r.read_line(&mut l);
    }
}

/// The virtual machine this belongs to, as "run-vm.sh" started it.
fn machine() -> Option<i32> {
    std::env::var("SIENNA_VM").ok()?.parse().ok().filter(|p| *p > 1)
}

/// Whether that machine is still on. Never true for a newer one.
fn is_on(pid: i32) -> bool {
    std::fs::read(format!("/proc/{pid}/cmdline")).is_ok_and(|c| c.starts_with(b"qemu-system") || c.windows(12).any(|w| w == b"qemu-system-"))
}

fn power_down() {
    qmp("system_powerdown");
    let Some(vm) = machine() else {
        std::thread::sleep(Duration::from_secs(25));
        std::process::exit(0);
    };
    // Saving things can take a while. Only after that is it switched off hard,
    // and only this machine: a new one may be starting already.
    let start = Instant::now();
    while is_on(vm) && start.elapsed() < Duration::from_secs(45) {
        std::thread::sleep(Duration::from_millis(100));
    }
    if is_on(vm) {
        unsafe { libc::kill(vm, libc::SIGTERM) };
    }
    std::process::exit(0);
}
