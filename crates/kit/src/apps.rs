//! Finds installed apps, starts them, and picks the right app for a file.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AppInfo {
    pub id: String,
    pub name: String,
    pub icon: String,
    pub exec: String,
    pub comment: String,
    pub keywords: String,
    pub terminal: bool,
    pub builtin: bool,
    pub wm_class: String,
    pub path: PathBuf,
    /// The folder it wants to start in.
    pub dir: String,
}

/// Apps Sienna can't do without: these can't be deleted or hidden.
pub const NEEDED: &[&str] = &["sienna-files", "sienna-launcher", "sienna-store", "sienna-settings"];

/// Sienna's own apps: id, name, extra search words.
pub const BUILTIN: &[(&str, &str, &str)] = &[
    ("sienna-files", "Files", "finder folder explorer documents"),
    ("sienna-launcher", "Launchpad", "apps programs start"),
    ("sienna-browser", "Browser", "web internet servo online"),
    ("sienna-notes", "Notes", "write memo"),
    ("sienna-editor", "Text Editor", "textedit notepad write code"),
    ("sienna-calendar", "Calendar", "date month"),
    ("sienna-clock", "Clock", "time alarm timer stopwatch world"),
    ("sienna-calculator", "Calculator", "math sum"),
    ("sienna-photos", "Photos", "pictures images viewer preview"),
    ("sienna-music", "Music", "songs audio player"),
    ("sienna-video", "Videos", "movies player film"),
    ("sienna-paint", "Paint", "draw picture sketch"),
    ("sienna-store", "App Store", "install download software packages"),
    ("sienna-winapps", "Windows Apps", "exe wine install msi games"),
    ("sienna-terminal", "Terminal", "shell command line console bash"),
    ("sienna-activity", "Activity Monitor", "task manager processes cpu memory"),
    ("sienna-settings", "System Settings", "preferences control panel wallpaper display sound network dark"),
];

/// Helper tools that have menu entries but aren't apps people look for.
const HIDDEN: &[&str] = &[
    "org.servo.Servo", "avahi-discover", "bssh", "bvnc", "qv4l2", "qvidcap", "lstopo", "xgps", "xgpsspeed", "cups", "uuctl", "foot-server", "footclient",
    "org.freedesktop.Xwayland", "wine-extension", "gcr-prompter", "gcr-viewer", "nm-connection-editor",
];

pub fn builtin(id: &str) -> Option<AppInfo> {
    BUILTIN.iter().find(|b| b.0 == id).map(|b| AppInfo {
        id: b.0.into(),
        name: b.1.into(),
        icon: b.0.into(),
        // The browser is Servo, a separate Rust program.
        exec: if b.0 == "sienna-browser" { "servoshell %u".into() } else { format!("sienna-apps {}", b.0.trim_start_matches("sienna-")) },
        keywords: b.2.into(),
        builtin: true,
        wm_class: if b.0 == "sienna-browser" { "org.servo.Servo".into() } else { b.0.into() },
        ..Default::default()
    })
}

fn dirs() -> Vec<PathBuf> {
    let home = std::env::var("HOME").unwrap_or_default();
    [
        format!("{home}/.local/share/applications"),
        format!("{home}/.local/share/flatpak/exports/share/applications"),
        "/var/lib/flatpak/exports/share/applications".into(),
        "/usr/local/share/applications".into(),
        "/usr/share/applications".into(),
    ]
    .map(PathBuf::from)
    .to_vec()
}

/// Every app to show in Launchpad: Sienna's own first, then installed ones by name.
pub fn all() -> Vec<AppInfo> {
    let mut out: Vec<AppInfo> = BUILTIN.iter().filter_map(|b| builtin(b.0)).collect();
    let mut found: Vec<AppInfo> = vec![];
    // The first folder with an app decides, also when that says it's hidden.
    let mut seen = std::collections::HashSet::new();
    for d in dirs() {
        let mut stack = vec![d.clone()];
        while let Some(p) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&p) else { continue };
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x == "desktop") {
                    let id = p.strip_prefix(&d).unwrap_or(&p).with_extension("").to_string_lossy().replace('/', "-");
                    if HIDDEN.iter().any(|h| id.starts_with(h)) || !seen.insert(id.clone()) {
                        continue;
                    }
                    if let Some(a) = parse(&p, &id) {
                        found.push(a);
                    }
                }
            }
        }
    }
    found.sort_by_key(|a| a.name.to_lowercase());
    out.extend(found);
    out
}

