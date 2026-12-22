//! Chooses what the PC starts next, when Sienna runs directly on it rather
//! than in a window. Windows is always the PC's normal choice; the only thing
//! written here is the one-time request for the very next start.

use sienna_boot::{efi, fat, gpt, KERNEL, START};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::Command;

const VARS: &str = "/sys/firmware/efi/efivars";
const ID: &str = "8be4df61-93ca-11d2-aa0d-00e098032b8c";
type Res<T> = Result<T, String>;

/// A setting's value. The first four bytes are flags.
fn get(name: &str) -> Option<Vec<u8>> {
    fs::read(format!("{VARS}/{name}-{ID}")).ok().filter(|b| b.len() > 4).map(|b| b[4..].to_vec())
}

/// Every start-up entry the PC has.
fn entries() -> Vec<(u16, efi::Entry)> {
    let mut v = vec![];
    for e in fs::read_dir(VARS).into_iter().flatten().flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if let Some(num) = n.strip_prefix("Boot").and_then(|s| s.strip_suffix(ID)).and_then(|s| s.strip_suffix('-')).filter(|s| s.len() == 4).and_then(|s| u16::from_str_radix(s, 16).ok()) {
            if let Some(x) = get(&format!("Boot{num:04X}")).and_then(|b| efi::parse(&b)) {
                v.push((num, x));
            }
        }
    }
    v.sort_by_key(|e| e.0);
    v
}

/// Which entry goes to Windows (or back to Sienna).
fn choose(all: &[(u16, efi::Entry)], order: &[u16], sienna: bool) -> Option<u16> {
    let fits = |e: &efi::Entry| if sienna { e.is_sienna() } else { e.is_windows() };
    // The PC's own order decides if there are several.
    order.iter().find(|n| all.iter().any(|(m, e)| m == *n && fits(e))).copied().or_else(|| all.iter().find(|(_, e)| fits(e)).map(|e| e.0))
}

pub fn restart(sienna: bool) -> Res<()> {
    if !Path::new("/run/sienna-pc").exists() {
        return Err("Sienna is in a window on Windows right now, so Windows is already there.".into());
    }
    let order = get("BootOrder").map(|b| efi::order(&b)).unwrap_or_default();
    let all = entries();
    let n = choose(&all, &order, sienna);
    if sienna {
        let e = n.and_then(|n| all.iter().find(|e| e.0 == n)).ok_or("The PC has no start-up entry for Sienna any more. Use \"Swap to Sienna\" from Windows.")?;
        refresh(&e.1)?;
    }
    if let Some(n) = n {
        let mut b = 7u32.to_le_bytes().to_vec();
        b.extend(n.to_le_bytes());
        let p = format!("{VARS}/BootNext-{ID}");
        if let Err(e) = fs::write(&p, &b) {
            // Without this the PC follows its normal order, which is Windows.
            if sienna {
                return Err(format!("The PC refused the request: {e}"));
            }
        }
    }
    let ok = Command::new("/usr/bin/systemctl").arg("reboot").status().is_ok_and(|s| s.success());
    if ok { Ok(()) } else { Err("Restarting didn't work.".into()) }
}

/// The PC keeps its own copy of Sienna's boot file. After an update here that
/// copy has to follow, or the old one would start with the new system.
fn refresh(e: &efi::Entry) -> Res<()> {
    let new = fs::read("/efi/EFI/BOOT/BOOTX64.EFI").map_err(|e| format!("Sienna's boot file can't be read: {e}"))?;
    let boot = fat::split(&new)?;
    if boot.options != e.options {
        return Err("The start-up settings changed in an update. Go to Windows and use \"Swap to Sienna\" there.".into());
    }
    let id = e.part.ok_or("Sienna's start-up entry is damaged.")?;
    let dev = format!("/dev/disk/by-partuuid/{}", gpt::guid(&id));
    let at = "/run/sienna-start";
    fs::create_dir_all(at).map_err(|e| e.to_string())?;
    let run = |c: &str, a: &[&str]| Command::new(c).args(a).env_clear().env("PATH", "/usr/bin").status().is_ok_and(|s| s.success());
    if !run("mount", &["-t", "vfat", "-o", "umask=0077,nosuid,nodev,noexec", &dev, at]) {
        return Err("The PC's start-up partition can't be opened.".into());
    }
    let r = copy(at, &boot);
    let _ = Command::new("/usr/bin/sync").arg("-f").arg(at).status();
    run("umount", &[at]);
    r
}

fn copy(at: &str, boot: &fat::Boot) -> Res<()> {
    let path = |p: &str| format!("{at}{}", p.replace('\\', "/"));
    let files = [(path(KERNEL), boot.kernel), (path(START), boot.start)];
    if files.iter().all(|(p, b)| fs::read(p).is_ok_and(|x| x == *b)) {
        return Ok(());
    }
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    let c = std::ffi::CString::new(at).unwrap();
    let need = (boot.kernel.len() + boot.start.len()) as u64 + (6 << 20);
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 || s.f_bavail * s.f_frsize < need {
        return Err("The PC's start-up partition is too full for the updated boot files. Go to Windows and use \"Swap to Sienna\" there.".into());
    }
    // Both are written and checked before either replaces the old one.
    let w = || -> std::io::Result<()> {
        for (p, b) in &files {
            let mut f = fs::File::create(format!("{p}.new"))?;
            f.write_all(b)?;
            f.sync_all()?;
            if fs::read(format!("{p}.new"))? != *b {
                return Err(std::io::Error::other("it didn't read back the same"));
            }
        }
        for (p, _) in &files {
            fs::rename(format!("{p}.new"), p)?;
        }
        Ok(())
    };
    w().map_err(|e| {
        for (p, _) in &files {
            let _ = fs::remove_file(format!("{p}.new"));
        }
        format!("The updated boot files can't be written: {e}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn picks_windows_even_when_others_look_alike() {
        let e = |name: &str, file: &str| efi::Entry { active: true, name: name.into(), part: None, file: file.into(), options: String::new() };
        let all = vec![
            (0, e("UEFI: USB Stick", "")),
            (1, e("Windows Boot Manager", "\\EFI\\Microsoft\\Boot\\bootmgfw.efi")),
            (4, e("Windows Boot Manager", "\\EFI\\MICROSOFT\\BOOT\\BOOTMGFW.EFI")),
            (0x10, e("Sienna", KERNEL)),
            (0x11, e("Windows", KERNEL)),
        ];
        assert_eq!(choose(&all, &[4, 1], false), Some(4), "the PC's own order decides");
        assert_eq!(choose(&all, &[], false), Some(1));
        assert_eq!(choose(&all, &[1], true), Some(0x10));
        assert_eq!(choose(&all[..1], &[0], false), None);
    }
}
