//! Deleting apps. Works out where an app came from, asks once, and takes it off
//! again. The Dock, Launchpad, the Bin and the App Store all open this with
//! `sienna-apps delete ID`, so it only has to be right in one place.
//! `sienna-apps delete ID --yes [--data]` does it without the window.

use crate::{sys, Res};
use serde_json::json;
use sienna_kit::{apps, apps::AppInfo, client, files, icons, text, Align, Cmd, Look, Rect, Settings, Sym, TextStyle, Ui};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

const LOCAL: &str = "/var/lib/pacman/local";
/// The packages Sienna itself is made of.
const KEEP: &str = "/usr/share/sienna/keep.txt";

#[derive(Clone, Debug, PartialEq)]
pub enum From {
    /// Built in, or belonging to something Sienna can't do without.
    Sienna,
    /// Another app stops working without it.
    NeededBy(String),
    Store { pkg: String, others: Vec<String> },
    /// A Windows program: its name in Wine's list, and the folder it's in.
    Windows { key: Option<String>, dir: Option<PathBuf> },
    Steam(String),
    Claude,
    /// Only an icon: a website's app, or something somebody made.
    Icon,
}

impl From {
    pub fn label(&self) -> &'static str {
        match self {
            From::Sienna => "Part of Sienna",
            From::NeededBy(_) | From::Store { .. } => "From the App Store",
            From::Windows { .. } => "Windows program",
            From::Steam(_) => "Steam game",
            From::Claude => "From claude.ai",
            From::Icon => "Shortcut",
        }
    }
}

// ------------------------------------------------- which package is it from?

/// Every installed package, with the folder pacman keeps its details in.
pub fn packages() -> Vec<(String, PathBuf)> {
    // The folders are called name-version-release.
    let rd = std::fs::read_dir(LOCAL).into_iter().flatten().flatten();
    rd.filter_map(|e| Some((e.file_name().to_string_lossy().rsplitn(3, '-').nth(2)?.to_string(), e.path()))).collect()
}

/// The apps each package put in the menu.
pub fn owners() -> Vec<(String, PathBuf)> {
    let mut out = vec![];
    for (name, dir) in packages() {
        let Ok(t) = std::fs::read_to_string(dir.join("files")) else { continue };
        out.extend(t.lines().filter(|l| l.starts_with("usr/share/applications/") && l.ends_with(".desktop")).map(|l| (name.clone(), Path::new("/").join(l))));
    }
    out
}

fn kept(pkg: &str) -> bool {
    std::fs::read_to_string(KEEP).unwrap_or_default().lines().any(|l| l.trim() == pkg)
}

/// What else would stop working: packages that need this one.
fn needed_by(pkg: &str) -> Vec<String> {
    let o = Command::new("pacman").args(["-Qi", "--", pkg]).env("LC_ALL", "C").stderr(Stdio::null()).output();
    let t = o.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    let l = t.lines().find(|l| l.starts_with("Required By")).and_then(|l| l.split_once(':')).map_or("", |x| x.1);
    l.split_whitespace().filter(|w| *w != "None").map(String::from).collect()
}

pub fn package_size(dir: &Path) -> u64 {
    let t = std::fs::read_to_string(dir.join("desc")).unwrap_or_default();
    let mut it = t.lines().skip_while(|l| *l != "%SIZE%");
    it.nth(1).and_then(|s| s.parse().ok()).unwrap_or(0)
}

// ---------------------------------------------------------- Windows programs

fn prefix() -> PathBuf {
    std::env::var("WINEPREFIX").map(PathBuf::from).unwrap_or_else(|_| files::home().join(".wine"))
}

/// `C:\Program Files\App` as a folder here. Windows doesn't mind about capitals.
fn unix(win: &str) -> Option<PathBuf> {
    let w = win.trim().trim_matches('"');
    let rest = w.get(3..).filter(|_| w[..3].eq_ignore_ascii_case("c:\\") || w[..3].eq_ignore_ascii_case("c:/"))?;
    let mut p = prefix().join("drive_c");
    for part in rest.split(['\\', '/']).filter(|s| !s.is_empty()) {
        if part == ".." {
            return None;
        }
        let same = p.join(part);
        p = if same.exists() {
            same
        } else {
            let mut rd = std::fs::read_dir(&p).into_iter().flatten().flatten();
            rd.find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(part)).map_or(same, |e| e.path())
        };
    }
    Some(p)
}

/// The program at the start of a command line, or before an icon's number.
fn program(cmd: &str) -> &str {
    let c = cmd.trim();
    if let Some(r) = c.strip_prefix('"') {
        return r.split('"').next().unwrap_or(r);
    }
    match c.to_ascii_lowercase().find(".exe") {
        Some(i) => &c[..i + 4],
        None => c.rsplit_once(',').map_or(c, |x| x.0),
    }
}