pub fn find(id: &str) -> Option<AppInfo> {
    builtin(id).or_else(|| all().into_iter().find(|a| a.id == id))
}

fn parse(p: &Path, id: &str) -> Option<AppInfo> {
    let text = std::fs::read_to_string(p).ok()?;
    let mut a = AppInfo { id: id.into(), path: p.into(), ..Default::default() };
    let mut on = false;
    let mut wine_cat = false;
    for l in text.lines() {
        let l = l.trim();
        if l.starts_with('[') {
            on = l == "[Desktop Entry]";
            continue;
        }
        let Some((k, v)) = l.split_once('=') else { continue };
        if !on {
            continue;
        }
        let (k, v) = (k.trim(), v.trim());
        match k {
            "Name" => a.name = v.into(),
            "Comment" => a.comment = v.into(),
            "GenericName" | "Keywords" | "Categories" => {
                wine_cat |= k == "Categories" && v.contains("Wine");
                a.keywords += &format!(" {}", v.to_lowercase().replace(';', " "));
            }
            "Icon" => a.icon = v.into(),
            "Exec" => a.exec = v.into(),
            "StartupWMClass" => a.wm_class = v.into(),
            "Path" => a.dir = v.into(),
            "Terminal" => a.terminal = v == "true",
            "Type" if v != "Application" => return None,
            "NoDisplay" | "Hidden" if v == "true" => return None,
            "OnlyShowIn" if !v.contains("Sienna") => return None,
            _ => {}
        }
    }
    let _ = wine_cat;
    if a.name.is_empty() || a.exec.is_empty() {
        return None;
    }
    // Windows installers leave uninstallers and help files in the menu.
    let low = a.name.to_lowercase();
    if a.exec.contains("wine") && (low.starts_with("uninstall") || low.ends_with(" help") || low.contains("readme")) {
        return None;
    }
    Some(a)
}

/// The app a shortcut file stands for: installers leave these on the desktop.
pub fn shortcut(p: &Path) -> Option<AppInfo> {
    if p.extension()? != "desktop" {
        return None;
    }
    let mut a = parse(p, "file")?;
    if a.icon.is_empty() {
        a.icon = if a.exec.contains("wine") { "sienna-winapps".into() } else { "file-app".into() };
    }
    Some(a)
}

/// Whether files can be dropped onto an app's icon to open them with it.
pub fn takes_files(a: &AppInfo) -> bool {
    if a.builtin {
        return matches!(a.id.as_str(), "sienna-files" | "sienna-browser" | "sienna-editor" | "sienna-photos" | "sienna-music" | "sienna-video" | "sienna-paint" | "sienna-winapps");
    }
    ["%f", "%F", "%u", "%U"].iter().any(|p| a.exec.contains(p))
}

/// Matches an open window to the app it belongs to.
pub fn match_window<'a>(apps: &'a [AppInfo], app_id: &str) -> Option<&'a AppInfo> {
    if app_id.is_empty() {
        return None;
    }
    let id = app_id.to_lowercase();
    let last = id.rsplit('.').next().unwrap_or(&id).to_string();
    apps.iter()
        .find(|a| a.id.eq_ignore_ascii_case(app_id) || a.wm_class.eq_ignore_ascii_case(app_id))
        .or_else(|| apps.iter().find(|a| a.id.to_lowercase().rsplit('.').next() == Some(&last)))
        .or_else(|| apps.iter().find(|a| !a.builtin && a.exec.split_whitespace().next().and_then(|e| e.rsplit('/').next()).is_some_and(|e| e.eq_ignore_ascii_case(&last))))
}

