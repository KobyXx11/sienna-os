//! Where finished frames go: a real screen through the kernel's display
//! driver, or nowhere (for tests, which read frames back as pictures).

use crate::rend::{Offscreen, Output, Rend};
use crate::render::Elem;
use crate::state::Sienna;
use sienna_kit::Settings;
use smithay::{
    backend::{
        drm::{DrmDevice, DrmDeviceFd, DrmEvent, DrmEventTime},
        input::InputEvent,
        libinput::{LibinputInputBackend, LibinputSessionInterface},
        session::{libseat::LibSeatSession, Event as SessionEvent, Session},
        udev,
    },
    reexports::{
        calloop::LoopHandle,
        drm::control::{connector, Device as ControlDevice, Mode as DrmMode, ModeTypeFlags},
        input::Libinput,
        rustix::fs::OFlags,
    },
    utils::DeviceFd,
};
use std::{error::Error, path::PathBuf, time::{Duration, Instant}};

pub enum Backend {
    Screen(Box<Screen>),
    Offscreen(Box<Offscreen>),
}

pub struct Screen {
    out: Output,
    session: LibSeatSession,
    drm: DrmDevice,
    /// The graphics card's number, which apps need to use the same one.
    pub card: Option<u64>,
    connector: connector::Handle,
    modes: Vec<DrmMode>,
    mode: DrmMode,
    libinput: Libinput,
    devices: Vec<smithay::reexports::input::Device>,
    /// A frame is on its way to the screen.
    pending: bool,
    queued: Option<Instant>,
    log: Option<FrameLog>,
    pub active: bool,
}

/// Notes how long frames take, once a second, when SIENNA_FRAMELOG names a file.
struct FrameLog {
    path: PathBuf,
    since: Instant,
    drawn: Vec<f64>,
    flips: Vec<f64>,
}

impl Backend {
    pub fn renderer(&mut self) -> &mut Rend {
        match self {
            Backend::Screen(s) => s.out.renderer(),
            Backend::Offscreen(o) => o.renderer(),
        }
    }
    pub fn size(&self) -> (i32, i32) {
        match self {
            Backend::Screen(s) => (s.mode.size().0 as i32, s.mode.size().1 as i32),
            Backend::Offscreen(o) => o.size(),
        }
    }
    /// False while the last frame is still on its way to the screen.
    pub fn ready(&self) -> bool {
        match self {
            Backend::Screen(s) => s.active && !s.pending,
            Backend::Offscreen(_) => true,
        }
    }
    pub fn active(&self) -> bool {
        match self {
            Backend::Screen(s) => s.active,
            Backend::Offscreen(_) => true,
        }
    }

    /// Draws a frame. True if it has something new to show.
    pub fn present(&mut self, elems: &[Elem]) -> bool {
        let done = match self {
            Backend::Screen(s) => s.out.draw(elems).inspect(|new| {
                if *new {
                    s.pending = true;
                    s.queued = Some(Instant::now());
                }
            }),
            Backend::Offscreen(o) => o.draw(elems).map(|()| true),
        };
        done.unwrap_or_else(|e| {
            eprintln!("sienna-shell: drawing a frame failed: {e}");
            false
        })
    }

    /// Time from one picture on the screen to the next.
    pub fn refresh(&self) -> Duration {
        let hz = match self {
            Backend::Screen(s) => s.mode.vrefresh().clamp(20, 1000),
            Backend::Offscreen(_) => 60,
        };
        Duration::from_secs(1) / hz
    }

    pub fn vblank(&mut self) {
        if let Backend::Screen(s) = self {
            s.out.shown();
            s.pending = false;
            if let (Some(l), Some(q)) = (&mut s.log, s.queued) {
                l.flips.push(q.elapsed().as_secs_f64() * 1000.0);
            }
        }
    }
    /// Told how long each frame took to draw.
    pub fn drawn(&mut self, took: Duration, spent: [f64; 4]) {
        let Backend::Screen(s) = self else { return };
        let ms = took.as_secs_f64() * 1000.0;
        if let Some(l) = &mut s.log {
            l.drawn.push(ms);
            let t = l.since.elapsed().as_secs_f64();
            if t >= 1.0 {
                let mid = |v: &mut Vec<f64>| {
                    v.sort_by(f64::total_cmp);
                    (v.get(v.len() / 2).copied().unwrap_or(0.0), v.get(v.len() * 9 / 10).copied().unwrap_or(0.0))
                };
                let (n, d, f) = (l.drawn.len() as f64 / t, mid(&mut l.drawn), mid(&mut l.flips));
                if let Ok(mut o) = std::fs::OpenOptions::new().create(true).append(true).open(&l.path) {
                    use std::io::Write;
                    let _ = writeln!(o, "{n:.0} fps, drawing {:.1} ms (slow ones {:.1}), shown after {:.1} ms (slow ones {:.1}); panels {:.1} scene {:.1} glass {:.1} picture {:.1}", d.0, d.1, f.0, f.1, spent[0], spent[1], spent[2], spent[3]);
                }
                (l.since, l.drawn, l.flips) = (Instant::now(), vec![], vec![]);
            }
        }
    }