/// A folder that belongs to one program, not to Windows or everybody.
fn own_folder(p: &Path) -> bool {
    let c = prefix().join("drive_c");
    let Ok(r) = p.strip_prefix(&c) else { return false };
    let v: Vec<String> = r.iter().map(|s| s.to_string_lossy().to_lowercase()).collect();
    let v: Vec<&str> = v.iter().map(|s| s.as_str()).collect();
    match v.as_slice() {
        [] | ["windows" | "programdata" | "users" | "program files" | "program files (x86)" | "proton_shortcuts"] | ["windows", ..] => false,
        ["program files" | "program files (x86)", "common files" | "internet explorer" | "windows media player" | "windows nt"] => false,
        ["programdata", "microsoft", ..] => false,
        ["users", _] | ["users", _, _] => false,
        ["users", _, "appdata", _] | ["users", _, "appdata", "local", "programs" | "microsoft" | "temp"] | ["users", _, "appdata", _, "microsoft", ..] => false,
        _ => true,
    }
}

/// The program a Windows shortcut (.lnk) opens.
fn lnk_target(b: &[u8]) -> Option<String> {
    let u16at = |o: usize| Some(u16::from_le_bytes(b.get(o..o + 2)?.try_into().ok()?) as usize);
    let u32at = |o: usize| Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?) as usize);
    if u32at(0)? != 0x4c {
        return None;
    }
    let flags = u32at(0x14)?;
    let mut o = 0x4c;
    if flags & 1 != 0 {
        o += 2 + u16at(o)?;
    }
    if flags & 2 == 0 || u32at(o + 8)? & 1 == 0 {
        return None;
    }
    let bytes = |at: usize| b.get(at..).map(|s| s.iter().take_while(|c| **c != 0).copied().collect::<Vec<u8>>());
    if u32at(o + 4)? >= 0x24 {
        let at = o + u32at(o + 0x1c)?;
        let v: Vec<u16> = b.get(at..)?.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|c| *c != 0).collect();
        return Some(String::from_utf16_lossy(&v));
    }
    let mut s = bytes(o + u32at(o + 16)?)?;
    s.extend(bytes(o + u32at(o + 24)?).unwrap_or_default());
    Some(String::from_utf8_lossy(&s).into_owned())
}

/// The file a menu entry for a Windows program starts.
fn target(a: &AppInfo) -> Option<PathBuf> {
    let cmd = apps::split_command(&a.exec);
    let last = cmd.iter().rev().find(|c| {
        let l = c.to_lowercase();
        l.ends_with(".lnk") || l.ends_with(".exe")
    })?;
    let p = unix(last).or_else(|| Some(PathBuf::from(last)).filter(|p| p.is_absolute()))?;
    if !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk")) {
        return Some(p);
    }
    unix(&lnk_target(&std::fs::read(&p).ok()?)?)
}

#[derive(Debug, Default, Clone, PartialEq)]
struct Uninstaller {
    key: String,
    name: String,
    /// Folders its entry mentions.
    at: Vec<PathBuf>,
}

/// Undoes how Wine writes text in its registry files.
fn unescape(s: &str) -> String {
    let mut out: Vec<u16> = vec![];
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.extend(c.encode_utf16(&mut [0; 2]).iter());
            continue;
        }
        match it.next() {
            Some('x') => {
                let mut v = 0u32;
                for _ in 0..4 {
                    let Some(d) = it.peek().and_then(|c| c.to_digit(16)) else { break };
                    v = v * 16 + d;
                    it.next();
                }
                out.push(v as u16);
            }
            Some('n') => out.push(b'\n' as u16),
            Some('r') => out.push(b'\r' as u16),
            Some('t') => out.push(b'\t' as u16),
            Some('0') => {}
            Some(c) => out.extend(c.encode_utf16(&mut [0; 2]).iter()),
            None => {}
        }
    }
    String::from_utf16_lossy(&out)
}

