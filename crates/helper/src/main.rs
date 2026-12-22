//! sienna-helper: a small service that runs as root and does the few things
//! apps can't do themselves: install packages, set the time zone, change a
//! password. It only answers members of the "wheel" group, and only for the
//! fixed list of requests below.

mod pc;
mod update;

use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::process::{Command, Stdio};
use std::sync::Mutex;

const SOCK: &str = "/run/sienna-helper.sock";
static PACMAN: Mutex<()> = Mutex::new(());

/// Adds apps. Everything pacman needs must be there first: with one of its
/// lists missing it refuses to install anything at all.
fn install(pkgs: &[String], c: &mut UnixStream) -> Result<(), String> {
    // Edge comes from Microsoft rather than from Arch.
    let (edge, pkgs): (Vec<String>, Vec<String>) = pkgs.iter().cloned().partition(|p| p == EDGE);
    if !pkgs.is_empty() {
        from_arch(&pkgs, c)?;
    }
    if !edge.is_empty() {
        // What Edge needs has to come from an up-to-date list too.
        from_arch(&["gtk3", "nss", "alsa-lib", "libcups", "libxss", "libxtst"].map(String::from), c)?;
        run(GET_EDGE, &[], c)?;
    }
    Ok(())
}

const EDGE: &str = "microsoft-edge-stable";
const GET_EDGE: &str = "/usr/lib/sienna/get-edge";

fn from_arch(pkgs: &[String], c: &mut UnixStream) -> Result<(), String> {
    let old = |l: &str| std::fs::metadata(format!("/var/lib/pacman/sync/{l}.db")).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_none_or(|a| a.as_secs() > 24 * 3600);
    let opts = ["--noconfirm", "--needed", "--noprogressbar", "--color", "never"];
    let names = || std::iter::once("--").chain(pkgs.iter().map(|s| s.as_str()));
    if !["core", "extra", "multilib"].iter().any(|l| old(l)) {
        let a: Vec<&str> = std::iter::once("-S").chain(opts).chain(names()).collect();
        if run("pacman", &a, c).is_ok() {
            return Ok(());
        }
        // Most often that's because newer versions have replaced the listed ones.
        let _ = writeln!(c, "Checking for newer versions…");
    }
    // New apps are built for up-to-date libraries, so those come along. The
    // kernel waits for Software Update, as it only changes after a restart.
    let a: Vec<&str> = ["-Sy"].into_iter().chain(opts).chain(["archlinux-keyring"]).collect();
    run("pacman", &a, c)?;
    let a: Vec<&str> = ["-Su", "--ignore", "linux"].into_iter().chain(opts).chain(names()).collect();
    run("pacman", &a, c)
}

fn main() {
    // Left over if the power went out during an update. Nothing can be using
    // it now, as this starts before anyone can install anything.
    let _ = std::fs::remove_file("/var/lib/pacman/db.lck");
    let _ = std::fs::remove_file(SOCK);
    let l = UnixListener::bind(SOCK).unwrap_or_else(|e| {
        eprintln!("sienna-helper: can't listen on {SOCK}: {e}");
        std::process::exit(1);
    });
    let _ = std::fs::set_permissions(SOCK, std::fs::Permissions::from_mode(0o666));
    for c in l.incoming().flatten() {
        std::thread::spawn(move || {
            if let Err(e) = serve(c) {
                eprintln!("sienna-helper: {e}");
            }
        });
    }
}

/// Who is on the other end, according to the kernel.
fn peer(c: &UnixStream) -> Option<u32> {
    use std::os::fd::AsRawFd;
    let mut u: libc::ucred = unsafe { std::mem::zeroed() };
    let mut n = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let r = unsafe { libc::getsockopt(c.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, &mut u as *mut _ as *mut _, &mut n) };
    (r == 0).then_some(u.uid)
}