/// Splits a command line the way .desktop files write them.
pub fn split_command(s: &str) -> Vec<String> {
    let (mut out, mut cur, mut q, mut any) = (vec![], String::new(), None, false);
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match (c, q) {
            ('\\', None | Some('"')) => {
                if let Some(n) = it.next() {
                    // "\\\\" in the file is one backslash after both rounds of unescaping.
                    if n == '\\' && it.peek() == Some(&'\\') {
                        it.next();
                        if it.peek() == Some(&'\\') {
                            it.next();
                        }
                    }
                    cur.push(n);
                    any = true;
                }
            }
            ('"' | '\'', None) => {
                q = Some(c);
                any = true;
            }
            (c, Some(k)) if c == k => q = None,
            (c, None) if c.is_whitespace() => {
                if any {
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            (c, _) => {
                cur.push(c);
                any = true;
            }
        }
    }
    if any {
        out.push(cur);
    }
    out
}

pub fn launch(a: &AppInfo, files: &[String]) -> std::io::Result<()> {
    let mut cmd = vec![];
    let mut used = false;
    for part in split_command(&a.exec) {
        match part.as_str() {
            "%f" | "%u" => {
                cmd.extend(files.first().cloned());
                used = true;
            }
            "%F" | "%U" => {
                cmd.extend(files.iter().cloned());
                used = true;
            }
            "%i" | "%c" | "%k" | "%d" | "%D" | "%n" | "%N" | "%v" | "%m" => {}
            p => cmd.push(p.replace("%%", "%")),
        }
    }
    if !used {
        cmd.extend(files.iter().cloned());
    }
    if a.terminal {
        let mut t = vec!["sienna-apps".to_string(), "terminal".into(), "-e".into()];
        t.append(&mut cmd);
        cmd = t;
    }
    spawn_as(&cmd, Some(&a.id))
}

/// Marks everything an app starts, so it's clear later what belongs to it.
pub const MARK: &str = "SIENNA_APP";

/// The app a command belongs to: one of Sienna's own, or an installed one.
fn app_for(cmd: &[String]) -> Option<String> {
    let prog = cmd.first()?.rsplit('/').next()?;
    if prog == "sienna-apps" {
        return Some(format!("sienna-{}", cmd.get(1)?)).filter(|id| BUILTIN.iter().any(|b| b.0 == id));
    }
    if prog == "servoshell" {
        return Some("sienna-browser".into());
    }
    let same = |a: &AppInfo| split_command(&a.exec).first().and_then(|e| e.rsplit('/').next()) == Some(prog);
    all().into_iter().find(|a| !a.builtin && same(a)).map(|a| a.id)
}

/// Starts a program on its own, not tied to the one that started it. Some
/// programs crash now and then while starting, mostly on a busy computer; one
/// that does gets a second try.
pub fn spawn(cmd: &[String]) -> std::io::Result<()> {
    spawn_as(cmd, app_for(cmd).as_deref())
}

fn spawn_as(cmd: &[String], app: Option<&str>) -> std::io::Result<()> {
    use std::os::unix::process::ExitStatusExt;
    let mut child = start(cmd, app)?;
    let (cmd, app) = (cmd.to_vec(), app.map(String::from));
    std::thread::spawn(move || {
        let t = std::time::Instant::now();
        let crashed = child.wait().is_ok_and(|s| matches!(s.signal(), Some(libc::SIGSEGV | libc::SIGBUS | libc::SIGABRT)));
        if crashed && t.elapsed().as_secs() < 10 {
            if let Ok(mut again) = start(&cmd, app.as_deref()) {
                let _ = again.wait();
            }
        }
    });
    Ok(())
}

fn start(cmd: &[String], app: Option<&str>) -> std::io::Result<std::process::Child> {
    use std::os::unix::process::CommandExt;
    let Some(prog) = cmd.first() else { return Err(std::io::ErrorKind::InvalidInput.into()) };
    let mut c = Command::new(prog);
    c.args(&cmd[1..]).stdin(Stdio::null());
    match app {
        Some(a) => c.env(MARK, a),
        None => c.env_remove(MARK),
    };
    if let Ok(h) = std::env::var("HOME") {
        c.current_dir(h);
    }
    unsafe {
        c.pre_exec(|| {
            libc::setsid();
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            libc::sigprocmask(libc::SIG_SETMASK, &set, std::ptr::null_mut());
            Ok(())
        });
    }
    c.spawn()
}

pub fn spawn_str(cmd: &[&str]) -> std::io::Result<()> {
    spawn(&cmd.iter().map(|s| s.to_string()).collect::<Vec<_>>())
}

pub fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn on_path(cmd: &str) -> bool {
    std::env::var("PATH").unwrap_or_default().split(':').any(|d| Path::new(d).join(cmd).exists())
}

/// Links open in a full browser if you've installed one; otherwise the built-in one.
fn browser() -> &'static str {
    ["microsoft-edge-stable", "firefox", "chromium"].into_iter().find(|b| on_path(b)).unwrap_or("servoshell")
}