/// Reads the list behind "Remove Programs" from one of Wine's registry files.
fn uninstallers_in(text: &str) -> Vec<Uninstaller> {
    const AT: &str = "\\currentversion\\uninstall\\";
    let mut out: Vec<Uninstaller> = vec![];
    let mut on = false;
    for l in text.lines() {
        if let Some(k) = l.strip_prefix('[') {
            let k = unescape(k.rsplit_once(']').map_or(k, |x| x.0));
            let key = k.to_lowercase().find(AT).map(|i| k[i + AT.len()..].to_string()).filter(|k| !k.contains('\\'));
            on = key.is_some();
            out.extend(key.map(|key| Uninstaller { key, ..Default::default() }));
        } else if on && l.starts_with('"') {
            let Some((n, v)) = l[1..].split_once("\"=") else { continue };
            let v = v.trim_start_matches("str(2):").trim_start_matches("str(1):");
            let Some(v) = v.strip_prefix('"').map(|v| unescape(v.strip_suffix('"').unwrap_or(v))) else { continue };
            let u = out.last_mut().unwrap();
            match n.to_lowercase().as_str() {
                "displayname" => u.name = v,
                "installlocation" => u.at.extend(unix(&v)),
                "displayicon" | "uninstallstring" | "quietuninstallstring" => u.at.extend(unix(program(&v)).and_then(|p| p.parent().map(Path::to_path_buf))),
                _ => {}
            }
        }
    }
    out.retain(|u| !u.name.is_empty());
    out
}

fn uninstallers() -> Vec<Uninstaller> {
    ["system.reg", "user.reg"].iter().filter_map(|f| std::fs::read(prefix().join(f)).ok()).flat_map(|b| uninstallers_in(&String::from_utf8_lossy(&b))).collect()
}

fn plain(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(|c| c.to_lowercase()).collect()
}

/// Finds the uninstaller for a program: by its folder, or else by name.
fn uninstaller(list: &[Uninstaller], names: &[String], dir: Option<&Path>) -> Option<Uninstaller> {
    let near = |p: &PathBuf| own_folder(p) && dir.is_some_and(|d| d.starts_with(p) || p.starts_with(d));
    let named = |u: &&Uninstaller| names.iter().map(|n| plain(n)).any(|n| n.len() > 2 && plain(&u.name).starts_with(&n));
    let by_dir: Vec<&Uninstaller> = list.iter().filter(|u| u.at.iter().any(near)).collect();
    by_dir.iter().copied().find(named).or(by_dir.first().copied()).or_else(|| list.iter().find(named)).cloned()
}

// --------------------------------------------------------------- the plan

pub struct Plan {
    pub app: AppInfo,
    pub from: From,
    /// Settings and files of the app's own, that stay unless you say otherwise.
    data: Vec<PathBuf>,
    pkg_dir: Option<PathBuf>,
}

pub fn origin(a: &AppInfo, owners: &[(String, PathBuf)], all: &[AppInfo]) -> From {
    if a.builtin {
        return From::Sienna;
    }
    if a.id == "claude" {
        return From::Claude;
    }
    if let Some((pkg, _)) = owners.iter().find(|o| o.1 == a.path) {
        if kept(pkg) {
            return From::Sienna;
        }
        let others = all.iter().filter(|b| b.id != a.id && b.name != a.name && owners.iter().any(|o| o.0 == *pkg && o.1 == b.path)).map(|b| b.name.clone()).collect();
        return From::Store { pkg: pkg.clone(), others };
    }
    if a.path.starts_with("/usr") {
        return From::Sienna;
    }
    let cmd = apps::split_command(&a.exec);
    if let Some(id) = cmd.iter().find_map(|c| c.strip_prefix("steam://rungameid/")) {
        return From::Steam(id.into());
    }
    if cmd.iter().any(|c| c == "wine" || c.ends_with("/wine")) {
        let dir = Some(PathBuf::from(&a.dir)).filter(|d| !a.dir.is_empty() && d.is_dir()).and_then(|d| d.canonicalize().ok());
        let real = prefix().canonicalize().unwrap_or_else(|_| prefix());
        let dir = dir.and_then(|d| d.strip_prefix(&real).ok().map(|r| prefix().join(r)));
        let dir = dir.filter(|d| own_folder(d)).or_else(|| target(a).and_then(|t| t.parent().map(Path::to_path_buf))).filter(|d| own_folder(d) && d.is_dir());
        let mut names = vec![a.name.clone()];
        // Programs often sit in a menu folder with the real name.
        names.extend(a.path.parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).filter(|n| n != "Programs" && n != "Desktop"));
        let key = uninstaller(&uninstallers(), &names, dir.as_deref()).map(|u| u.key);
        return From::Windows { key, dir };
    }
    From::Icon
}