fn name_of(uid: u32) -> Option<String> {
    let p = std::fs::read_to_string("/etc/passwd").ok()?;
    p.lines().map(|l| l.split(':').collect::<Vec<_>>()).find(|f| f.len() > 2 && f[2] == uid.to_string()).map(|f| f[0].to_string())
}

fn is_admin(uid: u32) -> bool {
    if uid == 0 {
        return true;
    }
    let Some(n) = name_of(uid) else { return false };
    let g = std::fs::read_to_string("/etc/group").unwrap_or_default();
    g.lines().filter_map(|l| l.strip_prefix("wheel:")).any(|l| l.rsplit(':').next().unwrap_or("").split(',').any(|u| u == n))
}

fn valid_package(p: &str) -> bool {
    !p.is_empty() && p.len() < 128 && !p.starts_with(['-', '.']) && p.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "@._+-".contains(c))
}
/// The packages Sienna itself is made of.
fn kept(p: &str) -> bool {
    std::fs::read_to_string("/usr/share/sienna/keep.txt").unwrap_or_default().lines().any(|l| l.trim() == p)
}
fn valid_zone(z: &str) -> bool {
    !z.is_empty() && !z.contains("..") && !z.starts_with('/') && z.chars().all(|c| c.is_ascii_alphanumeric() || "/_+-".contains(c)) && std::path::Path::new("/usr/share/zoneinfo").join(z).is_file()
}

fn serve(mut c: UnixStream) -> std::io::Result<()> {
    let uid = peer(&c);
    let mut line = String::new();
    BufReader::new(c.try_clone()?.take(64 * 1024)).read_line(&mut line)?;
    let r = match uid {
        Some(u) if is_admin(u) => match serde_json::from_str::<Value>(&line) {
            Ok(v) => handle(&v, u, &mut c),
            Err(_) => Err("That request couldn't be read.".into()),
        },
        _ => Err("Only an administrator can do that.".into()),
    };
    match r {
        Ok(()) => writeln!(c, "@ok"),
        Err(e) => writeln!(c, "@error {}", e.replace('\n', " ")),
    }
}

fn handle(v: &Value, uid: u32, c: &mut UnixStream) -> Result<(), String> {
    let pkgs: Vec<String> = v["pkgs"].as_array().into_iter().flatten().filter_map(|p| p.as_str()).map(String::from).collect();
    match v["op"].as_str().unwrap_or("") {
        op @ ("install" | "remove") => {
            if pkgs.is_empty() || !pkgs.iter().all(|p| valid_package(p)) {
                return Err("That isn't a valid app name.".into());
            }
            let _one = PACMAN.lock().unwrap_or_else(|e| e.into_inner());
            if op == "install" {
                install(&pkgs, c)
            } else {
                if let Some(p) = pkgs.iter().find(|p| kept(p)) {
                    return Err(format!("{p} is part of Sienna, so it can't be deleted."));
                }
                let mut a = vec!["-Rns", "--noconfirm", "--color", "never", "--"];
                a.extend(pkgs.iter().map(|s| s.as_str()));
                run("pacman", &a, c)
            }
        }
        "refresh" => {
            let _one = PACMAN.lock().unwrap_or_else(|e| e.into_inner());
            run("pacman", &["-Sy", "--noprogressbar", "--color", "never"], c)
        }
        "update" => {
            let _one = PACMAN.lock().unwrap_or_else(|e| e.into_inner());
            run("pacman", &["-Syu", "--noconfirm", "--noprogressbar", "--color", "never"], c)?;
            if Command::new("pacman").args(["-Q", EDGE]).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success()) {
                run(GET_EDGE, &[], c)?;
            }
            Ok(())
        }
        "look" => update::look(v["file"].as_str(), c),
        "renew" => {
            let _one = PACMAN.lock().unwrap_or_else(|e| e.into_inner());
            update::renew(v["file"].as_str(), c)
        }
        "go-back" => {
            let _one = PACMAN.lock().unwrap_or_else(|e| e.into_inner());
            update::go_back(c)
        }
        "settled" => {
            update::settled();
            Ok(())
        }
        "reopen" => update::reopen(),
        "windows" => pc::restart(false),
        "again" => pc::restart(true),
        "timezone" => {
            let z = v["zone"].as_str().unwrap_or("");
            if !valid_zone(z) {
                return Err("That time zone isn't known.".into());
            }
            run("timedatectl", &["set-timezone", z], c)
        }
        "password" => {
            let (user, old, new) = (v["user"].as_str().unwrap_or(""), v["old"].as_str().unwrap_or(""), v["new"].as_str().unwrap_or(""));
            // People can only change their own, and must know the current one.
            if name_of(uid).as_deref() != Some(user) && uid != 0 {
                return Err("You can only change your own password.".into());
            }
            if new.is_empty() || new.contains(['\n', '\r', '\0']) {
                return Err("That password can't be used.".into());
            }
            if !check(user, old) {
                std::thread::sleep(std::time::Duration::from_millis(800));
                return Err("The current password isn't right.".into());
            }
            let mut p = Command::new("chpasswd").stdin(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
            p.stdin.take().unwrap().write_all(format!("{user}:{new}\n").as_bytes()).map_err(|e| e.to_string())?;
            let o = p.wait_with_output().map_err(|e| e.to_string())?;
            if o.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&o.stderr).trim().to_string()) }
        }
        _ => Err("That request isn't supported.".into()),
    }
}