    /// Sizes the screen can show, largest first.
    pub fn modes(&self) -> Vec<(u16, u16)> {
        match self {
            Backend::Screen(s) => {
                let mut v: Vec<(u16, u16)> = s.modes.iter().map(|m| m.size()).filter(|m| m.0 >= 1024 && m.1 >= 700).collect();
                v.sort_by_key(|m| std::cmp::Reverse(m.0 as u32 * m.1 as u32));
                v.dedup();
                v
            }
            Backend::Offscreen(o) => vec![(o.size().0 as u16, o.size().1 as u16)],
        }
    }
    pub fn set_mode(&mut self, want: Option<(u16, u16)>) -> (i32, i32) {
        if let Backend::Screen(s) = self {
            if let Some(m) = pick_mode(&s.modes, want) {
                if m != s.mode {
                    match s.out.use_mode(m) {
                        Ok(()) => s.mode = m,
                        Err(e) => eprintln!("sienna-shell: that screen size didn't work: {e}"),
                    }
                }
            }
        }
        self.size()
    }
    pub fn reset_scale(&mut self, _scale: f64) {
        match self {
            Backend::Screen(s) => s.out.redraw_all(),
            Backend::Offscreen(o) => o.redraw_all(),
        }
    }
    pub fn configure_input(&mut self, set: &Settings) {
        if let Backend::Screen(s) = self {
            for d in &mut s.devices {
                configure_device(d, set);
            }
        }
    }
    pub fn change_vt(&mut self, n: i32) {
        if let Backend::Screen(s) = self {
            let _ = s.session.change_vt(n);
        }
    }
    pub fn describe(&mut self) -> String {
        match self {
            Backend::Screen(s) => s.out.name(),
            Backend::Offscreen(o) => o.name(),
        }
    }
}

fn pick_mode(modes: &[DrmMode], want: Option<(u16, u16)>) -> Option<DrmMode> {
    if let Some(w) = want {
        if let Some(m) = modes.iter().filter(|m| m.size() == w).max_by_key(|m| m.vrefresh()) {
            return Some(*m);
        }
    }
    modes.iter().find(|m| m.mode_type().contains(ModeTypeFlags::PREFERRED)).or(modes.first()).copied()
}

fn configure_device(d: &mut smithay::reexports::input::Device, s: &Settings) {
    let _ = d.config_accel_set_speed(s.pointer_speed.clamp(-1.0, 1.0) as f64);
    if d.config_scroll_has_natural_scroll() {
        let _ = d.config_scroll_set_natural_scroll_enabled(s.natural_scroll);
    }
    if d.config_tap_finger_count() > 0 {
        let _ = d.config_tap_set_enabled(true);
    }
}

pub fn offscreen(w: i32, h: i32) -> Result<Backend, Box<dyn Error>> {
    Ok(Backend::Offscreen(Box::new(Offscreen::new(w, h)?)))
}