impl Plan {
    pub fn make(id: &str) -> Option<Plan> {
        let all = apps::all();
        // A shortcut on the desktop works too.
        let app = if id.starts_with('/') { apps::shortcut(Path::new(id)).map(|a| AppInfo { path: id.into(), ..a }) } else { all.iter().find(|a| a.id == id).cloned() }?;
        let mut from = origin(&app, &owners(), &all);
        let mut pkg_dir = None;
        let mut names = vec![app.id.clone(), app.wm_class.clone(), app.name.clone()];
        if let From::Store { pkg, .. } = &from {
            pkg_dir = packages().into_iter().find(|p| p.0 == *pkg).map(|p| p.1);
            names.push(pkg.clone());
            if let Some(n) = needed_by(pkg).first() {
                from = From::NeededBy(n.clone());
            }
        }
        let data = match &from {
            From::Store { .. } => data_of(&files::home(), &names),
            From::Claude => [".claude", ".claude.json"].iter().map(|n| files::home().join(n)).filter(|p| p.exists()).collect(),
            _ => vec![],
        };
        Some(Plan { app, from, data, pkg_dir })
    }
    /// Why it can't be deleted, if it can't.
    fn blocked(&self) -> Option<String> {
        match &self.from {
            From::Sienna if apps::NEEDED.contains(&self.app.id.as_str()) => Some("Sienna can't work without it.".into()),
            From::Sienna => Some("It's part of Sienna. You can take its icon away instead. To see it again, look under Installed in the App Store.".into()),
            From::NeededBy(n) => Some(format!("{n} needs it. Delete that first.")),
            _ => None,
        }
    }
    fn hideable(&self) -> bool {
        self.from == From::Sienna && !apps::NEEDED.contains(&self.app.id.as_str())
    }
    fn says(&self) -> String {
        match &self.from {
            From::Store { others, .. } if !others.is_empty() => format!("{} came with it and {} deleted too. You can get them again in the App Store.", list(others), if others.len() == 1 { "is" } else { "are" }),
            From::Store { .. } => "You can get it again in the App Store.".into(),
            From::Windows { key: Some(_), .. } => "It's a Windows program, so its own uninstaller does this. That opens next.".into(),
            From::Windows { dir: Some(d), .. } => format!("This Windows program has no uninstaller. Its folder, \u{201c}{}\u{201d}, goes to the Bin.", d.file_name().unwrap_or_default().to_string_lossy()),
            From::Windows { .. } | From::Icon => "This takes its icon away.".into(),
            From::Steam(_) => "Steam does this, and asks you once more.".into(),
            From::Claude => "You can get it again in the App Store.".into(),
            From::Sienna | From::NeededBy(_) => String::new(),
        }
    }