fn check(user: &str, pw: &str) -> bool {
    let Ok(mut p) = Command::new("unix_chkpwd").arg(user).arg("nullok").stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() else { return false };
    let mut b = pw.as_bytes().to_vec();
    b.push(0);
    let _ = p.stdin.take().unwrap().write_all(&b);
    p.wait().is_ok_and(|s| s.success())
}

/// Runs a command, passing on what it prints as it goes.
fn run(cmd: &str, args: &[&str], c: &mut UnixStream) -> Result<(), String> {
    let mut p = Command::new(cmd)
        .args(args)
        .env_clear()
        .env("PATH", "/usr/bin")
        .env("LC_ALL", "C")
        .env("HOME", "/root")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{cmd} couldn't start: {e}"))?;
    let err = p.stderr.take().unwrap();
    let errs = std::thread::spawn(move || {
        let mut v = vec![];
        for l in BufReader::new(err).lines().map_while(Result::ok) {
            if !l.trim().is_empty() {
                v.push(l);
            }
        }
        v
    });
    for l in BufReader::new(p.stdout.take().unwrap()).lines().map_while(Result::ok) {
        // Keep going if the app was closed: stopping halfway could break things.
        let _ = writeln!(c, "{}", l.trim_start_matches('@'));
    }
    let s = p.wait().map_err(|e| e.to_string())?;
    let errs = errs.join().unwrap_or_default();
    if s.success() {
        return Ok(());
    }
    let e: Vec<String> = errs.iter().filter(|l| l.starts_with("error")).map(|l| l.trim_start_matches("error: ").to_string()).collect();
    Err(if e.is_empty() { errs.last().cloned().unwrap_or_else(|| format!("{cmd} failed")) } else { e.join(". ") })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn package_names() {
        for p in ["firefox", "gtk4", "libreoffice-fresh", "0ad", "gcc-libs", "r8152@x", "lib32-gcc-libs", "mysql++"] {
            assert!(valid_package(p), "{p}");
        }
        for p in ["", "-Rdd", "--config=/tmp/x", "a b", "a;b", "../x", "A", "x/y", ".hidden", "$(id)"] {
            assert!(!valid_package(p), "{p}");
        }
    }
    #[test]
    fn zones() {
        for z in ["", "../../etc/passwd", "/etc/passwd", "Europe/..", "No/Where", "Europe"] {
            assert!(!valid_zone(z), "{z}");
        }
    }
}
