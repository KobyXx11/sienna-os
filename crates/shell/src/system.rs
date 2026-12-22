//! Small bits of system information and settings, through /sys, /proc and
//! the usual command-line tools.

use sienna_kit::Settings;
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Net {
    Off,
    Wired,
    Wifi,
}

fn read(p: &str) -> Option<String> {
    std::fs::read_to_string(p).ok().map(|s| s.trim().to_string())
}

pub fn network() -> Net {
    static LAST: Mutex<Option<(Instant, Net)>> = Mutex::new(None);
    let mut l = LAST.lock().unwrap();
    if let Some((t, n)) = *l {
        if t.elapsed() < Duration::from_secs(3) {
            return n;
        }
    }
    let mut n = Net::Off;
    for e in std::fs::read_dir("/sys/class/net").into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let p = format!("/sys/class/net/{name}");
        if name == "lo" || read(&format!("{p}/operstate")).as_deref() != Some("up") {
            continue;
        }
        if std::path::Path::new(&format!("{p}/wireless")).exists() {
            n = Net::Wifi;
        } else if n == Net::Off {
            n = Net::Wired;
        }
    }
    *l = Some((Instant::now(), n));
    n
}

/// Charge in percent, and whether it's plugged in. None without a battery.
pub fn battery() -> Option<(u32, bool)> {
    for e in std::fs::read_dir("/sys/class/power_supply").ok()?.flatten() {
        let p = e.path().to_string_lossy().into_owned();
        // Wireless mice and keyboards have batteries too; those say "Device".
        if read(&format!("{p}/type")).as_deref() == Some("Battery") && read(&format!("{p}/scope")).as_deref() != Some("Device") {
            let c = read(&format!("{p}/capacity"))?.parse().ok()?;
            let s = read(&format!("{p}/status")).unwrap_or_default();
            return Some((c, s == "Charging" || s == "Full"));
        }
    }
    None
}

fn quiet(cmd: &str, args: &[&str]) {
    let (c, a): (String, Vec<String>) = (cmd.into(), args.iter().map(|s| s.to_string()).collect());
    std::thread::spawn(move || {
        let _ = Command::new(c).args(a).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    });
}

pub fn set_volume(v: u32, muted: bool) {
    let v = format!("{}%", v.min(100));
    quiet("sh", &["-c", "for i in 1 2 3 4 5 6 7 8 9 10 11 12; do wpctl set-volume @DEFAULT_AUDIO_SINK@ \"$0\" && break; sleep 0.5; done; wpctl set-mute @DEFAULT_AUDIO_SINK@ \"$1\"", &v, if muted { "1" } else { "0" }]);
}

/// Tells other apps (GTK, Qt, Firefox) about light or dark mode, and to put
/// their window buttons on the left.
/// True when Sienna runs directly on a PC instead of in a window on Windows.
pub fn on_pc() -> bool {
    std::path::Path::new("/run/sienna-pc").exists()
}

pub fn apply_theme(s: &Settings) {
    let i = "org.gnome.desktop.interface";
    let script = r#"
gsettings set $1 color-scheme "$2"
gsettings set $1 gtk-theme "$3"
gsettings set $1 font-name "Inter Variable 10"
gsettings set $1 monospace-font-name "JetBrains Mono 10"
gsettings set $1 accent-color "$4"
gsettings set org.gnome.desktop.wm.preferences button-layout "close,minimize,maximize:"
"#;
    let accent = match s.accent.as_str() {
        "Purple" => "purple",
        "Pink" => "pink",
        "Red" => "red",
        "Orange" | "Sienna" => "orange",
        "Yellow" => "yellow",
        "Green" => "green",
        "Graphite" => "slate",
        _ => "blue",
    };
    let (c, t) = if s.dark { ("prefer-dark", "Adwaita-dark") } else { ("prefer-light", "Adwaita") };
    quiet("sh", &["-c", script, "theme", i, c, t, accent]);
}