    /// Closes the app if it's open. Only programs that came with it.
    fn quit(&self) {
        let Some(d) = &self.pkg_dir else { return };
        let list = std::fs::read_to_string(d.join("files")).unwrap_or_default();
        let ours = |p: &str| p.starts_with('/') && list.lines().any(|l| l == &p[1..]);
        let running = || -> Vec<i32> {
            let rd = std::fs::read_dir("/proc").into_iter().flatten().flatten();
            rd.filter_map(|e| {
                let pid: i32 = e.file_name().to_str()?.parse().ok()?;
                let exe = std::fs::read_link(e.path().join("exe")).ok()?.to_string_lossy().into_owned();
                let cmd = std::fs::read(e.path().join("cmdline")).ok()?;
                let script = cmd.split(|b| *b == 0).nth(1).map(|s| String::from_utf8_lossy(s).into_owned()).unwrap_or_default();
                (ours(&exe) || ours(&script)).then_some(pid)
            })
            .collect()
        };
        for sig in [libc::SIGTERM, libc::SIGKILL] {
            let t = Instant::now();
            for p in running() {
                unsafe { libc::kill(p, sig) };
            }
            while !running().is_empty() && t.elapsed() < Duration::from_secs(4) {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }

    /// Takes the app away. `Ok(false)` means it was left alone after all.
    pub fn go(&self, data: bool, mut line: impl FnMut(&str)) -> Result<bool, String> {
        let mut gone = true;
        match &self.from {
            From::Sienna | From::NeededBy(_) => return Err(self.blocked().unwrap_or_default()),
            From::Store { pkg, .. } => {
                self.quit();
                sys::helper(json!({"op": "remove", "pkgs": [pkg]}), |_| line("Deleting…"))?;
            }
            From::Windows { key: Some(k), dir } => {
                let main = target(&self.app);
                let there = || main.as_ref().map_or_else(|| dir.as_ref().is_some_and(|d| d.exists()), |m| m.exists());
                let was = there();
                line("Its uninstaller is open…");
                let mut c = Command::new("wine");
                c.args(["uninstaller", "--remove", k]).env("WINEDEBUG", "-all").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
                c.status().map_err(|e| format!("Wine couldn't start: {e}"))?;
                // Many uninstallers carry on by themselves, in a copy.
                let t = Instant::now();
                while there() && uninstaller_open() && t.elapsed() < Duration::from_secs(1800) {
                    std::thread::sleep(Duration::from_millis(400));
                }
                gone = !was || !there();
            }
            From::Windows { dir: Some(d), .. } => files::trash(d)?,
            From::Steam(id) => {
                let game = files::home().join(format!(".local/share/Steam/steamapps/appmanifest_{id}.acf"));
                let was = game.exists();
                line("Steam is asking you…");
                apps::spawn_str(&["steam", &format!("steam://uninstall/{id}")]).map_err(|e| format!("Steam couldn't start: {e}"))?;
                let t = Instant::now();
                while game.exists() && t.elapsed() < Duration::from_secs(180) {
                    std::thread::sleep(Duration::from_millis(400));
                }
                gone = !was || !game.exists();
            }
            From::Claude => {
                let h = files::home();
                let _ = std::fs::remove_file(h.join(".local/bin/claude"));
                let d = h.join(".local/share/claude");
                if d.exists() {
                    std::fs::remove_dir_all(d).map_err(|e| e.to_string())?;
                }
            }
            From::Windows { .. } | From::Icon => {}
        }
        if !gone {
            return Ok(false);
        }
        self.tidy();
        if data {
            for p in &self.data {
                // What's in a cache folder is only ever a copy.
                if p.starts_with(files::home().join(".cache")) {
                    let _ = std::fs::remove_dir_all(p);
                } else if p.exists() || p.is_symlink() {
                    files::trash(p)?;
                }
            }
        }
        Ok(true)
    }

    /// Takes away icons that no longer lead anywhere, and the place in the Dock.
    fn tidy(&self) {
        let (a, home) = (&self.app, files::home());
        if !a.path.starts_with("/usr") && a.path.extension().is_some_and(|e| e == "desktop") {
            let _ = std::fs::remove_file(&a.path);
            if let Some(d) = a.path.parent().filter(|d| d.starts_with(home.join(".local/share/applications/wine/Programs"))) {
                let _ = std::fs::remove_dir(d); // Only works when it's empty.
            }
        }
        // The same program on the desktop, or once more in the menu.
        let twin = |b: &AppInfo| b.name == a.name && !b.path.starts_with("/usr") && (b.exec == a.exec || !a.dir.is_empty() && b.dir == a.dir);
        for e in std::fs::read_dir(home.join("Desktop")).into_iter().flatten().flatten() {
            let p = e.path();
            if apps::shortcut(&p).is_some_and(|b| twin(&AppInfo { path: p.clone(), ..b })) {
                let _ = std::fs::remove_file(&p);
                let _ = std::fs::remove_file(p.with_extension("lnk"));
            }
        }
        for b in apps::all().iter().filter(|b| twin(b)) {
            let _ = std::fs::remove_file(&b.path);
            if let Some(d) = b.path.parent().filter(|d| d.starts_with(home.join(".local/share/applications/wine/Programs"))) {
                let _ = std::fs::remove_dir(d);
            }
        }
        let id = a.id.clone();
        let claude = self.from == From::Claude;
        Settings::change(|s| {
            s.dock_pins.retain(|p| *p != id);
            if claude && !s.hidden_apps.contains(&id) {
                s.hidden_apps.push(id);
            }
        });
    }
}

/// Whether some uninstaller's window is still open.
fn uninstaller_open() -> bool {
    std::fs::read_dir("/proc").into_iter().flatten().flatten().any(|e| {
        let Ok(b) = std::fs::read(e.path().join("cmdline")) else { return false };
        let c = String::from_utf8_lossy(b.split(|x| *x == 0).next().unwrap_or(&[])).to_lowercase();
        let n = c.rsplit(['\\', '/']).next().unwrap_or("");
        n.ends_with(".exe") && (n.starts_with("un") || n.starts_with("au_") || n.contains("uninst") || n == "msiexec.exe" || n.contains("setup"))
    })
}

fn list(v: &[String]) -> String {
    match v {
        [] => String::new(),
        [a] => a.clone(),
        [a, b] => format!("{a} and {b}"),
        [a, b, r @ ..] => format!("{a}, {b} and {} more", r.len()),
    }
}

/// The folders an app keeps its settings in, going by its names.
fn data_of(home: &Path, names: &[String]) -> Vec<PathBuf> {
    // Shared by many programs, or Sienna's own.
    const NEVER: &[&str] = &["sienna", "wine", "applications", "icons", "fonts", "mime", "trash", "pulse", "dconf", "pipewire", "wireplumber", "systemd", "themes", "gtk-3.0", "gtk-4.0", "autostart", "keyrings", "pki", "local", "config", "cache", "desktop", "bash", "cargo", "rustup", "claude"];
    const EXTRA: &[(&str, &[&str])] = &[
        ("steam", &[".local/share/Steam", ".steam", ".steampath", ".steampid"]),
        ("firefox", &[".mozilla", ".config/mozilla", ".cache/mozilla"]),
        ("thunderbird", &[".thunderbird", ".cache/thunderbird"]),
        ("code", &[".vscode-oss", ".config/Code - OSS"]),
        ("libreoffice-fresh", &[".config/libreoffice"]),
        ("spotify-launcher", &[".config/spotify", ".cache/spotify"]),
        ("telegram-desktop", &[".local/share/TelegramDesktop"]),
        ("luanti", &[".minetest", ".luanti"]),
    ];
    let mut want: Vec<String> = vec![];
    for n in names.iter().map(|n| n.to_lowercase()).filter(|n| !n.is_empty()) {
        for end in ["", "-desktop", "-stable", "-launcher", "-fresh", "-gtk", "-studio", "-bin"] {
            want.extend(n.strip_suffix(end).map(String::from));
        }
        // org.gimp.GIMP keeps its things under "GIMP".
        want.extend(n.rsplit('.').next().filter(|_| n.contains('.')).map(String::from));
        want.push(n.replace(' ', ""));
    }
    want.retain(|w| w.len() > 1 && !NEVER.contains(&w.as_str()));
    let mut out: Vec<PathBuf> = vec![];
    for d in [".config", ".local/share", ".local/state", ".cache"] {
        for e in std::fs::read_dir(home.join(d)).into_iter().flatten().flatten() {
            if want.contains(&e.file_name().to_string_lossy().to_lowercase()) {
                out.push(e.path());
            }
        }
    }
    for (n, v) in EXTRA {
        if names.iter().any(|x| x == n) {
            out.extend(v.iter().map(|p| home.join(p)).filter(|p| p.exists() || p.is_symlink()));
        }
    }
    out.sort();
    out.dedup();
    out
}

pub fn size_of(p: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    let Ok(m) = std::fs::symlink_metadata(p) else { return 0 };
    if !m.is_dir() {
        return m.blocks() * 512;
    }
    m.blocks() * 512 + std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| size_of(&e.path())).sum::<u64>()
}

// ------------------------------------------------------------- the window

enum Msg {
    Plan(Box<Option<Plan>>),
    Size(u64),
    Line(String),
    Done(Result<bool, String>),
}

struct Ask {
    name: String,
    icon: String,
    plan: Option<std::sync::Arc<Plan>>,
    size: Option<u64>,
    data: bool,
    going: Option<String>,
    err: Option<String>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    waker: client::Waker,
}

impl Ask {
    fn start(&mut self) {
        let Some(p) = self.plan.clone() else { return };
        self.going = Some("Deleting…".into());
        let (tx, w, data) = (self.tx.clone(), self.waker.clone(), self.data);
        std::thread::spawn(move || {
            let r = p.go(data, |l| {
                let _ = tx.send(Msg::Line(l.into()));
                w.wake();
            });
            let _ = tx.send(Msg::Done(r));
            w.wake();
        });
    }
}

impl client::App for Ask {
    fn closing(&mut self) -> bool {
        // Halfway through isn't a good place to stop.
        self.going.is_none()
    }
    fn ui(&mut self, ui: &mut Ui) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Plan(p) => match *p {
                    Some(p) => {
                        (self.name, self.icon) = (p.app.name.clone(), p.app.icon.clone());
                        let (tx, w, d) = (self.tx.clone(), self.waker.clone(), p.data.clone());
                        std::thread::spawn(move || {
                            let _ = tx.send(Msg::Size(d.iter().map(|p| size_of(p)).sum()));
                            w.wake();
                        });
                        self.plan = Some(std::sync::Arc::new(p));
                    }
                    None => self.err = Some("It isn't there any more.".into()),
                },
                Msg::Size(n) => self.size = Some(n),
                Msg::Line(l) => self.going = Some(l),
                Msg::Done(r) => {
                    self.going = None;
                    match r {
                        Ok(gone) => {
                            if gone {
                                let (n, b) = (self.name.clone(), if self.data { "Its settings and files are in the Bin." } else { "" });
                                std::thread::spawn(move || sys::notify(&format!("{n} was deleted"), b, "sienna-trash")).join().ok();
                            }
                            ui.cmd(Cmd::Close);
                        }
                        Err(e) => self.err = Some(e),
                    }
                }
            }
        }
        let (b, th, s) = (ui.bounds(), ui.th, ui.cv.scale);
        ui.cv.rect(b, th.window);
        ui.drag_area(Rect::new(0.0, 0.0, b.w, 40.0));
        let icon = if self.icon.is_empty() { "file-app" } else { &self.icon };
        ui.cv.image(&icons::icon(icon, (64.0 * s) as u32), Rect::new(24.0, 46.0, 64.0, 64.0), 0.0, 1.0);
        let x = 106.0;
        let w = b.w - x - 24.0;
        let name = format!("\u{201c}{}\u{201d}", self.name);
        let ask = format!("Delete {name}?");
        let (title, body, yes, hide) = match (&self.err, &self.plan) {
            (Some(e), _) => (format!("{name} couldn't be deleted"), e.clone(), false, false),
            (None, Some(p)) => match p.blocked() {
                Some(why) => (format!("{name} can't be deleted"), why, false, p.hideable()),
                None => (ask, p.says(), true, false),
            },
            (None, None) => (ask, "Looking at what came with it…".into(), false, false),
        };
        ui.label(Rect::new(x, 46.0, w, 24.0), &title, &TextStyle::new(15.0, th.text).semibold(), Align::Left);
        let st = TextStyle::new(12.5, th.text2);
        let h = text::wrapped(&body, &st, w, Align::Left, 1.0).height;
        ui.cv.paragraph(Rect::new(x, 73.0, w, h), &body, &st, Align::Left);
        let y = b.h - 46.0;
        if let Some(t) = &self.going {
            ui.spinner(Rect::new(x, y + 4.0, 20.0, 20.0));
            ui.label(Rect::new(x + 30.0, y, w - 30.0, 28.0), t, &TextStyle::new(13.0, th.text2), Align::Left);
            return;
        }
        let has_data = self.err.is_none() && self.plan.as_ref().is_some_and(|p| !p.data.is_empty());
        if yes && has_data {
            let t = match self.size {
                Some(n) => format!("Move its settings and files to the Bin too ({})", files::human_size(n)),
                None => "Move its settings and files to the Bin too".into(),
            };
            ui.checkbox(Rect::new(x, 82.0 + h, w, 22.0), &t, &mut self.data);
        }
        let right = Rect::new(b.w - 124.0, y, 100.0, 28.0);
        let left = Rect::new(b.w - 232.0, y, 98.0, 28.0);
        if yes {
            // Enter doesn't delete anything: that has to be a click.
            if ui.button_look(right, "Delete", Look::Danger, true) {
                self.start();
            }
            if ui.button(left, "Cancel") || ui.key_sym(Sym::Escape) {
                ui.cmd(Cmd::Close);
            }
        } else if hide {
            if ui.primary(right, "Hide Icon") {
                let id = self.plan.as_ref().unwrap().app.id.clone();
                hide_app(&id, true);
                ui.cmd(Cmd::Close);
            }
            if ui.button(left, "Cancel") || ui.key_sym(Sym::Escape) {
                ui.cmd(Cmd::Close);
            }
        } else if self.err.is_some() || self.plan.is_some() {
            if ui.primary(right, "OK") || ui.key_sym(Sym::Enter) || ui.key_sym(Sym::Escape) {
                ui.cmd(Cmd::Close);
            }
        } else {
            ui.spinner(Rect::new(x, y + 4.0, 20.0, 20.0));
        }
    }
}