/// The command that opens a file, folder or link. Err explains why it can't.
pub fn command_for(target: &str) -> Result<Vec<String>, String> {
    let v = |c: &[&str]| Ok(c.iter().map(|s| s.to_string()).collect());
    let lower = target.to_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("about:") {
        return v(&[browser(), target]);
    }
    if lower.starts_with("mailto:") {
        return v(&[browser(), target]);
    }
    let path = target.strip_prefix("file://").map(url_decode).unwrap_or_else(|| target.to_string());
    let p = Path::new(&path);
    if !p.exists() {
        return Err(format!("\"{path}\" doesn't exist any more."));
    }
    if p.is_dir() {
        return v(&["sienna-apps", "files", &path]);
    }
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    match ext.as_str() {
        // A .bat that starts with ":;" also works as a Linux script.
        "bat" | "cmd" if std::fs::read(p).is_ok_and(|b| b.starts_with(b":;")) => return v(&["sh", &path]),
        "exe" | "msi" | "bat" | "cmd" | "lnk" => return v(&["sienna-apps", "winapps", "--run", &path]),
        "desktop" => {
            if let Some(a) = parse(p, "file") {
                return Ok(split_command(&a.exec).into_iter().filter(|s| !(s.len() == 2 && s.starts_with('%'))).collect());
            }
        }
        "html" | "htm" | "xhtml" | "svg" => return v(&[browser(), &format!("file://{path}")]),
        "pdf" if on_path("evince") => return v(&["evince", &path]),
        "pdf" if on_path("firefox") => return v(&["firefox", &path]),
        "pdf" => return Err("To read PDF files, get Document Viewer from the App Store.".into()),
        // A new version of Sienna itself.
        "update" => return v(&["sienna-apps", "settings", "update", &path]),
        // Made for other kinds of Linux. The App Store often has the same app.
        "deb" | "rpm" => {
            let n = p.file_stem().unwrap_or_default().to_string_lossy().to_lowercase();
            let n = n.split(['_', '-', '.']).next().unwrap_or("").to_string();
            return v(&["sienna-apps", "store", &n, "--instead"]);
        }
        "appimage" => return v(&["sh", "-c", "chmod +x \"$0\"; exec \"$0\"", &path]),
        _ => {}
    }
    match crate::icons::for_file(p, false).as_str() {
        "file-image" => v(&["sienna-apps", "photos", &path]),
        "file-audio" => v(&["sienna-apps", "music", &path]),
        "file-video" => v(&["sienna-apps", "video", &path]),
        "file-text" | "file-code" => v(&["sienna-apps", "editor", &path]),
        _ => {
            if is_program(p) {
                return v(&["sienna-apps", "terminal", "-e", &path]);
            }
            if looks_like_text(p) {
                return v(&["sienna-apps", "editor", &path]);
            }
            Err(format!("No app is set up to open \"{}\".", p.file_name().unwrap_or_default().to_string_lossy()))
        }
    }
}

pub fn open(target: &str) -> Result<(), String> {
    let c = command_for(target)?;
    spawn(&c).map_err(|e| format!("{} couldn't be started: {e}", c[0]))
}

pub fn is_program(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let x = std::fs::metadata(p).map(|m| m.permissions().mode() & 0o111 != 0).unwrap_or(false);
    let mut b = [0u8; 4];
    let elf = std::fs::File::open(p).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut b)).is_ok() && (&b == b"\x7fELF" || &b[..2] == b"#!");
    x && elf
}

pub fn looks_like_text(p: &Path) -> bool {
    let mut b = vec![0u8; 4096];
    let Ok(n) = std::fs::File::open(p).and_then(|mut f| std::io::Read::read(&mut f, &mut b)) else { return false };
    !b[..n].contains(&0)
}

/// How well an app matches what was typed; None if it doesn't.
pub fn score(a: &AppInfo, q: &str) -> Option<i32> {
    let q = q.trim().to_lowercase();
    if q.is_empty() {
        return Some(0);
    }
    let n = a.name.to_lowercase();
    if n == q {
        return Some(1000);
    }
    if n.starts_with(&q) {
        return Some(800 - n.len() as i32);
    }
    if n.split_whitespace().any(|w| w.starts_with(&q)) {
        return Some(600 - n.len() as i32);
    }
    if n.contains(&q) {
        return Some(400 - n.len() as i32);
    }
    let initials: String = n.split_whitespace().filter_map(|w| w.chars().next()).collect();
    if q.len() > 1 && initials.starts_with(&q) {
        return Some(350);
    }
    if q.len() > 1 && a.keywords.split_whitespace().any(|w| w.starts_with(&q)) {
        return Some(200);
    }
    None
}
