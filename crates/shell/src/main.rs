//! sienna-shell: the Sienna desktop.
//!
//!   sienna-shell                      run on the screen (from a login session)
//!   sienna-shell --offscreen 1440x900 run without a screen, for tests

mod backend;
mod control_socket;
mod cursors;
mod frame;
#[cfg(feature = "gpu")]
mod gpu;
mod host;
mod incoming;
mod input;
mod protocol;
mod rend;
mod render;
mod shell;
#[cfg(not(feature = "gpu"))]
mod soft;
mod state;
mod system;
mod windows;

use smithay::reexports::{
    calloop::{channel, generic::Generic, EventLoop, Interest, Mode, PostAction},
    wayland_server::Display,
};
use smithay::wayland::socket::ListeningSocketSource;
use state::{ClientState, Sienna};
use std::sync::Arc;
use std::time::{Duration, Instant};

const FRAME: Duration = Duration::from_micros(16_400);

fn main() {
    let off = std::env::args().any(|a| a == "--offscreen");
    if !off {
        pick_build();
    }
    if let Err(e) = run() {
        eprintln!("sienna-shell: {e}");
        if cfg!(feature = "gpu") && !off {
            become_other("sienna-shell");
        }
        std::process::exit(1);
    }
}

/// Screens that belong to a virtual machine, or to no driver in particular.
pub fn virtual_screen(driver: &str) -> bool {
    ["virtio", "hyperv", "qxl", "bochs", "vbox", "vmwgfx", "simple", "cirrus", "udl", "vkms", "vgem"].iter().any(|v| driver.contains(v))
}

/// The drivers of the screens this computer has right now.
fn screens() -> Vec<String> {
    let mut v = vec![];
    for e in std::fs::read_dir("/sys/class/drm").into_iter().flatten().flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if n.starts_with("card") && !n.contains('-') {
            let d = std::fs::read_link(e.path().join("device/driver")).ok();
            v.push(d.and_then(|d| Some(d.file_name()?.to_string_lossy().into_owned())).unwrap_or_default());
        }
    }
    v
}

/// Notes that the graphics card's build was tried, so a driver that crashes
/// can't keep the desktop from starting.
fn tries() -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").unwrap_or("/tmp".into())).join("sienna-gpu-tries")
}

