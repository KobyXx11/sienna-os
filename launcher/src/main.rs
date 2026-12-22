//! "Sienna OS.exe": double-click it to start Sienna in its virtual machine.
#![windows_subsystem = "windows"]

mod audio;
mod drop;
mod more;
mod net;
mod swap;
mod view;
mod win;

use std::io::Read;

use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};

const BOX: &str = "SiennaOS";
const NO_WINDOW: u32 = 0x0800_0000;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(|a| a.as_str()) == Some("--net") {
        // Started from inside WSL by the virtual machine.
        net::run(std::io::stdin(), std::io::stdout());
        return;
    }
    if args.first().map(|a| a.as_str()) == Some("--swap") {
        // Restarting into Sienna; "Swap to Sienna.bat" asks for this.
        std::process::exit(swap::run(&args[1..]));
    }
    if args.first().map(|a| a.as_str()) == Some("--more") {
        // Extra space; "Give Sienna 100 GB more.bat" asks for this.
        std::process::exit(more::run());
    }
    if let Err(e) = start(&args) {
        note(&format!("stopped: {}", e.replace('\n', " ")));
        win::message(&e, true);
        std::process::exit(1);
    }
}

/// Adds a line to the file that SIENNA_LOG names, for finding faults.
fn note(s: &str) {
    if let Some(mut f) = std::env::var_os("SIENNA_LOG").and_then(|p| std::fs::OpenOptions::new().create(true).append(true).open(p).ok()) {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() % 86_400_000;
        let _ = std::io::Write::write_all(&mut f, format!("[{} {:02}:{:02}:{:02}.{:03}] {s}\n", std::process::id(), t / 3_600_000, t / 60_000 % 60, t / 1000 % 60, t % 1000).as_bytes());
    }
}

fn wsl(args: &[&str]) -> Command {
    let mut c = Command::new("wsl.exe");
    c.args(args).env("WSL_UTF8", "1").creation_flags(NO_WINDOW).stdin(Stdio::null());
    c
}

fn start(args: &[String]) -> Result<(), String> {
    let Some(open) = win::Claim::on("SiennaOS-window", 0) else {
        return Err("Sienna is already open, or just starting.\n\nLook for its window in the taskbar.".into());
    };
    // If it was closed a moment ago, that one is still shutting down and putting
    // the disk away. It must be done with that before this may touch the disk.
    note("starting");
    let Some(_disk) = win::Claim::on("SiennaOS-disk", 100_000) else {
        return Err("Sienna is still shutting down.\n\nTry again in a minute.".into());
    };
    let list = wsl(&["--list", "--quiet"]).output().map_err(|_| "Sienna needs the Windows Subsystem for Linux, which isn't installed on this PC.".to_string())?;
    let names = String::from_utf8_lossy(&list.stdout).replace('\0', "");
    if !names.lines().any(|l| l.trim() == BOX) {
        return Err("Sienna's virtual machine isn't on this PC.\n\nIt lives in a WSL box called \"SiennaOS\", which was removed or never set up.".into());
    }
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut a = vec!["-d", BOX, "-u", "root", "--", "/opt/sienna/run-vm.sh", "--net-exe"];
    let me = linux_path(&me.to_string_lossy());
    a.push(&me);
    a.extend(args.iter().map(|s| s.as_str()));
    // Once Sienna can also start directly on this PC, both use the same disk.
    let shared = swap::shared_disk();
    let size = shared.as_ref().map(|s| s.1.to_string());
    // New versions of Sienna are left in a folder next to its disk.
    let home = shared.as_ref().map_or_else(|| std::env::current_exe().unwrap_or_default(), |s| s.0.clone().into());
    let updates = linux_path(&home.with_file_name("Updates").to_string_lossy());
    a.extend(["--updates", &updates]);
    // So does the drive with people's files, if Sienna got more space.
    let extra = swap::more_disk();
    let extra_size = extra.as_ref().map(|s| s.1.to_string());
    let disks: Vec<&(String, u64)> = shared.iter().chain(&extra).collect();
    if !disks.is_empty() {
        connect(&disks)?;
    }
    for (flag, size) in [("--disk", &size), ("--more", &extra_size)] {
        if let Some(n) = size {
            a.extend([flag, n]);
        }
    }
    note("opening the window");
    let r = window(&a, open);
    note(&format!("the window is closed: {r:?}"));
    disconnect(&disks);
    r
}