pub fn about() -> Vec<(String, String)> {
    let cpu = read("/proc/cpuinfo")
        .and_then(|s| s.lines().find(|l| l.starts_with("model name")).and_then(|l| l.split(": ").nth(1)).map(String::from))
        .unwrap_or_else(|| "Unknown".into());
    let mem = read("/proc/meminfo")
        .and_then(|s| s.lines().next().and_then(|l| l.split_whitespace().nth(1)).and_then(|k| k.parse::<f64>().ok()))
        .map(|k| format!("{:.1} GB", k / 1024.0 / 1024.0))
        .unwrap_or_default();
    let kernel = read("/proc/sys/kernel/osrelease").map(|k| format!("Linux {}", k.split('-').next().unwrap_or(&k))).unwrap_or_default();
    vec![
        ("Processor".into(), cpu.replace("(R)", "").replace("(TM)", "").replace(" CPU", "")),
        ("Memory".into(), mem),
        ("Kernel".into(), kernel),
    ]
}

fn user() -> String {
    std::env::var("USER").ok().filter(|u| !u.is_empty()).unwrap_or_else(|| "sienna".into())
}

fn chkpwd(p: &str) -> bool {
    // The same helper PAM uses to check a user's own password.
    let c = Command::new("unix_chkpwd").arg(user()).arg("nullok").stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    let Ok(mut c) = c else { return false };
    if let Some(mut i) = c.stdin.take() {
        let mut b = p.as_bytes().to_vec();
        b.push(0);
        let _ = i.write_all(&b);
    }
    c.wait().is_ok_and(|s| s.success())
}

pub fn has_password() -> bool {
    !chkpwd("")
}
pub fn check_password(p: &str) -> bool {
    let ok = chkpwd(p);
    if !ok {
        std::thread::sleep(Duration::from_millis(600));
    }
    ok
}

// ------------------------------------------------ notifications over D-Bus

pub enum BusMsg {
    Notify { title: String, body: String, icon: String, app: String, id: u32 },
    Close(u32),
    /// From one of the desktop's own background jobs.
    Note { title: String, body: String, icon: String },
    /// Files on the desktop or in the Bin may have changed.
    Refresh,
    /// How much of what's coming from Windows is here, and then all of it.
    Incoming(f32),
    Arrived { files: Vec<std::path::PathBuf>, x: f32, y: f32 },
    /// The apps that have a process.
    Running(Vec<crate::shell::running::Procs>),
}

struct Server {
    tx: smithay::reexports::calloop::channel::Sender<BusMsg>,
    next: u32,
}

#[zbus::interface(name = "org.freedesktop.Notifications")]
impl Server {
    #[allow(clippy::too_many_arguments)]
    fn notify(
        &mut self,
        app_name: String,
        replaces_id: u32,
        app_icon: String,
        summary: String,
        body: String,
        _actions: Vec<String>,
        hints: std::collections::HashMap<String, zbus::zvariant::OwnedValue>,
        _expire_timeout: i32,
    ) -> u32 {
        let id = if replaces_id > 0 {
            replaces_id
        } else {
            self.next += 1;
            self.next
        };
        let desktop = hints.get("desktop-entry").and_then(|v| <&str>::try_from(v).ok()).unwrap_or("").to_string();
        let icon = if !app_icon.is_empty() { app_icon.trim_start_matches("file://").to_string() } else if !desktop.is_empty() { desktop.clone() } else { app_name.to_lowercase() };
        let _ = self.tx.send(BusMsg::Notify { title: summary, body: strip_markup(&body), icon, app: desktop, id });
        id
    }
    fn close_notification(&mut self, id: u32) {
        let _ = self.tx.send(BusMsg::Close(id));
    }
    fn get_capabilities(&self) -> Vec<String> {
        vec!["body".into(), "persistence".into()]
    }
    fn get_server_information(&self) -> (String, String, String, String) {
        ("Sienna".into(), "Sienna".into(), "1.0".into(), "1.2".into())
    }
}

fn strip_markup(s: &str) -> String {
    let mut out = String::new();
    let mut tag = false;
    for c in s.chars() {
        match c {
            '<' => tag = true,
            '>' if tag => tag = false,
            c if !tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&amp;", "&")
}

/// Answers other apps' notification requests from a background thread.
pub fn serve_notifications(tx: smithay::reexports::calloop::channel::Sender<BusMsg>) {
    std::thread::spawn(move || {
        let made = zbus::blocking::connection::Builder::session()
            .and_then(|b| b.name("org.freedesktop.Notifications"))
            .and_then(|b| b.serve_at("/org/freedesktop/Notifications", Server { tx, next: 1000 }))
            .and_then(|b| b.build());
        match made {
            Ok(_keep) => loop {
                std::thread::park();
            },
            Err(e) => eprintln!("sienna-shell: notifications from other apps are off: {e}"),
        }
    });
}