/// Takes an app out of Launchpad, search and the Dock, or puts it back.
pub fn hide_app(id: &str, hide: bool) {
    let id = id.to_string();
    Settings::change(|s| {
        s.hidden_apps.retain(|h| *h != id);
        if hide {
            s.dock_pins.retain(|p| *p != id);
            s.hidden_apps.push(id);
        }
    });
}

pub fn run(args: Vec<String>) -> Res {
    let id = args.iter().find(|a| !a.starts_with("--")).cloned().ok_or("which app?")?;
    let has = |f: &str| args.iter().any(|a| a == f);
    if has("--show") || has("--yes") {
        let p = Plan::make(&id).ok_or("there's no such app")?;
        println!("{}: {:?}{}", p.app.name, p.from, p.data.iter().map(|d| format!("\n  keeps {}", d.display())).collect::<String>());
        if has("--yes") {
            println!("{}", if p.go(has("--data"), |l| println!("{l}"))? { "deleted" } else { "left alone" });
        }
        return Ok(());
    }
    let mut o = client::WindowOptions::new("sienna-delete", "Delete App", 470, 212);
    o.min = (470, 212);
    o.resizable = false;
    o.lights = (18, 18);
    let first = apps::find(&id).or_else(|| apps::shortcut(Path::new(&id))).unwrap_or_default();
    client::run(o, |waker| {
        let (tx, rx) = channel();
        let (t, w) = (tx.clone(), waker.clone());
        std::thread::spawn(move || {
            let _ = t.send(Msg::Plan(Box::new(Plan::make(&id))));
            w.wake();
        });
        Ask { name: first.name, icon: first.icon, plan: None, size: None, data: false, going: None, err: None, tx, rx, waker }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const REG: &str = r#"WINE REGISTRY Version 2

[Software\\Wow6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Steam] 1797945530
#time=1dd9216fbf71bd2
"DisplayIcon"="C:\\Program Files (x86)\\Steam\\uninstall.exe"
"DisplayName"="Steam"
"NoModify"=dword:00000001
"UninstallString"="C:\\Program Files (x86)\\Steam\\uninstall.exe"

[Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Pint\\Extra] 1
"DisplayName"="Not this one"

[Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{ABC}_is1] 1
"DisplayName"="Caf\xe9 \"Bar\" 2.0"
"InstallLocation"=str(2):"C:\\Program Files\\Cafe Bar\\"
"QuietUninstallString"="\"C:\\Program Files\\Cafe Bar\\unins000.exe\" /SILENT"

[Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{MONO}] 1
"DisplayName"="Wine Mono Windows Support"
"UninstallString"="MsiExec.exe /X{MONO}"
"#;

    #[test]
    fn finds_the_right_uninstaller() {
        let l = uninstallers_in(REG);
        assert_eq!(l.iter().map(|u| u.name.as_str()).collect::<Vec<_>>(), ["Steam", "Café \"Bar\" 2.0", "Wine Mono Windows Support"]);
        let c = prefix().join("drive_c");
        let key = |names: &[&str], dir: Option<&str>| uninstaller(&l, &names.iter().map(|s| s.to_string()).collect::<Vec<_>>(), dir.map(|d| c.join(d)).as_deref()).map(|u| u.key);
        assert_eq!(key(&["Steam"], Some("Program Files (x86)/Steam")).as_deref(), Some("Steam"));
        assert_eq!(key(&["Something Else"], Some("Program Files/Cafe Bar/bin")).as_deref(), Some("{ABC}_is1"));
        assert_eq!(key(&["Reader", "Café Bar"], None).as_deref(), Some("{ABC}_is1"));
        // Being in "Program Files" isn't enough to be the same program.
        assert_eq!(key(&["Other"], Some("Program Files/Other")), None);
        assert_eq!(key(&["Mo"], None), None);
    }

    #[test]
    fn shared_folders_are_left_alone() {
        let c = prefix().join("drive_c");
        for p in ["", "windows", "windows/system32", "Program Files", "Program Files (x86)", "Program Files/Common Files", "users/sienna", "users/sienna/Desktop", "users/sienna/AppData/Local", "users/sienna/AppData/Local/Programs", "ProgramData", "ProgramData/Microsoft/Windows/Start Menu"] {
            assert!(!own_folder(&c.join(p)), "{p}");
        }
        for p in ["Program Files/7-Zip", "Program Files (x86)/Steam", "Games/Foo", "users/sienna/AppData/Local/Discord", "users/sienna/AppData/Local/Programs/Foo"] {
            assert!(own_folder(&c.join(p)), "{p}");
        }
        assert!(!own_folder(Path::new("/home/sienna/Documents")));
    }

    #[test]
    fn command_lines() {
        assert_eq!(program(r#""C:\A B\un.exe" /S"#), r"C:\A B\un.exe");
        assert_eq!(program(r"C:\A B\un.exe /S"), r"C:\A B\un.exe");
        assert_eq!(program(r"C:\A B\app.ico,3"), r"C:\A B\app.ico");
        assert_eq!(unix("c:"), None);
        assert_eq!(unix(r"C:\..\..\etc"), None);
        assert_eq!(unix("MsiExec.exe /X{1}"), None);
        assert_eq!(unix("éé"), None);
    }

    #[test]
    fn settings_folders() {
        let h = std::env::temp_dir().join(format!("sienna-data-{}", std::process::id()));
        for d in [".config/discord", ".config/sienna", ".config/Code - OSS", ".cache/discord", ".local/share/applications", ".local/share/Steam", ".steam", ".config/GIMP"] {
            std::fs::create_dir_all(h.join(d)).unwrap();
        }
        let get = |n: &[&str]| data_of(&h, &n.iter().map(|s| s.to_string()).collect::<Vec<_>>()).iter().map(|p| p.strip_prefix(&h).unwrap().display().to_string()).collect::<Vec<_>>();
        assert_eq!(get(&["discord", "discord"]), [".cache/discord", ".config/discord"]);
        assert_eq!(get(&["steam"]), [".local/share/Steam", ".steam"]);
        assert_eq!(get(&["org.gimp.GIMP"]), [".config/GIMP"]);
        assert_eq!(get(&["code", "Code - OSS"]), [".config/Code - OSS"]);
        assert!(get(&["sienna", "applications", "", "-desktop"]).is_empty());
        std::fs::remove_dir_all(h).unwrap();
    }
}