/// On a PC with a real graphics card, the build that uses it takes over.
fn pick_build() {
    if cfg!(feature = "gpu") || std::env::var_os("SIENNA_SOFT").is_some() {
        return;
    }
    // The real driver can take a few seconds to replace the plain one that
    // shows the start-up picture.
    let start = Instant::now();
    let real = loop {
        let s = screens();
        if s.iter().any(|d| !d.is_empty() && !virtual_screen(d)) {
            break true;
        }
        let waiting = s.is_empty() || s.iter().all(|d| d.is_empty() || d.contains("simple"));
        if !waiting || start.elapsed() > Duration::from_secs(8) {
            break false;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let n: u32 = std::fs::read_to_string(tries()).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
    let force = std::env::var_os("SIENNA_FORCE_GPU").is_some();
    if (real || force) && n < 2 {
        let _ = std::fs::write(tries(), (n + 1).to_string());
        become_other("sienna-shell-gpu");
    }
}

/// Runs the other build in place of this one. Returns only if it can't.
fn become_other(name: &str) {
    use std::os::unix::process::CommandExt;
    let path = std::env::current_exe().ok().and_then(|p| Some(p.parent()?.join(name))).filter(|p| p.exists());
    if let Some(p) = path {
        let mut c = std::process::Command::new(p);
        if name == "sienna-shell" {
            c.env("SIENNA_SOFT", "1");
        }
        eprintln!("sienna-shell: couldn't change to {name}: {}", c.args(std::env::args().skip(1)).exec());
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let off = args.iter().position(|a| a == "--offscreen").and_then(|i| args.get(i + 1)).map(|s| {
        let (w, h) = s.split_once('x').unwrap_or(("1440", "900"));
        (w.parse().unwrap_or(1440), h.parse().unwrap_or(900))
    });
    let mut lp: EventLoop<'static, Sienna> = EventLoop::try_new()?;
    let lh = lp.handle();
    let display: Display<Sienna> = Display::new()?;
    let dh = display.handle();

    let settings = sienna_kit::Settings::load();
    let mut backend = match off {
        Some((w, h)) => backend::offscreen(w, h)?,
        None => backend::screen(&lh, &settings)?,
    };
    let mut st = Sienna::new(dh.clone(), lh.clone(), backend.size());
    println!("sienna-shell: {}x{} on {}", backend.size().0, backend.size().1, backend.describe());

    let card = match &backend {
        backend::Backend::Screen(s) => s.card,
        _ => None,
    };
    st.backend = Some(backend);
    rend::share(&mut st, card);

    let sock = ListeningSocketSource::new_auto()?;
    let name = sock.socket_name().to_string_lossy().into_owned();
    lh.insert_source(sock, |c, _, st| {
        if let Err(e) = st.dh.insert_client(c, Arc::new(ClientState::default())) {
            eprintln!("sienna-shell: an app couldn't connect: {e}");
        }
    })
    .map_err(|e| e.error)?;
    lh.insert_source(Generic::new(display, Interest::READ, Mode::Level), |_, d, st| {
        // The display lives as long as the event loop does.
        unsafe { d.get_mut().dispatch_clients(st)? };
        Ok(PostAction::Continue)
    })
    .map_err(|e| e.error)?;

    std::env::set_var("WAYLAND_DISPLAY", &name);
    std::env::set_var("XDG_CURRENT_DESKTOP", "Sienna");
    std::env::set_var("XDG_SESSION_TYPE", "wayland");
    std::env::set_var("MOZ_ENABLE_WAYLAND", "1");
    std::env::set_var("ELECTRON_OZONE_PLATFORM_HINT", "auto");
    std::env::set_var("QT_QPA_PLATFORM", "wayland;xcb");
    std::env::set_var("QT_WAYLAND_DISABLE_WINDOWDECORATION", "1");
    std::env::set_var("_JAVA_AWT_WM_NONREPARENTING", "1");
    if off.is_none() && !cfg!(feature = "gpu") {
        // Zed asks about the missing graphics card every time otherwise.
        std::env::set_var("ZED_ALLOW_EMULATED_GPU", "1");
    }
    println!("sienna-shell: apps connect to {name}");

    let (tx, rx) = channel::channel();
    st.tell = Some(tx.clone());
    if off.is_none() {
        incoming::listen(tx.clone());
    }
    system::serve_notifications(tx);
    lh.insert_source(rx, |ev, _, st| {
        if let channel::Event::Msg(m) = ev {
            match m {
                system::BusMsg::Notify { title, body, icon, app, id } => {
                    if let Some(old) = st.bus_notes.remove(&id) {
                        st.ui.notes.dismiss(old);
                    }
                    let n = st.notify(&title, &body, &icon, &app);
                    st.bus_notes.insert(id, n);
                }
                system::BusMsg::Note { title, body, icon } => {
                    st.notify(&title, &body, &icon, "");
                }
                system::BusMsg::Refresh => st.refresh_desktop(),
                system::BusMsg::Running(v) => st.running_now(v),
                system::BusMsg::Incoming(k) => st.show_osd("download", k),
                system::BusMsg::Arrived { files, x, y } => st.outside_drop(files, x, y),
                system::BusMsg::Close(id) => {
                    if let Some(n) = st.bus_notes.remove(&id) {
                        st.ui.notes.dismiss(n);
                        st.queue_redraw();
                    }
                }
            }
        }
    })
    .map_err(|e| e.error)?;
    if let Ok(p) = std::env::var("SIENNA_CONTROL") {
        control_socket::listen(&p, &lh)?;
    }

    if off.is_none() {
        host::connect(&lh);
    }
    system::apply_theme(&st.settings);
    system::set_volume(st.settings.volume, st.settings.muted);
    if off.is_none() {
        let _ = sienna_kit::apps::spawn_str(&["sienna-session", &name]);
    }

    if let Ok(why) = std::fs::read_to_string("/run/sienna/files-missing") {
        st.notify("Your files aren't here right now", &format!("They're on Sienna's extra drive. {} Nothing on it is lost.", why.trim()), "sienna-files", "sienna-settings:storage");
        // This one stays until it's clicked.
        if let Some(b) = st.ui.notes.banners.last_mut() {
            b.until += Duration::from_secs(24 * 3600);
        }
    }
    // On a real PC, point to Wi-Fi if there's no connection after a while.
    let mut offline = system::on_pc().then(|| Instant::now() + Duration::from_secs(20));
    // Looks for a newer Sienna now and then. The first time also tells the
    // system that this version starts and stays up.
    let mut look = off.is_none().then(|| Instant::now() + Duration::from_secs(45));
    let (mut check, mut slow) = (Instant::now(), Instant::now());
    st.refresh_desktop();
    while !st.stop {
        let now = Instant::now();
        let ready = st.backend.as_ref().is_some_and(|b| b.ready());
        let mut wait = Duration::from_millis(if st.host.as_ref().and_then(|h| h.until).is_some_and(|t| t > now) { 100 } else { 500 });
        if st.redraw && ready {
            wait = (st.last_frame + FRAME).saturating_duration_since(now);
        }
        if let Some(t) = st.next_wake() {
            let t = t.max(st.last_frame + FRAME);
            wait = wait.min(t.saturating_duration_since(now));
        }
        lp.dispatch(Some(wait), &mut st)?;

        let now = Instant::now();
        if now - check > Duration::from_millis(300) {
            check = now;
            // On an idle desktop nothing else would notice a new minute.
            if shell::bar::clock_text(&st.settings) != st.ui.bar.clock {
                st.ui.bar.dirty = true;
                st.queue_redraw();
            }
            st.check_settings();
            st.check_running();
            st.idle_check();
        }
        // The window was just resized: look for the new screen size often.
        if st.host.as_ref().and_then(|h| h.until).is_some_and(|t| t > now) && now - st.scanned > Duration::from_millis(120) {
            st.scanned = now;
            st.rescan_screen();
        }
        if now - slow > Duration::from_millis(1200) {
            slow = now;
            if offline.is_some_and(|t| now > t) {
                offline = None;
                if system::network() == system::Net::Off {
                    st.notify("Not connected to the internet", "Choose your Wi-Fi in System Settings, under Network.", "sienna-settings", "sienna-settings");
                }
            }
            if look.is_some_and(|t| now > t) {
                look = Some(now + Duration::from_secs(3 * 3600));
                let _ = sienna_kit::apps::spawn_str(&["sienna-apps", "update", "--watch"]);
            }
            if cfg!(feature = "gpu") && now - st.start > Duration::from_secs(15) {
                let _ = std::fs::remove_file(tries());
            }
            st.refresh_desktop();
            st.refresh_apps();
            st.rescan_screen();
        }
        if st.next_wake().is_some_and(|t| t <= now) {
            st.redraw = true;
        }
        let ready = st.backend.as_ref().is_some_and(|b| b.ready());
        if st.redraw && ready && now - st.last_frame >= FRAME - Duration::from_millis(1) {
            st.frame();
        }
        st.popups.cleanup();
        let _ = st.dh.flush_clients();
    }
    Ok(())
}

impl Sienna {
    /// Notices newly installed or removed apps.
    fn refresh_apps(&mut self) {
        let m = ["/usr/share/applications", "/usr/local/share/applications", "/var/lib/flatpak/exports/share/applications"]
            .iter()
            .map(|p| p.to_string())
            .chain(["applications", "applications/wine/Programs"].iter().map(|p| sienna_kit::files::home().join(".local/share").join(p).to_string_lossy().into_owned()))
            .map(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
            .collect::<Vec<_>>();
        if m != self.apps_seen {
            let first = self.apps_seen.is_empty();
            self.apps_seen = m;
            if !first {
                self.apps = sienna_kit::apps::all();
                for i in 0..self.wins.len() {
                    self.wins[i].app = sienna_kit::apps::match_window(&self.apps, &self.wins[i].app_id).cloned();
                }
                self.ui.dock.items_dirty = true;
                self.ui.dock.dirty = true;
                self.queue_redraw();
            }
        }
    }
    fn rescan_screen(&mut self) {
        if let Some(backend::Backend::Screen(s)) = &mut self.backend {
            if s.rescan() && self.settings.resolution.is_none() {
                self.adopt_screen_size();
            }
        }
    }
    fn idle_check(&mut self) {
        let m = self.settings.lock_minutes;
        self.inhibitors.retain(|s| smithay::reexports::wayland_server::Resource::is_alive(s));
        if m > 0 && self.inhibitors.is_empty() && self.ui.lock.is_none() && self.last_input.elapsed() > Duration::from_secs(m as u64 * 60) {
            self.lock();
        }
    }
}