pub fn screen(lh: &LoopHandle<'static, Sienna>, set: &Settings) -> Result<Backend, Box<dyn Error>> {
    let (mut session, notifier) = LibSeatSession::new()?;
    let seat = session.seat();
    let mut gpus: Vec<PathBuf> = udev::primary_gpu(&seat)?.into_iter().collect();
    for g in udev::all_gpus(&seat)? {
        if !gpus.contains(&g) {
            gpus.push(g);
        }
    }
    if gpus.is_empty() {
        gpus = std::fs::read_dir("/dev/dri")?.flatten().map(|e| e.path()).filter(|p| p.to_string_lossy().contains("card")).collect();
    }
    let mut last: Box<dyn Error> = "no graphics card found".into();
    for g in gpus {
        match open_gpu(&mut session, &g, lh, set) {
            Ok(mut s) => {
                let mut li = Libinput::new_with_udev(LibinputSessionInterface::from(session.clone()));
                li.udev_assign_seat(&seat).map_err(|_| "libinput: no seat")?;
                s.libinput = li.clone();
                lh.insert_source(LibinputInputBackend::new(li), |ev, _, st| {
                    match &ev {
                        InputEvent::DeviceAdded { device } => {
                            let mut d = device.clone();
                            configure_device(&mut d, &st.settings);
                            if let Some(Backend::Screen(s)) = &mut st.backend {
                                s.devices.push(d);
                            }
                        }
                        InputEvent::DeviceRemoved { device } => {
                            if let Some(Backend::Screen(s)) = &mut st.backend {
                                s.devices.retain(|d| d != device);
                            }
                        }
                        _ => {}
                    }
                    st.on_input(ev);
                })
                .map_err(|e| e.error)?;
                lh.insert_source(notifier, |ev, _, st| match ev {
                    SessionEvent::PauseSession => {
                        if let Some(Backend::Screen(s)) = &mut st.backend {
                            s.libinput.suspend();
                            s.drm.pause();
                            s.active = false;
                        }
                    }
                    SessionEvent::ActivateSession => {
                        if let Some(Backend::Screen(s)) = &mut st.backend {
                            let _ = s.libinput.resume();
                            let _ = s.drm.activate(false);
                            s.out.woke();
                            s.active = true;
                            s.pending = false;
                        }
                        st.queue_redraw();
                    }
                })
                .map_err(|e| e.error)?;
                return Ok(Backend::Screen(Box::new(s)));
            }
            Err(e) => {
                eprintln!("sienna-shell: {}: {e}", g.display());
                last = e;
            }
        }
    }
    Err(last)
}

fn open_gpu(session: &mut LibSeatSession, path: &PathBuf, lh: &LoopHandle<'static, Sienna>, set: &Settings) -> Result<Screen, Box<dyn Error>> {
    let fd = session.open(path, OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOCTTY | OFlags::NONBLOCK)?;
    let fd = DrmDeviceFd::new(DeviceFd::from(fd));
    let (mut drm, notifier) = DrmDevice::new(fd, true)?;
    let res = drm.resource_handles()?;
    let mut found = None;
    for c in res.connectors() {
        let info = drm.get_connector(*c, true)?;
        if info.state() != connector::State::Connected || info.modes().is_empty() {
            continue;
        }
        let crtc = info
            .encoders()
            .iter()
            .filter_map(|e| drm.get_encoder(*e).ok())
            .flat_map(|e| res.filter_crtcs(e.possible_crtcs()))
            .next()
            .or_else(|| res.crtcs().first().copied());
        if let Some(crtc) = crtc {
            found = Some((*c, crtc, info.modes().to_vec()));
            break;
        }
    }
    let (connector, crtc, modes) = found.ok_or("no monitor is connected")?;
    let mode = pick_mode(&modes, set.resolution).ok_or("the monitor lists no modes")?;
    let out = Output::open(&mut drm, crtc, connector, mode)?;
    let card = smithay::reexports::rustix::fs::stat(path).ok().map(|s| s.st_rdev);
    lh.insert_source(notifier, |ev, meta, st| match ev {
        DrmEvent::VBlank(_) => {
            if let Some(b) = &mut st.backend {
                b.vblank();
            }
            let at = meta.as_ref().and_then(|m| match m.time {
                DrmEventTime::Monotonic(t) if !t.is_zero() => Some(t),
                _ => None,
            });
            st.frame_shown(at);
        }
        DrmEvent::Error(e) => eprintln!("sienna-shell: display error: {e}"),
    })
    .map_err(|e| e.error)?;
    let libinput = Libinput::new_with_udev(LibinputSessionInterface::from(session.clone()));
    Ok(Screen {
        out,
        session: session.clone(),
        drm,
        card,
        connector,
        modes,
        mode,
        libinput,
        devices: vec![],
        pending: false,
        queued: None,
        log: std::env::var_os("SIENNA_FRAMELOG").map(|p| FrameLog { path: p.into(), since: Instant::now(), drawn: vec![], flips: vec![] }),
        active: true,
    })
}

impl Screen {
    /// Looks for new screen sizes, which appear when the VM window is resized.
    pub fn rescan(&mut self) -> bool {
        if let Ok(i) = self.drm.get_connector(self.connector, true) {
            if i.modes() != self.modes.as_slice() {
                self.modes = i.modes().to_vec();
                return true;
            }
        }
        false
    }
}