/// Connects Sienna's disk files to WSL, for the virtual machine to use.
fn connect(disks: &[&(String, u64)]) -> Result<(), String> {
    // If it was closed a moment ago, it may still be shutting down.
    for i in 0.. {
        if !swap::busy() {
            break;
        }
        if i > 120 {
            return Err("Sienna's disk is being copied right now, or Sienna didn't shut down properly.\n\nTry again in a few minutes.".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    let mut again = false;
    let mut i = 0;
    while let Some((path, size)) = disks.get(i) {
        if swap::connected(*size) {
            note("a disk is still connected from last time");
            i += 1;
            continue;
        }
        let o = wsl(&["--mount", "--vhd", path, "--bare"]).output().map_err(|e| format!("WSL couldn't start: {e}"))?;
        note(&format!("connected {path}: {}", o.status.success()));
        if o.status.success() {
            i += 1;
            continue;
        }
        let said = (String::from_utf8_lossy(&o.stdout) + String::from_utf8_lossy(&o.stderr)).replace('\0', "");
        if said.contains("ALREADY") && !again {
            // WSL can think a disk is connected when it isn't any more. After
            // a fresh start none of them are.
            restart_wsl()?;
            again = true;
            i = 0;
            continue;
        }
        if said.contains("ACCESSDENIED") {
            return Err(format!("Windows doesn't let you use Sienna's disk file ({path}).\n\nRun \"Swap to Sienna.bat\" once. It puts that right before it does anything else, and you can answer no when it asks to restart."));
        }
        return Err(format!("Sienna's drive couldn't be connected ({path}).\n\n{}", said.trim()));
    }
    Ok(())
}

/// Starts WSL afresh. Asks first if something other than Sienna runs in it.
fn restart_wsl() -> Result<(), String> {
    let o = wsl(&["--list", "--running", "--quiet"]).output().map_err(|e| e.to_string())?;
    let all = String::from_utf8_lossy(&o.stdout).replace('\0', "");
    let others: Vec<&str> = all.lines().map(str::trim).filter(|l| !l.is_empty() && *l != BOX).collect();
    if !others.is_empty() && !win::ask(&format!("The Windows Subsystem for Linux is stuck and has to restart before Sienna can open.\n\nThis also closes: {}\n\nRestart it now?", others.join(", "))) {
        return Err("Sienna can't open until the Windows Subsystem for Linux is restarted.\n\nRestarting the PC does that too.".into());
    }
    wsl(&["--shutdown"]).status().map_err(|e| e.to_string())?;
    Ok(())
}

/// Puts the disks away again, but only once nothing uses them any more. WSL
/// would pull them out from under a running machine without a word, and that
/// can cost files. If they stay connected, the next start simply uses them so.
fn disconnect(disks: &[&(String, u64)]) {
    // With administrator rights WSL can't disconnect a disk properly, and is
    // stuck afterwards.
    if disks.is_empty() || swap::elevated() {
        return;
    }
    for _ in 0..180 {
        if swap::busy() {
            std::thread::sleep(std::time::Duration::from_millis(500));
            continue;
        }
        for (path, _) in disks {
            for _ in 0..5 {
                let o = wsl(&["--unmount", path]).output();
                note(&format!("disconnected {path}: {:?}", o.as_ref().map(|o| o.status.success())));
                if o.is_ok_and(|o| o.status.success()) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_secs(1));
            }
        }
        return;
    }
}

/// Runs the virtual machine with these arguments and shows it in a window.
/// `open` is given up as soon as the window is closed.
fn window(a: &[&str], open: win::Claim) -> Result<(), String> {
    let mut c = wsl(a).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("WSL couldn't start: {e}"))?;
    let (from, to, mut err) = (c.stdout.take().unwrap(), c.stdin.take().unwrap(), c.stderr.take().unwrap());
    let errors = std::thread::spawn(move || {
        let mut b = vec![];
        let _ = err.read_to_end(&mut b);
        String::from_utf8_lossy(&b).replace('\0', "")
    });
    view::run(from, to);
    drop(open);
    if view::ended_well() {
        // Give the disk a moment to be put away properly.
        for _ in 0..100 {
            if !matches!(c.try_wait(), Ok(None)) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        return Ok(());
    }
    let _ = c.wait();
    let text = errors.join().unwrap_or_default();
    let last: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.contains("MESA")).collect();
    let tail = last[last.len().saturating_sub(6)..].join("\n");
    Err(format!("Sienna stopped unexpectedly.\n\n{}", if tail.is_empty() { "The virtual machine closed without saying why.".into() } else { tail }))
}

/// C:\Users\x -> /mnt/c/Users/x
fn linux_path(p: &str) -> String {
    let p = p.trim_start_matches(r"\\?\");
    let mut c = p.chars();
    match (c.next(), c.next()) {
        (Some(d), Some(':')) => format!("/mnt/{}{}", d.to_ascii_lowercase(), p[2..].replace('\\', "/")),
        _ => p.replace('\\', "/"),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn paths() {
        assert_eq!(super::linux_path(r"C:\Users\Me\Sienna OS.exe"), "/mnt/c/Users/Me/Sienna OS.exe");
        assert_eq!(super::linux_path(r"\\?\D:\x"), "/mnt/d/x");
    }

    /// Needs Sienna's WSL box, with nothing of these odd sizes in it yet.
    #[test]
    #[ignore]
    fn both_disks_come_and_go() {
        let d = std::env::temp_dir().join(format!("sienna-two-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let made = |n: &str, mb: u64| {
            let p = d.join(n);
            crate::more::blank(&mut crate::swap::Con::nobody(), &p, mb << 20).unwrap();
            (p.to_string_lossy().into_owned(), mb << 20)
        };
        let (a, b) = (made("one.vhd", 203), made("two.vhd", 207));
        let there = || (crate::swap::connected(a.1), crate::swap::connected(b.1));
        for _ in 0..2 {
            super::connect(&[&a, &b]).unwrap();
            assert_eq!(there(), (true, true));
        }
        super::disconnect(&[&a, &b]);
        assert_eq!(there(), (false, false));
        std::fs::remove_dir_all(d).unwrap();
    }
}
