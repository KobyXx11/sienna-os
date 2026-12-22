//! "Swap to Sienna.bat": restarts this PC straight into Sienna.
//!
//! What this changes on the PC, and nothing else:
//!   1. The first time, one new drive called "Sienna" in space on the disk that
//!      no partition uses, holding one big file: Sienna's disk.
//!   2. Two start-up files in their own folder, \EFI\Sienna, next to Windows' own.
//!   3. One entry in the PC's start-up list for them, and a request to use it
//!      once. The normal order isn't touched: Windows stays first, so any
//!      other restart, or switching the PC off and on, goes to Windows.
//!   4. Only if the PC ignored that request, and only after a yes: Sienna goes
//!      at the end of the PC's own list, after Windows.
//!
//! Every step is checked before and after. The first surprise stops it.

use crate::{win::wide, wsl, BOX};
use sienna_boot::{efi, fat, gpt, ntfs, read_at, stream, vhd, FILE, KERNEL, MORE, NAME, START};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle, process::CommandExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::*,
    Security::{Authorization::ConvertSidToStringSidW, *},
    Storage::FileSystem::*,
    System::{Console::*, Ioctl::*, RestartManager::*, SystemInformation::*, Threading::*, WindowsProgramming::*, IO::DeviceIoControl},
};

pub(crate) type Res<T> = Result<T, String>;

pub(crate) const MB: u64 = 1 << 20;
pub(crate) const GB: u64 = 1 << 30;
/// Less than this isn't worth setting up.
pub(crate) const SMALLEST: u64 = 24 * GB;
const LARGEST: u64 = 500 * GB;
/// Left free after the new drive, in sectors, so Windows never has to refuse.
/// It's also how a drive made by this is recognised later.
pub(crate) const SPARE: u64 = MB / 512;
/// What Sienna's disk file is called until everything on it has been checked.
const UNFINISHED: &str = "sienna-new.vhd";
/// Leftovers of earlier tries on the Sienna drive all start like this.
const LEFTOVER: &str = "sienna-";
/// Kept free on the Sienna drive: below 200 MB Windows keeps warning about it.
pub(crate) const SLACK: u64 = 512 * MB;
const LOG: &str = "Sienna swap log.txt";
const FIRMWARE: &str = "{8BE4DF61-93CA-11D2-AA0D-00E098032B8C}";

// ------------------------------------------------------------ the console

/// The black window: text out, answers in, and a copy for the log.
pub(crate) struct Con {
    out: File,
    inp: File,
    pub(crate) log: String,
}

impl Con {
    pub(crate) fn open(title: &str) -> std::io::Result<Self> {
        unsafe {
            if AttachConsole(ATTACH_PARENT_PROCESS) == 0 {
                AllocConsole();
            }
            SetConsoleTitleW(wide(title).as_ptr());
        }
        let f = |n: &str| OpenOptions::new().read(true).write(true).share_mode(3).open(n);
        Ok(Self { out: f("CONOUT$")?, inp: f("CONIN$")?, log: String::new() })
    }
    pub(crate) fn put(&mut self, s: &str) {
        let w: Vec<u16> = s.encode_utf16().collect();
        let mut n = 0;
        unsafe { WriteConsoleW(self.out.as_raw_handle(), w.as_ptr() as *const _, w.len() as u32, &mut n, null()) };
    }
    pub(crate) fn say(&mut self, s: &str) {
        self.log += &format!("{s}\r\n");
        self.put(&format!("{s}\r\n"));
    }
    /// Goes in the log only.
    pub(crate) fn note(&mut self, s: &str) {
        self.log += &format!("    [{s}]\r\n");
    }
    pub(crate) fn ask(&mut self, q: &str) -> String {
        self.put(q);
        let mut b = [0u16; 256];
        let mut n = 0;
        unsafe {
            FlushConsoleInputBuffer(self.inp.as_raw_handle());
            ReadConsoleW(self.inp.as_raw_handle(), b.as_mut_ptr() as *mut _, 255, &mut n, null());
        }
        let a = String::from_utf16_lossy(&b[..n as usize]).trim().to_lowercase();
        self.log += &format!("{q}{a}\r\n");
        a
    }
    /// For tests: shows nothing and hears nothing.
    #[cfg(test)]
    pub(crate) fn nobody() -> Self {
        Con { out: File::open("NUL").unwrap(), inp: File::open("NUL").unwrap(), log: String::new() }
    }
    /// Only a clear yes counts.
    pub(crate) fn yes(&mut self, q: &str) -> bool {
        matches!(self.ask(&format!("{q} Type yes or no, then Enter: ")).as_str(), "yes" | "y" | "si" | "sí")
    }
}

// ------------------------------------------------------------- the disk

/// A whole disk, opened for reading only.
pub(crate) struct Disk<D> {
    pub(crate) d: D,
    pub(crate) size: u64,
}

impl<D: Read + Seek> Disk<D> {
    pub(crate) fn table(&mut self) -> Res<gpt::Table> {
        let (d, size) = (&mut self.d, self.size);
        gpt::table(|at, n| read_at(d, at, n), size)
    }
    /// The Windows partition that has Sienna's disk file on it.
    fn sienna(&mut self, t: &gpt::Table) -> Res<Option<(gpt::Part, ntfs::File)>> {
        let mut hit = None;
        for p in &t.parts {
            let Ok(mut v) = ntfs::Volume::open(&mut self.d, p.start * 512) else { continue };
            // A drive whose top folder can't be read isn't the plain one made here.
            let Ok(Some(id)) = v.lookup(FILE) else { continue };
            let f = v.file(id).map_err(|e| format!("Sienna's disk file can't be used: {e}"))?;
            if hit.replace((p.clone(), f)).is_some() {
                return Err("there are two drives with a Sienna disk on them. Remove one first".into());
            }
        }
        Ok(hit)
    }
}

/// The partitions, for the log.
pub(crate) fn list(t: &gpt::Table) -> String {
    t.parts.iter().map(|p| format!("{}: {}+{} {}", p.number, p.start, p.len, &gpt::guid(&p.id)[..8])).collect::<Vec<_>>().join(", ")
}

/// Where a new drive would go, in sectors: the biggest space nothing uses.
fn place(t: &gpt::Table) -> (u64, u64) {
    t.gap().map_or((0, 0), |(start, len)| (start, len.saturating_sub(SPARE).min(LARGEST / 512)))
}

/// A drive from an earlier run that didn't get to the end: an ordinary
/// partition exactly where this would put one if it weren't there.
fn left_over(t: &gpt::Table) -> Option<gpt::Part> {
    let without = |id| gpt::Table { parts: t.parts.iter().filter(|q| q.id != id).cloned().collect(), first: t.first, last: t.last };
    t.parts.iter().find(|p| p.kind == gpt::BASIC && p.len * 512 >= SMALLEST && place(&without(p.id)) == (p.start, p.len)).cloned()
}

/// Every partition that was there still is, in exactly the same place. Only its
/// line in the list may differ: Windows keeps that list in the order things are
/// on the disk, so the lines after a new partition move down.
pub(crate) fn untouched(before: &gpt::Table, after: &gpt::Table) -> Res<()> {
    for p in &before.parts {
        if !after.parts.iter().any(|q| (q.id, q.kind, q.start, q.len) == (p.id, p.kind, p.start, p.len)) {
            return Err(format!("the partition at {} isn't the same as before", gb(p.start * 512)));
        }
    }
    Ok(())
}

/// What must be true after making a partition: the others are untouched, and
/// there's one new one, exactly where it was meant to go.
pub(crate) fn only_added(before: &gpt::Table, after: &gpt::Table, start: u64, len: u64) -> Res<gpt::Part> {
    untouched(before, after)?;
    let new: Vec<_> = after.parts.iter().filter(|p| !before.parts.iter().any(|b| b.id == p.id)).collect();
    match new.as_slice() {
        [p] if p.start == start && p.len == len && p.kind == gpt::BASIC => Ok((*p).clone()),
        [p] => Err(format!("the new drive is at {}+{} instead of {start}+{len}", p.start, p.len)),
        v => Err(format!("{} new partitions appeared instead of one", v.len())),
    }
}

/// Windows commands that put exactly this partition in $p, or stop. They go by
/// its place, size and id, never by a number: Windows' own numbers aren't
/// always the ones on the disk.
pub(crate) fn exactly(disk: u32, p: &gpt::Part) -> String {
    format!(
        "$p = @(Get-Partition -DiskNumber {disk} | Where-Object {{ $_.Offset -eq {} }}); if ($p.Count -ne 1 -or $p[0].Size -ne {} -or $p[0].Guid -ne '{{{}}}') {{ throw 'the drive for Sienna is not where it was' }}; $p = $p[0]",
        p.start * 512,
        p.len * 512,
        gpt::guid(&p.id)
    )
}

/// What Windows finds on a partition: the kind of file system and its name.
/// Both are empty for one that was never formatted.
pub(crate) fn contents(disk: u32, p: &gpt::Part) -> Res<(String, String)> {
    let s = powershell(&format!("{}; $v = $p | Get-Volume -ErrorAction SilentlyContinue; if ($v) {{ [string]$v.FileSystemType + '|' + $v.FileSystemLabel }}", exactly(disk, p)))?;
    let (kind, name) = s.split_once('|').unwrap_or((&s, ""));
    Ok(if matches!(kind, "" | "Unknown" | "RAW") { Default::default() } else { (kind.to_string(), name.to_string()) })
}

fn control(h: HANDLE, code: u32, out: &mut [u64]) -> bool {
    let mut n = 0;
    unsafe { DeviceIoControl(h, code, null(), 0, out.as_mut_ptr() as *mut _, (out.len() * 8) as u32, &mut n, null_mut()) != 0 }
}

/// Which disk a drive letter is on, and where on it, in bytes.
pub(crate) fn where_is(letter: char) -> Option<(u32, u64, u64)> {
    place_of(&format!(r"\\.\{letter}:"))
}

/// The address Windows gives a partition by its unique id, letter or not.
fn address(p: &gpt::Part) -> String {
    format!(r"\\?\Volume{{{}}}", gpt::guid(&p.id))
}

/// The same for any drive's address, without a \ at the end.
fn place_of(address: &str) -> Option<(u32, u64, u64)> {
    let f = OpenOptions::new().access_mode(0).share_mode(7).open(address).ok()?;
    let mut b = [0u64; 64];
    // One piece only; drives spread over several disks aren't for us.
    if !control(f.as_raw_handle(), IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, &mut b) || b[0] as u32 != 1 {
        return None;
    }
    Some((b[1] as u32, b[2], b[3]))
}

pub(crate) fn open_disk(n: u32) -> Res<Disk<File>> {
    let f = OpenOptions::new().read(true).share_mode(7).open(format!(r"\\.\PhysicalDrive{n}")).map_err(|e| format!("the disk can't be read: {e}"))?;
    let mut b = [0u64; 16];
    if !control(f.as_raw_handle(), IOCTL_DISK_GET_LENGTH_INFO, &mut b) {
        return Err("the disk's size can't be read".into());
    }
    let size = b[0];
    if !control(f.as_raw_handle(), IOCTL_DISK_GET_DRIVE_GEOMETRY, &mut b) || (b[2] >> 32) as u32 != 512 {
        return Err("this kind of disk isn't supported".into());
    }
    Ok(Disk { d: f, size })
}

pub(crate) fn letters() -> Vec<char> {
    let m = unsafe { GetLogicalDrives() };
    (0..26u8).filter(|i| m & 1 << i != 0).map(|i| (b'A' + i) as char).collect()
}
pub(crate) fn free_letter(wish: &str) -> Res<char> {
    let used = letters();
    wish.chars().find(|c| !used.contains(c)).ok_or("there's no free drive letter".into())
}
pub(crate) fn room(p: &str) -> Res<u64> {
    let mut n = 0;
    if unsafe { GetDiskFreeSpaceExW(wide(p).as_ptr(), null_mut(), null_mut(), &mut n) } == 0 {
        return Err(format!("the free space of {p} can't be read"));
    }
    Ok(n)
}

// --------------------------------------------------------- the firmware

/// Switches on one of the special rights administrators have.
pub(crate) fn privilege(name: &str) -> Res<()> {
    unsafe {
        let mut t: HANDLE = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut t) == 0 {
            return Err("Windows didn't say which rights this has".into());
        }
        let mut p = TOKEN_PRIVILEGES { PrivilegeCount: 1, Privileges: [LUID_AND_ATTRIBUTES { Luid: LUID { LowPart: 0, HighPart: 0 }, Attributes: SE_PRIVILEGE_ENABLED }] };
        LookupPrivilegeValueW(null(), wide(name).as_ptr(), &mut p.Privileges[0].Luid);
        AdjustTokenPrivileges(t, 0, &p, 0, null_mut(), null_mut());
        let e = GetLastError();
        CloseHandle(t);
        if e != 0 { Err("this needs administrator rights".into()) } else { Ok(()) }
    }
}

/// Reads one of the firmware's settings. None if it doesn't exist.
fn setting(name: &str) -> Res<Option<Vec<u8>>> {
    let mut b = vec![0u8; 16 * 1024];
    let n = unsafe { GetFirmwareEnvironmentVariableW(wide(name).as_ptr(), wide(FIRMWARE).as_ptr(), b.as_mut_ptr() as *mut _, b.len() as u32) };
    if n == 0 {
        return match unsafe { GetLastError() } {
            ERROR_ENVVAR_NOT_FOUND => Ok(None),
            0 => Ok(Some(vec![])),
            e => Err(format!("the PC's start-up settings can't be read ({name}, error {e})")),
        };
    }
    b.truncate(n as usize);
    Ok(Some(b))
}

/// Writes a setting and reads it back. None removes it.
fn change(name: &str, v: Option<&[u8]>) -> Res<()> {
    let (p, n) = v.map_or((null(), 0), |v| (v.as_ptr(), v.len()));
    // Kept when the PC is off, and readable while it starts.
    let ok = unsafe { SetFirmwareEnvironmentVariableExW(wide(name).as_ptr(), wide(FIRMWARE).as_ptr(), p as *const _, n as u32, 7) };
    if ok == 0 && !(v.is_none() && unsafe { GetLastError() } == ERROR_ENVVAR_NOT_FOUND) {
        return Err(format!("the PC refused a start-up setting ({name}, error {})", unsafe { GetLastError() }));
    }
    if setting(name)?.as_deref() != v {
        return Err(format!("the PC didn't keep a start-up setting ({name})"));
    }
    Ok(())
}

/// The start-up order with Sienna at the very end, or without it. Everything
/// else keeps its place.
fn with_last(order: &[u16], n: u16) -> Vec<u8> {
    order.iter().filter(|o| **o != n).chain([&n]).flat_map(|o| o.to_le_bytes()).collect()
}
fn without(order: &[u16], n: u16) -> Vec<u8> {
    order.iter().filter(|o| **o != n).flat_map(|o| o.to_le_bytes()).collect()
}

fn boot_name(n: u16) -> String {
    format!("Boot{n:04X}")
}

/// Which number to use for Sienna's entry: one made earlier, or a free one.
/// `all` lists every entry there is. Never one that belongs to anything else.
fn pick_entry(all: &[(u16, Vec<u8>)], order: &[u16]) -> Option<u16> {
    let ours = |b: &[u8]| efi::parse(b).is_some_and(|e| e.is_sienna());
    all.iter().find(|(_, b)| ours(b)).map(|e| e.0).or_else(|| (0x10..0x100).find(|n| !order.contains(n) && !all.iter().any(|e| e.0 == *n)))
}

// ------------------------------------------------------------ helpers

pub fn elevated() -> bool {
    unsafe {
        let mut t: HANDLE = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut t) == 0 {
            return false;
        }
        let (mut e, mut n) = (TOKEN_ELEVATION { TokenIsElevated: 0 }, 0);
        GetTokenInformation(t, TokenElevation, &mut e as *mut _ as *mut _, 4, &mut n);
        CloseHandle(t);
        e.TokenIsElevated != 0
    }
}

pub(crate) fn system(exe: &str) -> PathBuf {
    PathBuf::from(std::env::var("SystemRoot").unwrap_or(r"C:\Windows".into())).join("System32").join(exe)
}

/// Runs Windows' own disk commands. Err has their message.
pub(crate) fn powershell(script: &str) -> Res<String> {
    let s = format!("$ErrorActionPreference='Stop'; $ProgressPreference='SilentlyContinue'; try {{ {script} }} catch {{ [Console]::Error.WriteLine($_.Exception.Message); exit 1 }}");
    let o = Command::new(system(r"WindowsPowerShell\v1.0\powershell.exe")).args(["-NoProfile", "-NonInteractive", "-Command", &s]).creation_flags(crate::NO_WINDOW).stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
    if !o.status.success() {
        return Err(format!("Windows' disk tools said: {}", String::from_utf8_lossy(&o.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
}

/// Runs a command as root inside Sienna's WSL box; each line goes to `line`.
pub(crate) fn in_box(args: &[&str], mut line: impl FnMut(&str)) -> Res<()> {
    let mut a = vec!["-d", BOX, "-u", "root", "--"];
    a.extend(args);
    let mut c = wsl(&a).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("WSL couldn't start: {e}"))?;
    let err = c.stderr.take().unwrap();
    let errors = std::thread::spawn(move || {
        let mut s = vec![];
        let _ = BufReader::new(err).read_to_end(&mut s);
        String::from_utf8_lossy(&s).replace('\0', "")
    });
    for l in BufReader::new(c.stdout.take().unwrap()).lines().map_while(Result::ok) {
        line(l.trim_end());
    }
    let ok = c.wait().map_err(|e| e.to_string())?.success();
    let e = errors.join().unwrap_or_default();
    if ok { Ok(()) } else { Err(e.trim().lines().last().unwrap_or("it stopped without saying why").to_string()) }
}

/// The start-up partition, opened for as long as this lives.
struct StartUp {
    /// Its address, without a \ at the end.
    at: String,
    /// Only if it had to borrow one.
    letter: Option<char>,
}
impl StartUp {
    fn open(disk: u32, p: &gpt::Part) -> Res<Self> {
        let right = |s: &Self| place_of(&s.at).map(|w| (w.0, w.1)) == Some((disk, p.start * 512)) && s.path(r"\EFI\Microsoft\Boot\bootmgfw.efi").exists();
        let direct = Self { at: address(p), letter: None };
        if right(&direct) {
            return Ok(direct);
        }
        // Windows' own tool for it, which needs a drive letter.
        let l = free_letter("ZYXWVUTRQPONMLKJIHG")?;
        let ok = Command::new(system("mountvol.exe")).args([&format!("{l}:"), "/S"]).creation_flags(crate::NO_WINDOW).stdout(Stdio::null()).status().is_ok_and(|s| s.success());
        if !ok {
            return Err("the start-up partition can't be opened".into());
        }
        let s = Self { at: format!(r"\\.\{l}:"), letter: Some(l) };
        for _ in 0..6 {
            if right(&s) {
                return Ok(s);
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        Err("the start-up partition isn't the one Windows starts from".into())
    }
    fn path(&self, p: &str) -> PathBuf {
        PathBuf::from(match self.letter {
            Some(l) => format!("{l}:{p}"),
            None => format!("{}{p}", self.at),
        })
    }
}
impl Drop for StartUp {
    fn drop(&mut self) {
        if let Some(l) = self.letter {
            let _ = Command::new(system("mountvol.exe")).args([&format!("{l}:"), "/D"]).creation_flags(crate::NO_WINDOW).stdout(Stdio::null()).stderr(Stdio::null()).status();
            forget_letter(l);
        }
    }
}

/// Takes a borrowed drive letter away again if it's still there.
fn forget_letter(l: char) {
    let (name, mut to) = (wide(&format!("{l}:")), [0u16; 512]);
    unsafe {
        if QueryDosDeviceW(name.as_ptr(), to.as_mut_ptr(), to.len() as u32) != 0 {
            DefineDosDeviceW(DDD_RAW_TARGET_PATH | DDD_REMOVE_DEFINITION | DDD_EXACT_MATCH_ON_REMOVE, name.as_ptr(), to.as_ptr());
        }
    }
}

/// Tries again for up to this many seconds.
pub(crate) fn patiently<T>(c: &mut Con, seconds: u32, mut f: impl FnMut() -> Res<T>) -> Res<T> {
    for i in 0.. {
        match f() {
            Err(_) if i < seconds * 2 => {
                if i == 4 {
                    c.say("  Waiting for Windows...");
                }
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
            r => return r,
        }
    }
    unreachable!()
}

/// Which programs have a file open, as far as Windows tells.
pub(crate) fn who_has(p: &Path) -> String {
    let mut names = vec![];
    unsafe {
        let (mut s, mut key) = (0, [0u16; CCH_RM_SESSION_KEY as usize + 1]);
        if RmStartSession(&mut s, 0, key.as_mut_ptr()) != ERROR_SUCCESS {
            return String::new();
        }
        let w = wide(&p.to_string_lossy());
        let mut l: Vec<RM_PROCESS_INFO> = vec![std::mem::zeroed(); 64];
        let (mut all, mut n, mut why) = (0, l.len() as u32, 0);
        if RmRegisterResources(s, 1, &w.as_ptr(), 0, null(), 0, null()) == ERROR_SUCCESS && RmGetList(s, &mut all, &mut n, l.as_mut_ptr(), &mut why) == ERROR_SUCCESS {
            for i in &l[..n as usize] {
                let t: Vec<u16> = i.strAppName.iter().copied().take_while(|c| *c != 0).collect();
                names.push(format!("{} ({})", String::from_utf16_lossy(&t), i.Process.dwProcessId));
            }
        }
        RmEndSession(s);
    }
    names.join(", ")
}

/// Whether a disk of this size is connected to Sienna's WSL box right now.
pub fn connected(bytes: u64) -> bool {
    in_box(&["sh", "-c", &format!("lsblk -bdnro SIZE | grep -qx {bytes}")], |_| {}).is_ok()
}

/// Opens a file so that nobody can change it meanwhile. Others may have it open
/// to look at, but not to write to.
pub(crate) fn unchanging(p: &Path) -> std::io::Result<File> {
    OpenOptions::new().read(true).share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE).open(p)
}

/// Whether anything uses Sienna's disk right now: its window, a copy or an update.
pub fn busy() -> bool {
    in_box(&["flock", "-n", "/run/sienna-disk.lock", "true"], |_| {}).is_err()
}

/// Opens Sienna's finished disk file that way. Windows' own services can keep a
/// big new file open for minutes, and that does no harm.
fn hold(c: &mut Con, p: &Path) -> Res<File> {
    if let Ok(f) = unchanging(p) {
        return Ok(f);
    }
    let e = |e: std::io::Error, who: &str| format!("Sienna's disk is in use{}. Close Sienna's window, wait a minute and try again ({e})", if who.is_empty() { String::new() } else { format!(" by {who}") });
    let size = fs::metadata(p).map_err(|x| e(x, ""))?.len().saturating_sub(vhd::FOOTER);
    if connected(size) {
        // Left connected to WSL. This must not disconnect it: with
        // administrator rights that goes wrong, and WSL is stuck afterwards.
        // Nobody uses it, so it can stay like that; the restart ends it.
        c.note("the disk is still connected to WSL");
        return if busy() { Err("Sienna is still open in its window".into()) } else { File::open(p).map_err(|x| e(x, "")) };
    }
    if let Ok(f) = patiently(c, 20, || unchanging(p).map_err(|e| e.to_string())) {
        return Ok(f);
    }
    let who = who_has(p);
    c.note(&format!("somebody could change the disk file: [{who}]"));
    File::open(p).map_err(|x| e(x, &who))
}

/// Gives the person using this PC full access to a file. Files made with
/// administrator rights belong to the administrators, and WSL then refuses to
/// connect them for Sienna's window.
pub(crate) fn give_access(p: &Path) -> Res<()> {
    let sid = my_id().ok_or("Windows didn't say who you are")?;
    let o = Command::new(system("icacls.exe")).arg(p).args(["/grant", &format!("*{sid}:F"), "/q"]).creation_flags(crate::NO_WINDOW).stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
    if o.status.success() { Ok(()) } else { Err(format!("you couldn't be given access to {}: {}", p.display(), String::from_utf8_lossy(&o.stderr).trim())) }
}

/// The id Windows has for the person running this.
fn my_id() -> Option<String> {
    unsafe {
        let mut t: HANDLE = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut t) == 0 {
            return None;
        }
        let (mut b, mut n) = ([0u64; 32], 0);
        let ok = GetTokenInformation(t, TokenUser, b.as_mut_ptr() as *mut _, std::mem::size_of_val(&b) as u32, &mut n);
        CloseHandle(t);
        let mut s: *mut u16 = null_mut();
        if ok == 0 || ConvertSidToStringSidW((*(b.as_ptr() as *const TOKEN_USER)).User.Sid, &mut s) == 0 {
            return None;
        }
        let len = (0..200).take_while(|i| *s.add(*i) != 0).count();
        let id = String::from_utf16_lossy(std::slice::from_raw_parts(s, len));
        LocalFree(s as *mut _);
        Some(id)
    }
}

/// Things on the Sienna drive that this didn't put there.
fn strangers(root: &Path) -> Res<Vec<String>> {
    const OURS: [&str; 6] = ["System Volume Information", "$RECYCLE.BIN", LOG, "Sienna OS.exe", "Swap to Sienna.bat", "About this drive.txt"];
    let l = fs::read_dir(root).map_err(|e| format!("the Sienna drive can't be read: {e}"))?;
    let names = l.flatten().map(|e| e.file_name().to_string_lossy().into_owned());
    Ok(names.filter(|n| !n.starts_with(LEFTOVER) && !OURS.iter().any(|o| o.eq_ignore_ascii_case(n))).collect())
}

/// How big Sienna's disk can be on this drive, counting an unfinished one that
/// is there already.
fn size_for(root: &Path) -> Res<u64> {
    let have = fs::metadata(root.join(UNFINISHED)).map_or(0, |m| m.len());
    Ok((room(&root.to_string_lossy())? + have).saturating_sub(SLACK) / MB * MB)
}

/// Makes Windows drop everything it has open on a drive. What was deleted but
/// still in use somewhere is really gone afterwards.
fn let_go(l: char) -> Res<()> {
    let f = OpenOptions::new().read(true).write(true).share_mode(3).open(format!(r"\\.\{l}:")).map_err(|e| e.to_string())?;
    if control(f.as_raw_handle(), FSCTL_DISMOUNT_VOLUME, &mut []) { Ok(()) } else { Err(std::io::Error::last_os_error().to_string()) }
}

const ASKED: &str = "going to Sienna, asked at ";

/// Whether the PC was restarted for Sienna but never got there, going by the
/// notes of earlier runs. `state` changes every time Sienna's disk is used;
/// `up_since` is when Windows was last started.
fn never_arrived(log: &str, state: &str, up_since: u64) -> bool {
    let Some(i) = log.rfind(ASKED) else { return false };
    let mut w = log[i + ASKED.len()..].split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty());
    let (at, was) = (w.next().and_then(|s| s.parse::<u64>().ok()), w.next());
    at.is_some_and(|t| t < up_since) && was == Some(state)
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |t| t.as_secs())
}

pub(crate) fn gb(bytes: u64) -> String {
    format!("{:.0} GB", bytes as f64 / GB as f64)
}

// ---------------------------------------------------------------- the swap

pub fn run(args: &[String]) -> i32 {
    let Ok(mut c) = Con::open("Swap to Sienna") else { return 1 };
    c.say("");
    c.say("  Swap to Sienna");
    c.say("  --------------");
    let mut drive = None;
    let r = if args.iter().any(|a| a == "remove") { remove(&mut c) } else { go(&mut c, &mut drive) };
    if let Err(e) = &r {
        c.say("");
        c.say(&format!("  Stopped: {e}."));
        c.say("  Windows will start normally, as always.");
    }
    let at = drive.map_or(std::env::temp_dir(), |l: char| PathBuf::from(format!(r"{l}:\"))).join(LOG);
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&at) {
        let _ = f.write_all(c.log.as_bytes());
    }
    c.ask("\r\n  Press Enter to close this window. ");
    r.is_err() as i32
}

/// What the checks found out about this PC.
struct Pc {
    disk: u32,
    d: Disk<File>,
    table: gpt::Table,
    start_up: gpt::Part,
    secure: bool,
}

fn look(c: &mut Con) -> Res<Pc> {
    if !elevated() {
        return Err("this needs administrator rights. Start it with \"Swap to Sienna.bat\"".into());
    }
    let mut kind = 0;
    if unsafe { GetFirmwareType(&mut kind) } == 0 || kind != FirmwareTypeUefi {
        return Err("this PC starts in an old way (BIOS) that Sienna can't use".into());
    }
    privilege("SeSystemEnvironmentPrivilege")?;
    let sys = std::env::var("SystemDrive").ok().and_then(|s| s.chars().next()).unwrap_or('C');
    let (disk, at, _) = where_is(sys).ok_or("the disk Windows is on can't be found")?;
    let mut d = open_disk(disk)?;
    let table = d.table()?;
    let windows = table.parts.iter().find(|p| p.start * 512 == at).ok_or("Windows' own partition isn't where it should be")?.clone();
    let mut efis = table.parts.iter().filter(|p| p.kind == gpt::EFI);
    let (Some(start_up), None) = (efis.next().cloned(), efis.next()) else { return Err("this disk doesn't have exactly one start-up partition".into()) };
    let head = read_at(&mut d.d, windows.start * 512, 512).map_err(|e| e.to_string())?;
    if &head[3..11] == b"-FVE-FS-" {
        return Err("Windows' drive is encrypted (BitLocker). Changing how the PC starts could make Windows ask for its recovery key, so this doesn't go any further".into());
    }
    // Windows has to be the normal choice, or "going back" wouldn't.
    let order = setting("BootOrder")?.map(|b| efi::order(&b)).unwrap_or_default();
    // Entries that are switched off don't count; the PC skips them.
    let first = order.iter().filter_map(|n| setting(&boot_name(*n)).ok().flatten()).filter_map(|b| efi::parse(&b)).find(|e| e.active);
    if !first.as_ref().is_some_and(|e| e.is_windows()) {
        return Err(format!("this PC doesn't start Windows first (it starts {}). Put Windows first in the BIOS boot order, then try again", first.map_or("something unknown".into(), |e| format!("\"{}\"", e.name))));
    }
    let secure = setting("SecureBoot")?.is_some_and(|v| v == [1]);
    // Sienna refuses to start while Windows is asleep; see that the check works.
    let awake = ntfs::Volume::open(&mut d.d, windows.start * 512).and_then(|mut v| Ok((v.list_pieces(), v.asleep()?)));
    c.note(&format!("Windows' drive: (pieces in its file list, asleep) = {awake:?}"));
    c.note(&format!("disk {disk}, partitions {}", list(&table)));
    c.note(&format!("start-up partition {}, secure start-up {secure}, boot order {order:04X?}", start_up.number));
    c.say("  This PC is suitable. Windows starts first, and that won't change.");
    Ok(Pc { disk, d, table, start_up, secure })
}

fn go(c: &mut Con, drive: &mut Option<char>) -> Res<()> {
    let mut pc = look(c)?;
    let r = steps(c, &mut pc, drive);
    if let Err(e) = &r {
        c.note(&format!("stopped: {e}"));
        survey(c, &mut pc);
    }
    r
}

/// After something went wrong: how all the other steps would do, for the log.
/// The only thing this writes is a tiny file in Sienna's own start-up folder,
/// which it removes again.
fn survey(c: &mut Con, pc: &mut Pc) {
    c.note("--- everything else, for whoever looks into this");
    let run = |a: &[&str]| wsl(a).output().map(|o| (String::from_utf8_lossy(&o.stdout) + String::from_utf8_lossy(&o.stderr)).replace('\0', "").trim().replace("\r\n", "; ").replace('\n', "; ")).unwrap_or_else(|e| e.to_string());
    c.note(&format!("WSL: {}", run(&["--version"])));
    c.note(&format!("running: {}", run(&["--list", "--running", "--quiet"])));
    c.note(&format!("its disks: {}; in use: {}", run(&["-d", BOX, "-u", "root", "--", "lsblk", "-bdnro", "NAME,SIZE"]), busy()));
    for l in letters() {
        let root = PathBuf::from(format!(r"{l}:\"));
        if where_is(l).is_some_and(|w| w.0 == pc.disk && l != 'C') {
            let all: Vec<String> = fs::read_dir(&root).into_iter().flatten().flatten().map(|e| format!("{} ({})", e.file_name().to_string_lossy(), e.metadata().map_or(0, |m| m.len()))).collect();
            c.note(&format!("{l}: {} MB free, {}", room(&root.to_string_lossy()).unwrap_or(0) / MB, all.join(", ")));
        }
    }
    let t = pc.d.table();
    c.note(&format!("partitions {:?}", t.as_ref().map(list)));
    if let Ok(t) = t {
        c.note(&format!("Sienna's file from below: {:?}", pc.d.sienna(&t).map(|x| x.map(|(p, f)| (p.number, f.size, f.written, f.pieces.len(), f.pieces.first().copied())))));
    }
    match StartUp::open(pc.disk, &pc.start_up) {
        Err(e) => c.note(&format!("start-up partition: {e}")),
        Ok(s) => {
            let dirs = |p: &str| fs::read_dir(s.path(p)).into_iter().flatten().flatten().map(|e| format!("{} ({})", e.file_name().to_string_lossy(), e.metadata().map_or(0, |m| m.len()))).collect::<Vec<_>>().join(", ");
            c.note(&format!("start-up partition at {}: {} MB free; {}; Sienna's: {}", s.at, room(&s.path("\\").to_string_lossy()).unwrap_or(0) / MB, dirs(r"\EFI"), dirs(r"\EFI\Sienna")));
            let (d, p) = (s.path(r"\EFI\Sienna"), s.path(r"\EFI\Sienna\try.new"));
            let was = d.exists();
            let r = fs::create_dir_all(&d).and_then(|()| fs::write(&p, b"Sienna")).and_then(|()| fs::read(&p)).map(|b| b == b"Sienna");
            c.note(&format!("writing there: {r:?}; finishing: {:?}; removing: {:?}", flush(&s.at), fs::remove_file(&p)));
            if !was {
                let _ = fs::remove_dir(&d);
            }
        }
    }
    let names: Vec<String> = (0..0x40).filter_map(|n| setting(&boot_name(n)).ok().flatten().and_then(|b| efi::parse(&b)).map(|e| format!("{n:04X} {:?}{}", e.name, if e.active { "" } else { " (off)" }))).collect();
    c.note(&format!("start-up entries: {}; current {:?}, next {:?}", names.join(", "), setting("BootCurrent"), setting("BootNext")));
}

fn steps(c: &mut Con, pc: &mut Pc, drive: &mut Option<char>) -> Res<()> {
    // Whatever Windows still remembers about Sienna's drive goes to the disk
    // first, because parts of this look at the disk itself.
    let mut on = shared_disk().and_then(|(p, _)| p.chars().next());
    if let Some(l) = on {
        flush(&format!(r"\\.\{l}:"))?;
    }
    // Only if neither Windows nor the disk itself shows Sienna's file.
    if on.is_none() && pc.d.sienna(&pc.table)?.is_none() {
        close_window(c)?;
        on = set_up(c, pc)?;
        if on.is_none() {
            return Ok(());
        }
        // The lines in the list may have moved, so look everything up again.
        pc.table = pc.d.table()?;
        pc.start_up = pc.table.parts.iter().find(|p| p.id == pc.start_up.id).cloned().ok_or("the start-up partition can't be found any more")?;
    }
    // Windows may still be writing down where a new file is.
    let (part, file) = patiently(c, if on.is_some() { 20 } else { 0 }, || {
        if let Some(l) = on {
            flush(&format!(r"\\.\{l}:"))?;
        }
        match pc.d.sienna(&pc.table)? {
            Some((_, f)) if f.written != f.size => Err("Sienna's disk file was never completely written".into()),
            Some(x) => Ok(x),
            None => Err("the new drive can't be found".to_string()),
        }
    })?;
    let letter = letters().into_iter().find(|l| where_is(*l).is_some_and(|w| (w.0, w.1) == (pc.disk, part.start * 512))).ok_or("the Sienna drive has no letter. Give it one in Windows' Disk Management")?;
    *drive = Some(letter);
    let path = PathBuf::from(format!(r"{letter}:\{FILE}"));
    close_window(c)?;
    let mut own = hold(c, &path)?;
    let (boot, state) = check_disk(pc, &part, &file, &mut own)?;
    let boot = fat::split(&boot)?;
    let before = fs::read_to_string(format!(r"{letter}:\{LOG}")).unwrap_or_default();
    let lost = never_arrived(&before, &state, now().saturating_sub(unsafe { GetTickCount64() } / 1000));
    c.say("  Sienna's disk is complete and in order.");
    if let Err(e) = give_access(&path) {
        c.note(&e);
    }
    if let Some((p, _)) = more_disk() {
        extra(c, pc, &p).map_err(|e| format!("the drive with your Sienna files ({}) has a problem: {e}", &p[..2]))?;
    }
    programs(c, letter);
    start_files(c, pc, &boot)?;
    if pc.secure {
        return secure_help(c);
    }
    let n = entry(c, &pc.start_up, &boot.options)?;
    if lost {
        on_the_list(c, n)?;
    }
    change("BootNext", Some(&n.to_le_bytes()))?;
    c.say("  Ready. The next restart goes to Sienna, and the one after that to Windows.");
    c.say("  If you end up in Windows again instead, nothing is broken: run this once");
    c.say("  more and it will tell you what to do.");
    c.say("");
    c.say("  Save your work first: Windows will close everything.");
    if !c.yes("  Restart into Sienna now?") {
        change("BootNext", None)?;
        c.say("  Okay. Nothing will happen, and the next restart goes to Windows.");
        return Ok(());
    }
    drop(own);
    c.note(&format!("{ASKED}{} {state}", now()));
    restart(c, &["/r", "/t", "3"])
}

/// Some BIOSes only start what's on their own list, whatever they're asked to
/// do once. Sienna can go at the end of it, where nothing changes for Windows.
fn on_the_list(c: &mut Con, n: u16) -> Res<()> {
    let order = setting("BootOrder")?.map(|b| efi::order(&b)).unwrap_or_default();
    c.say("");
    if order.is_empty() || order.contains(&n) {
        c.say("  Last time, this PC didn't get to Sienna. If that happens again: switch the");
        c.say("  PC on, press F11 a few times (on MSI boards) and pick Sienna from the list.");
        c.say("");
        return Ok(());
    }
    c.say("  Last time, this PC didn't get to Sienna. Some BIOSes only start what is on");
    c.say("  their own list. Sienna can be added at the end of that list, after Windows.");
    c.say("  Windows stays first, so switching the PC on still goes to Windows.");
    c.say("");
    if c.yes("  Add Sienna at the end of the list?") {
        change("BootOrder", Some(&with_last(&order, n)))?;
        c.say("  Added, after Windows.");
        c.note(&format!("start-up order was {order:04X?}, now with {n:04X} at the end"));
    }
    c.say("");
    Ok(())
}

fn restart(c: &mut Con, args: &[&str]) -> Res<()> {
    c.note(&format!("shutdown {}", args.join(" ")));
    let o = Command::new(system("shutdown.exe")).args(args).creation_flags(crate::NO_WINDOW).output().map_err(|e| e.to_string())?;
    if !o.status.success() {
        let _ = change("BootNext", None);
        return Err(format!("Windows wouldn't restart: {}", String::from_utf8_lossy(&o.stderr).trim()));
    }
    c.say("  Restarting...");
    Ok(())
}

/// Sienna can't be open in its window while its disk is being checked.
pub(crate) fn close_window(c: &mut Con) -> Res<()> {
    let running = || {
        let list = wsl(&["--list", "--running", "--quiet"]).output().map(|o| String::from_utf8_lossy(&o.stdout).replace('\0', "")).unwrap_or_default();
        list.lines().any(|l| l.trim() == BOX) && in_box(&["pgrep", "-f", "qemu-system-x86_64 -name Sienna"], |_| {}).is_ok()
    };
    let mut asked = 0;
    while running() {
        asked += 1;
        if asked > 5 {
            return Err("Sienna is still open in its window".into());
        }
        c.ask("  Sienna is open in its window. Close that window, wait until it's gone, then press Enter here. ");
    }
    Ok(())
}

/// Looks at the finished disk from both sides, the way Windows sees the file
/// and the way it really lies on the disk. Returns the boot file on it, and a
/// few letters that are different after every time Sienna's disk was used.
fn check_disk(pc: &mut Pc, part: &gpt::Part, f: &ntfs::File, own: &mut File) -> Res<(Vec<u8>, String)> {
    if f.written != f.size {
        return Err("Sienna's disk file was never completely written".into());
    }
    if own.metadata().map(|m| m.len()).ok() != Some(f.size) || f.pieces.iter().any(|(s, n)| s + n > part.len * 512) {
        return Err("Sienna's disk file isn't where Windows says it is".into());
    }
    let mut v = ntfs::Volume::open(&mut pc.d.d, part.start * 512)?;
    // The first and last block of every piece, and places spread over the rest.
    let mut spots = vec![0, f.size - 512];
    let mut at = 0;
    for (_, n) in &f.pieces {
        spots.extend([at, (at + n).min(f.size) - 512]);
        at += n;
    }
    spots.extend((0..200).map(|i| f.size / 200 * i / 512 * 512));
    for s in spots {
        let a = read_at(own, s, 512).map_err(|e| e.to_string())?;
        if v.read(f, s, 512).map_err(|e| e.to_string())? != a {
            return Err("Sienna's disk file reads differently from two sides".into());
        }
    }
    inside(own, f.size)
}

/// The disk file with extra space: complete, and where Sienna will find it.
fn extra(c: &mut Con, pc: &mut Pc, path: &str) -> Res<()> {
    let l = path.chars().next().unwrap_or('C');
    flush(&format!(r"\\.\{l}:"))?;
    let _own = hold(c, Path::new(path))?;
    let (disk, at, _) = where_is(l).ok_or("it can't be found on the disk")?;
    if disk == pc.disk { whole(&mut pc.d, at, MORE)? } else { whole(&mut open_disk(disk)?, at, MORE)? };
    if let Err(e) = give_access(Path::new(path)) {
        c.note(&e);
    }
    c.note("the extra space is complete and in order");
    Ok(())
}

/// Checks a disk file from below, the way Sienna finds it when the PC starts.
pub(crate) fn whole(d: &mut Disk<File>, at: u64, name: &str) -> Res<ntfs::File> {
    let mut v = ntfs::Volume::open(&mut d.d, at)?;
    let id = v.lookup(name)?.ok_or("its file isn't there")?;
    let f = v.file(id)?;
    if f.written != f.size {
        return Err("its file was never completely written".into());
    }
    if f.pieces.iter().any(|(s, n)| s + n > v.size) || f.pieces.iter().map(|p| p.1).sum::<u64>() < f.size {
        return Err("its file isn't where Windows says it is".into());
    }
    let size = vhd::check(&v.read(&f, f.size - vhd::FOOTER, 512).map_err(|e| e.to_string())?)?;
    if size + vhd::FOOTER != f.size { Err("its file has the wrong size".into()) } else { Ok(f) }
}

/// Looks inside Sienna's finished disk file: the right partitions, Sienna's
/// system, and a complete boot file.
fn inside(own: &mut File, len: u64) -> Res<(Vec<u8>, String)> {
    let size = vhd::check(&read_at(own, len - 512, 512).map_err(|e| e.to_string())?)?;
    if size + 512 != len {
        return Err("Sienna's disk file has the wrong size".into());
    }
    let inner = gpt::read(|at, n| read_at(own, at, n), size)?;
    let root = inner.iter().find(|p| p.name == NAME).ok_or("Sienna's disk has no system on it")?;
    let sb = read_at(own, root.start * 512 + 1024, 256).map_err(|e| e.to_string())?;
    if sb[56..58] != [0x53, 0xef] || !sb[120..136].starts_with(b"sienna\0") {
        return Err("Sienna's disk has no system on it".into());
    }
    let efi = inner.iter().find(|p| p.kind == gpt::EFI).ok_or("Sienna's disk has no start-up partition")?;
    let boot = fat::read(|at, n| read_at(own, efi.start * 512 + at, n), "EFI/BOOT/BOOTX64.EFI")?;
    fat::split(&boot)?;
    // When it was last opened and written to, and how often it was opened.
    Ok((boot, sb[44..54].iter().map(|b| format!("{b:02x}")).collect()))
}

/// Puts the newest start-up files next to Windows' own, in a folder of their own.
fn start_files(c: &mut Con, pc: &Pc, b: &fat::Boot) -> Res<()> {
    let s = StartUp::open(pc.disk, &pc.start_up)?;
    let files = [(s.path(KERNEL), b.kernel), (s.path(START), b.start)];
    let right = || files.iter().all(|(p, want)| fs::read(p).is_ok_and(|have| have == *want));
    if right() {
        c.note("start-up files are up to date");
        return Ok(());
    }
    let new = |p: &Path| p.with_extension("new");
    fs::create_dir_all(s.path(r"\EFI\Sienna")).map_err(|e| format!("a folder can't be made on the start-up partition: {e}"))?;
    for (p, _) in &files {
        let _ = fs::remove_file(new(p));
    }
    // Always leave some room for Windows' own updates.
    let need = files.iter().map(|f| f.1.len() as u64).sum::<u64>() + 6 * MB;
    let free = room(&s.path("\\").to_string_lossy())?;
    let old: u64 = files.iter().filter_map(|(p, _)| fs::metadata(p).ok()).map(|m| m.len()).sum();
    c.note(&format!("start-up partition has {} MB free, {} MB needed, {} MB in old files", free / MB, need / MB, old / MB));
    if free + old < need {
        return Err(format!("the start-up partition is too full: Sienna needs {} MB there and {} MB is free", need / MB, (free + old) / MB));
    }
    if free < need {
        for (p, _) in &files {
            let _ = fs::remove_file(p);
        }
    }
    // Both are written and checked before either replaces the old one.
    let write = || -> std::io::Result<()> {
        for (p, b) in &files {
            let mut f = File::create(new(p))?;
            f.write_all(b)?;
            f.sync_all()?;
            drop(f);
            if fs::read(new(p))? != *b {
                return Err(std::io::Error::other("it didn't read back the same"));
            }
        }
        for (p, _) in &files {
            fs::rename(new(p), p)?;
        }
        flush(&s.at).map_err(std::io::Error::other)?;
        if right() { Ok(()) } else { Err(std::io::Error::other("it didn't read back the same")) }
    };
    if let Err(e) = write() {
        for (p, _) in &files {
            let _ = fs::remove_file(new(p));
        }
        return Err(format!("the start-up files can't be written: {e}"));
    }
    c.say("  Sienna's start-up files are in place, next to Windows' own.");
    Ok(())
}

/// Makes sure the firmware has an entry for them, and returns its number.
fn entry(c: &mut Con, p: &gpt::Part, options: &str) -> Res<u16> {
    let want = efi::build(NAME, &efi::Place { number: p.number, start: p.start, len: p.len, id: p.id }, KERNEL, options);
    let order = setting("BootOrder")?.map(|b| efi::order(&b)).unwrap_or_default();
    let mut all = vec![];
    for n in (0..0x100).chain(order.iter().copied().filter(|n| *n >= 0x100)) {
        if let Some(b) = setting(&boot_name(n))? {
            all.push((n, b));
        }
    }
    let n = pick_entry(&all, &order).ok_or("the PC's start-up list is full")?;
    if all.iter().any(|e| e.0 == n && e.1 == want) {
        c.note(&format!("using entry {n:04X}"));
    } else {
        change(&boot_name(n), Some(&want))?;
        c.note(&format!("wrote entry {n:04X}"));
    }
    if setting("BootOrder")?.map(|b| efi::order(&b)).unwrap_or_default() != order {
        return Err("the PC changed its own start-up order. Check it in the BIOS before going on".into());
    }
    Ok(n)
}

fn secure_help(c: &mut Con) -> Res<()> {
    c.say("");
    c.say("  One thing is left that only you can do: Secure Boot is on, and it only");
    c.say("  lets PCs start systems signed by Microsoft. Sienna isn't one.");
    c.say("");
    c.say("  In the BIOS of an MSI board: if you see a simple start page, press F7.");
    c.say("  Then Settings > Security > Secure Boot, set \"Secure Boot\" to Disabled,");
    c.say("  and press F10 to save.");
    c.say("");
    c.say("  Windows keeps working the same. What you give up: a check that nobody");
    c.say("  tampered with the start-up files, and a few games with strict anti-cheat");
    c.say("  (such as Valorant) that insist on it. You can switch it on again any time.");
    c.say("");
    c.say("  After that, run \"Swap to Sienna.bat\" once more.");
    c.say("");
    c.say("  This can take you there. You can also switch the PC on yourself and press");
    c.say("  Delete a few times.");
    c.say("");
    if c.yes("  Restart into the BIOS now? Save your work first.") {
        return restart(c, &["/r", "/fw", "/t", "3"]);
    }
    c.say("  Okay. Everything else is ready for when you do.");
    Ok(())
}

// ------------------------------------------------------- the first time

/// The first time: a drive of its own, and Sienna on it. Whatever was already
/// done by a run that stopped halfway is used again. Returns the drive's letter;
/// None if the answer is no.
fn set_up(c: &mut Con, pc: &mut Pc) -> Res<Option<char>> {
    let old = left_over(&pc.table);
    let (start, len) = old.as_ref().map_or_else(|| place(&pc.table), |p| (p.start, p.len));
    if len * 512 < SMALLEST {
        return Err(format!("Sienna needs {} of space on the disk that no partition uses, and the biggest such space here is {}", gb(SMALLEST), gb(len * 512)));
    }
    if let Some(p) = &old {
        c.note(&format!("drive from last time: {}+{} {}", p.start, p.len, gpt::guid(&p.id)));
        usable(pc.disk, p)?;
    }
    let mut used = 0u64;
    in_box(&["sh", "-c", "du -m /var/lib/sienna/sienna.img | cut -f1"], |l| used = l.parse().unwrap_or(0))?;
    if used == 0 {
        return Err("the Sienna you use in the window can't be found".into());
    }
    let need = used * MB + 6 * GB;
    if need > len * 512 {
        return Err(format!("your Sienna uses {} and wouldn't fit in the free space of {}", gb(used * MB), gb(len * 512)));
    }
    c.say("");
    c.say("  This is the first time, so Sienna needs its own place on your disk.");
    c.say("  Here is everything that will happen:");
    c.say("");
    if old.is_some() {
        c.say(&format!("   1. The {} drive that was made last time gets used, and what earlier", gb(len * 512)));
        c.say("      tries left on it is cleared away.");
    } else {
        c.say(&format!("   1. A new {} drive called \"Sienna\", in space your disk isn't using.", gb(len * 512)));
    }
    c.say("      C: and your files stay exactly as they are.");
    c.say("   2. The Sienna you already use is copied onto it, with your apps and");
    c.say("      files. From then on, the window and the PC share that one copy.");
    c.say("   3. Two start-up files, in their own folder next to Windows' own.");
    c.say("   4. A restart, only when you say so.");
    if pc.secure {
        c.say("");
        c.say("  Secure Boot is on. You'd have to switch it off yourself afterwards;");
        c.say("  this will tell you how.");
    }
    c.say("");
    if !c.yes("  Go ahead?") {
        c.say("  Okay, nothing was changed.");
        return Ok(None);
    }
    c.say("");
    let l = make_drive(c, pc, old, start, len, need).map_err(|e| format!("{e}. You can run this again; it carries on from here"))?;
    if let Some(l) = l {
        put_sienna_on(c, l, need).map_err(|e| format!("{e}. You can run this again; it carries on from here"))?;
    }
    Ok(l)
}

/// Whether a drive from an earlier run can be used: true if it's formatted
/// already. Anything with somebody's files on it can't.
fn usable(disk: u32, p: &gpt::Part) -> Res<bool> {
    match contents(disk, p)? {
        (kind, _) if kind.is_empty() => Ok(false),
        (kind, name) if kind == "NTFS" && name == NAME => Ok(true),
        (kind, name) => Err(format!("a {kind} drive{} is where Sienna would go. If you made it yourself and don't need it any more, delete it in Windows' Disk Management, then run this again", if name.is_empty() { String::new() } else { format!(" called \"{name}\"") })),
    }
}

/// The drive letter of a partition. Gives it one if it has none.
fn letter(disk: u32, p: &gpt::Part) -> Res<char> {
    let this = exactly(disk, p);
    let look = format!("{this}; if ([int]$p.DriveLetter) {{ [string]$p.DriveLetter }}");
    let mut l = powershell(&look)?;
    if l.is_empty() {
        let wish = free_letter("SNLOPQRTUVWXYZ")?;
        powershell(&format!("{this}; $p | Set-Partition -NewDriveLetter {wish}"))?;
        l = powershell(&look)?;
    }
    l.chars().next().ok_or("the new drive has no letter".into())
}

/// Makes the new drive, or gets the one from last time ready. Returns its
/// letter; None if there was a question and the answer was no.
fn make_drive(c: &mut Con, pc: &mut Pc, old: Option<gpt::Part>, start: u64, len: u64, need: u64) -> Res<Option<char>> {
    let fresh = old.is_none();
    let p = match old {
        Some(p) => p,
        None => {
            c.say("  Making the drive...");
            powershell(&format!("New-Partition -DiskNumber {} -Offset {} -Size {} | Out-Null", pc.disk, start * 512, len * 512))?;
            let after = pc.d.table()?;
            c.note(&format!("partitions now {}", list(&after)));
            only_added(&pc.table, &after, start, len)?
        }
    };
    let after = pc.d.table()?;
    let this = exactly(pc.disk, &p);
    let (kind, _) = contents(pc.disk, &p)?;
    let head = read_at(&mut pc.d.d, p.start * 512, 512).map_err(|e| e.to_string())?;
    c.note(&format!("line {} in the list, file system {kind:?}, first bytes {:02x?}", p.number, &head[..16]));
    // This must never format something with files on it.
    if fresh && !kind.is_empty() {
        if !c.yes(&format!("  That space holds an old, unlisted {kind} drive, which will be erased. Is that all right?")) {
            powershell(&format!("{this}; $p | Remove-Partition -Confirm:$false"))?;
            c.say("  Okay, the space is as it was.");
            return Ok(None);
        }
    }
    let mut blank = fresh || !usable(pc.disk, &p)?;
    if !blank {
        // A deleted copy keeps its space for as long as something in Windows
        // still has it open.
        let l = letter(pc.disk, &p)?;
        let root = PathBuf::from(format!(r"{l}:\"));
        let had = size_for(&root)?;
        if had < need {
            let others = strangers(&root)?;
            if !others.is_empty() {
                return Err(format!("the Sienna drive ({l}:) is too full. Move this somewhere else first: {}", others.join(", ")));
            }
            c.say("  A deleted copy from last time still takes up its space. Clearing that...");
            let r = let_go(l);
            blank = patiently(c, 5, || size_for(&root).and_then(|n| if n < need { Err(String::new()) } else { Ok(()) })).is_err();
            c.note(&format!("room for {} MB before, {:?} MB after ({r:?})", had / MB, size_for(&root).map(|n| n / MB)));
        }
    }
    if blank {
        c.say("  Formatting it...");
        powershell(&format!("{this}; $p | Format-Volume -FileSystem NTFS -NewFileSystemLabel {NAME} -AllocationUnitSize 4096 -Force -Confirm:$false | Out-Null")).map_err(|e| format!("{e}. Restart Windows, so nothing uses that drive any more"))?;
    }
    let l = letter(pc.disk, &p)?;
    let at = p.start * 512;
    patiently(c, 15, || if where_is(l).map(|w| (w.0, w.1)) == Some((pc.disk, at)) { Ok(()) } else { Err("the new drive's letter points somewhere else".into()) })?;
    flush(&format!(r"\\.\{l}:"))?;
    // From the other side: the right place was formatted, and nothing else moved.
    let size = ntfs::Volume::open(&mut pc.d.d, at)?.size;
    if size > p.len * 512 || size + MB < p.len * 512 {
        return Err("the new drive doesn't have the right size".into());
    }
    let last = pc.d.table()?;
    if last.parts.len() != after.parts.len() || untouched(&after, &last).is_err() {
        c.note(&format!("partitions now {}", list(&last)));
        return Err("the disk changed while the drive was being made".into());
    }
    c.say(&format!("  The Sienna drive is ready ({l}:)."));
    Ok(Some(l))
}

/// Sienna's disk file on the new drive, with your Sienna copied onto it, and
/// the programs that start it.
fn put_sienna_on(c: &mut Con, l: char, need: u64) -> Res<()> {
    let root = PathBuf::from(format!(r"{l}:\"));
    let new = root.join(UNFINISHED);
    for e in fs::read_dir(&root).into_iter().flatten().flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if n.starts_with(LEFTOVER) && n != UNFINISHED {
            // Only single files and empty folders.
            let r = if e.path().is_dir() { fs::remove_dir(e.path()) } else { fs::remove_file(e.path()) };
            c.note(&format!("leftover {n}: {r:?}"));
        }
    }
    let disk = size_for(&root)?;
    if disk < need {
        return Err(format!("the Sienna drive has {} free and needs {}. Restart Windows, so nothing uses that drive any more", gb(disk), gb(need)));
    }
    // WSL makes the copy on its own side first, which is on Windows' drive.
    let sys = std::env::var("SystemDrive").unwrap_or("C:".into());
    let free = room(&format!("{sys}\\"))?;
    if free < need {
        return Err(format!("{sys} has {} free, and making the copy needs {} there for a few minutes", gb(free), gb(need)));
    }
    fill(c, &new, disk)?;
    give_access(&new)?;
    // Only a finished, checked copy gets the real name.
    patiently(c, 30, || fs::rename(&new, root.join(FILE)).map_err(|e| format!("Sienna's disk file can't get its name: {e} In use by: {}", who_has(&new))))?;
    programs(c, l);
    flush(&format!(r"\\.\{l}:"))?;
    c.say("  Done. The new drive also has \"Sienna OS.exe\" and \"Swap to Sienna.bat\" on it.");
    Ok(())
}

/// The programs that start Sienna are on its drive too. Keeps those copies the
/// same as the ones being used now.
fn programs(c: &mut Con, l: char) {
    let me = std::env::current_exe().unwrap_or_default();
    let here = me.parent().unwrap_or(Path::new("."));
    for f in ["Sienna OS.exe", "Swap to Sienna.bat"] {
        let (from, to) = (here.join(f), PathBuf::from(format!(r"{l}:\{f}")));
        if fs::read(&from).ok() != fs::read(&to).ok() {
            if let Err(e) = fs::copy(&from, &to) {
                c.note(&format!("copying {f}: {e}"));
            }
        }
    }
    let about = format!(r"{l}:\About this drive.txt");
    if !Path::new(&about).exists() {
        let _ = fs::write(about, ABOUT);
    }
}

/// A stretch of the disk file that was written, with a checksum of what should
/// be there. None means zeros.
struct Written {
    at: u64,
    len: u64,
    sum: Option<u64>,
}

/// Makes a disk file of this size with the Sienna from the window on it. WSL
/// makes and checks the copy on its own side, and it comes here through a pipe.
/// (Connecting the file to WSL and letting it write there itself doesn't work
/// with administrator rights: WSL can't disconnect it any more afterwards.)
fn fill(c: &mut Con, path: &Path, disk: u64) -> Res<()> {
    let mut f = new_file(path, disk)?;
    let mut w = wsl(&["-d", BOX, "-u", "root", "--", "/opt/sienna/sienna-bridge", "send-disk", &disk.to_string()]).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| format!("WSL couldn't start: {e}"))?;
    let r = receive(c, &mut f, w.stdout.take().unwrap(), disk);
    if r.is_err() {
        let _ = w.kill();
    }
    let _ = w.wait();
    let map = r.map_err(|e| format!("copying didn't work: {e}"))?;
    finish(f, disk)?;
    c.say("  Checking every part of it on the drive...");
    verify(c, path, &map)?;
    inside(&mut File::open(path).map_err(|e| format!("the new disk file can't be opened: {e}"))?, disk + vhd::FOOTER)?;
    c.note(&format!("finished; others that have it open: [{}]", who_has(path)));
    Ok(())
}

/// Shows how far something is, on one line that keeps changing.
struct Progress(&'static str, u64);
impl Progress {
    fn at(&mut self, c: &mut Con, done: u64, all: u64) {
        let p = done * 100 / all;
        if p != self.1 {
            self.1 = p;
            c.put(&format!("\r    {}: {p}%{}", self.0, if p == 100 { "\r\n" } else { "" }));
        }
    }
}

/// Writes what comes through the pipe. Everything has to arrive, in order.
fn receive(c: &mut Con, f: &mut File, from: impl Read, disk: u64) -> Res<Vec<Written>> {
    let e = |e: std::io::Error| format!("Sienna's disk file can't be written: {e}");
    let mut r = stream::Receiver::new(from, disk);
    let mut show = Progress("Writing it to the drive", 101);
    let (mut b, mut map) = (vec![], vec![]);
    // Writing straight to disk needs memory that starts at a whole block.
    let mut block = vec![Block([0; 4096]); stream::CHUNK / 4096];
    let zeros = vec![Block([0; 4096]); stream::CHUNK / 4096];
    loop {
        let to = match r.next(&mut b)? {
            stream::Piece::End => return Ok(map),
            stream::Piece::Text(t) => {
                c.say(&format!("    {t}"));
                continue;
            }
            stream::Piece::Data(at) => {
                if at % 4096 != 0 || b.len() % 4096 != 0 {
                    return Err("it arrived in odd pieces".into());
                }
                let to = &mut bytes_mut(&mut block)[..b.len()];
                to.copy_from_slice(&b);
                f.seek(SeekFrom::Start(at)).map_err(e)?;
                f.write_all(to).map_err(e)?;
                map.push(Written { at, len: b.len() as u64, sum: Some(stream::Sum::of(&b)) });
                at + b.len() as u64
            }
            stream::Piece::Zeros(at, len) => {
                if at % 4096 != 0 || len % 4096 != 0 {
                    return Err("it arrived in odd pieces".into());
                }
                f.seek(SeekFrom::Start(at)).map_err(e)?;
                let mut left = len;
                while left > 0 {
                    let n = left.min(stream::CHUNK as u64);
                    f.write_all(&bytes(&zeros)[..n as usize]).map_err(e)?;
                    left -= n;
                    show.at(c, at + len - left, disk);
                }
                map.push(Written { at, len, sum: None });
                at + len
            }
        };
        show.at(c, to, disk);
    }
}

/// Reads everything back from the drive itself, not from memory.
fn verify(c: &mut Con, path: &Path, map: &[Written]) -> Res<()> {
    let e = |e: std::io::Error| format!("the new disk file can't be read back: {e}");
    let mut f = OpenOptions::new().read(true).custom_flags(FILE_FLAG_NO_BUFFERING | FILE_FLAG_SEQUENTIAL_SCAN).open(path).map_err(e)?;
    let all = map.last().map_or(1, |w| w.at + w.len);
    let mut show = Progress("Checking", 101);
    let mut block = vec![Block([0; 4096]); stream::CHUNK / 4096];
    for w in map {
        f.seek(SeekFrom::Start(w.at)).map_err(e)?;
        let mut left = w.len;
        while left > 0 {
            let b = &mut bytes_mut(&mut block)[..left.min(stream::CHUNK as u64) as usize];
            f.read_exact(b).map_err(e)?;
            if !w.sum.map_or_else(|| stream::is_blank(b), |s| stream::Sum::of(b) == s) {
                return Err(format!("the new disk file isn't right at {} MB", (w.at + w.len - left) / MB));
            }
            left -= b.len() as u64;
            show.at(c, w.at + w.len - left, all);
        }
    }
    Ok(())
}

const ABOUT: &str = "This drive belongs to Sienna.\r\n\r\nsienna.vhd            Sienna itself, with your Sienna apps and files. Don't delete, compress or encrypt it.\r\nSienna OS.exe         Opens Sienna in a window.\r\nSwap to Sienna.bat    Restarts this PC into Sienna. Windows stays the normal choice.\r\n\r\nTo undo the PC part, run in a Command Prompt here:   \"Swap to Sienna.bat\" remove\r\nThat takes Sienna out of the PC's start-up. Your Sienna files stay on this drive.\r\n";

/// Makes Windows put everything it still remembers about a drive on the disk.
pub(crate) fn flush(address: &str) -> Res<()> {
    let f = OpenOptions::new().read(true).write(true).share_mode(7).open(address).map_err(|e| format!("a drive ({address}) can't be opened: {e}"))?;
    f.sync_all().map_err(|e| format!("a drive ({address}) can't be finished: {e}"))
}

/// Memory that starts at a whole 4 KB block, which writing straight to disk needs.
#[repr(C, align(4096))]
#[derive(Clone)]
pub(crate) struct Block(pub(crate) [u8; 4096]);

pub(crate) fn bytes(v: &[Block]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(v.as_ptr() as *const u8, v.len() * 4096) }
}
fn bytes_mut(v: &mut [Block]) -> &mut [u8] {
    unsafe { std::slice::from_raw_parts_mut(v.as_mut_ptr() as *mut u8, v.len() * 4096) }
}

/// Opens a new disk file of the right size. An unfinished one is used again,
/// but this never writes over anything else.
fn new_file(path: &Path, disk: u64) -> Res<File> {
    let e = |e: std::io::Error| format!("Sienna's disk file can't be made: {e}");
    let again = path.file_name().is_some_and(|n| n == UNFINISHED);
    let f = OpenOptions::new().write(true).create(again).create_new(!again).custom_flags(FILE_FLAG_NO_BUFFERING | FILE_FLAG_SEQUENTIAL_SCAN).open(path).map_err(e)?;
    f.set_len(disk + vhd::FOOTER).map_err(e)?;
    Ok(f)
}

/// The last bit of a disk file: a footer that tells Windows what it is.
pub(crate) fn finish(mut f: File, disk: u64) -> Res<()> {
    let e = |e: std::io::Error| format!("Sienna's disk file can't be finished: {e}");
    let mut id = [0u8; 16];
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    id.copy_from_slice(&(t.as_nanos() ^ (std::process::id() as u128) << 90).to_le_bytes());
    let mut end = Block([0; 4096]);
    end.0[..512].copy_from_slice(&vhd::footer(disk, t.as_secs().saturating_sub(946_684_800) as u32, id));
    f.seek(SeekFrom::Start(disk)).map_err(e)?;
    f.write_all(&end.0[..512]).map_err(e)?;
    f.sync_all().map_err(e)
}

// ------------------------------------------------------------- undoing it

/// Takes Sienna out of the PC's start-up. Its drive, with your files, stays.
fn remove(c: &mut Con) -> Res<()> {
    let pc = look(c)?;
    if !c.yes("  Take Sienna out of this PC's start-up?") {
        c.say("  Okay, nothing was changed.");
        return Ok(());
    }
    for n in 0..0x100 {
        if let Some(e) = setting(&boot_name(n))?.and_then(|b| efi::parse(&b)) {
            if e.is_sienna() {
                if setting("BootNext")?.as_deref() == Some(&n.to_le_bytes()) {
                    change("BootNext", None)?;
                }
                let order = setting("BootOrder")?.map(|b| efi::order(&b)).unwrap_or_default();
                if order.contains(&n) && order.len() > 1 {
                    change("BootOrder", Some(&without(&order, n)))?;
                }
                change(&boot_name(n), None)?;
                c.note(&format!("removed entry {n:04X}"));
            }
        }
    }
    let s = StartUp::open(pc.disk, &pc.start_up)?;
    for p in [KERNEL, START] {
        let _ = fs::remove_file(s.path(p));
        let _ = fs::remove_file(s.path(p).with_extension("new"));
    }
    let _ = fs::remove_dir(s.path(r"\EFI\Sienna"));
    c.say("  Done. This PC only starts Windows now.");
    c.say("  Your Sienna files are still on the Sienna drive, and the window still works.");
    c.say("  To get the space back too, delete that drive in Windows' Disk Management.");
    Ok(())
}

// ----------------------------------------------- sharing with the window

/// The disk shared with the real PC, if that has been set up: its path, and the
/// size of the disk inside in bytes.
pub fn shared_disk() -> Option<(String, u64)> {
    disk_file(FILE)
}
/// The same for the one with extra space.
pub fn more_disk() -> Option<(String, u64)> {
    disk_file(MORE)
}
fn disk_file(name: &str) -> Option<(String, u64)> {
    letters().into_iter().filter(|l| *l > 'B').find_map(|l| {
        let p = format!(r"{l}:\{name}");
        let n = fs::metadata(&p).ok()?.len();
        let mut f = OpenOptions::new().read(true).share_mode(7).open(&p).ok()?;
        let size = vhd::check(&read_at(&mut f, n.checked_sub(512)?, 512).ok()?).ok()?;
        (size + 512 == n).then_some((p, size))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(number: u32, start: u64, len: u64) -> gpt::Part {
        gpt::Part { number, kind: gpt::BASIC, id: [number as u8; 16], start, len, name: String::new() }
    }
    fn t(parts: Vec<gpt::Part>) -> gpt::Table {
        gpt::Table { parts, first: 34, last: 1_000_000 }
    }

    #[test]
    fn notices_any_change_to_other_partitions() {
        let before = t(vec![part(1, 2048, 1000), part(3, 50_000, 1000)]);
        let mut good = before.clone();
        good.parts.push(part(4, 100_352, 2048));
        assert!(only_added(&before, &good, 100_352, 2048).is_ok());
        // Somewhere else, another size, another kind, none, or two.
        assert!(only_added(&before, &good, 100_352, 4096).is_err());
        assert!(only_added(&before, &good, 98_304, 2048).is_err());
        assert!(only_added(&before, &before, 100_352, 2048).is_err());
        let mut kind = good.clone();
        kind.parts[2].kind = gpt::EFI;
        assert!(only_added(&before, &kind, 100_352, 2048).is_err());
        let mut two = good.clone();
        two.parts.push(part(5, 200_000, 2048));
        assert!(only_added(&before, &two, 100_352, 2048).is_err());
        // An old one that moved, shrank, became something else or went away.
        for f in [|p: &mut gpt::Part| p.start += 1, |p: &mut gpt::Part| p.len -= 1, |p: &mut gpt::Part| p.kind = gpt::EFI, |p: &mut gpt::Part| p.id = [0; 16]] {
            let mut bad = good.clone();
            f(&mut bad.parts[0]);
            assert!(only_added(&before, &bad, 100_352, 2048).is_err());
        }
        let mut gone = good.clone();
        gone.parts.remove(0);
        assert!(only_added(&before, &gone, 100_352, 2048).is_err());
    }

    /// The disk this was first used on: start-up, reserved, C:, recovery, 39 GB
    /// of nothing, recovery.
    fn first_pc() -> gpt::Table {
        let p = |number, kind, start: u64, len: u64| gpt::Part { number, kind, id: [number as u8; 16], start: start / 512, len: len / 512, name: String::new() };
        let (reserved, recovery) = ([2; 16], [3; 16]);
        let parts = vec![
            p(1, gpt::EFI, 1_048_576, 104_857_600),
            p(2, reserved, 105_906_176, 16_777_216),
            p(3, gpt::BASIC, 122_683_392, 956_461_744_128),
            p(4, recovery, 956_584_427_520, 984_612_864),
            p(5, recovery, 999_514_177_536, 688_914_432),
        ];
        gpt::Table { parts, first: 34, last: 1_953_525_134 }
    }

    #[test]
    fn windows_may_move_the_lines_below_a_new_partition() {
        let before = first_pc();
        let (start, len) = place(&before);
        assert_eq!((start * 512, len * 512), (957_569_040_384, 41_944_088_576));
        assert_eq!(left_over(&before), None, "nothing was made here yet");
        // Windows writes the new one between the two recovery partitions, so
        // the last of them goes from line 5 to line 6.
        let mut after = before.clone();
        after.parts.insert(4, gpt::Part { number: 5, kind: gpt::BASIC, id: [0xd4; 16], start, len, name: "Basic data partition".into() });
        after.parts[5].number = 6;
        let new = only_added(&before, &after, start, len).unwrap();
        assert_eq!((new.id, new.start, new.len), ([0xd4; 16], start, len));
        // The next run finds exactly that one again, and has no room for another.
        assert_eq!(left_over(&after), Some(new));
        assert!(place(&after).1 * 512 < SMALLEST);
        assert!(untouched(&after, &before).is_err() && untouched(&before, &after).is_ok());
    }

    #[test]
    fn only_a_drive_made_by_this_counts_as_left_over() {
        let mut t = first_pc();
        let (start, len) = place(&t);
        let new = gpt::Part { number: 6, kind: gpt::BASIC, id: [9; 16], start, len, name: String::new() };
        for f in [
            |p: &mut gpt::Part| p.len += SPARE, // someone used all of the space
            |p: &mut gpt::Part| p.len -= SPARE,
            |p: &mut gpt::Part| p.start += SPARE,
            |p: &mut gpt::Part| p.kind = [3; 16],
        ] {
            let mut p = new.clone();
            f(&mut p);
            t.parts.push(p);
            assert_eq!(left_over(&t), None);
            t.parts.pop();
        }
        // Two drives sharing the space aren't ours either.
        let half = len / 2 / SPARE * SPARE;
        t.parts.push(gpt::Part { len: half, ..new.clone() });
        t.parts.push(gpt::Part { id: [8; 16], start: start + half, len: len - half, ..new });
        assert_eq!(left_over(&t), None);
    }

    /// This PC's partitions as Windows tells them, which needs no special
    /// rights. (Windows' own numbers, so not the lines on the disk.)
    fn this_pc(disk: u32) -> gpt::Table {
        let all = powershell(&format!("Get-Partition -DiskNumber {disk} | ForEach-Object {{ \"$($_.PartitionNumber) $($_.Offset) $($_.Size) $($_.Guid) $($_.GptType)\" }}; (Get-Disk -Number {disk}).Size")).unwrap();
        let id = |s: &str| -> [u8; 16] {
            let h: String = s.chars().filter(|c| c.is_ascii_hexdigit()).collect();
            let mut b: [u8; 16] = std::array::from_fn(|i| u8::from_str_radix(&h[i * 2..i * 2 + 2], 16).unwrap());
            b[..4].reverse();
            b[4..6].reverse();
            b[6..8].reverse();
            assert_eq!(gpt::guid(&b), s.trim_matches(['{', '}']).to_lowercase());
            b
        };
        let n = |s: &str| s.parse::<u64>().unwrap();
        let mut t = gpt::Table { parts: vec![], first: 34, last: 0 };
        for l in all.lines() {
            match l.split_whitespace().collect::<Vec<_>>()[..] {
                [number, start, len, guid, kind] => t.parts.push(gpt::Part { number: n(number) as u32, kind: id(kind), id: id(guid), start: n(start) / 512, len: n(len) / 512, name: String::new() }),
                [size] => t.last = n(size) / 512 - 34,
                _ => panic!("{l}"),
            }
        }
        t
    }

    #[test]
    fn windows_finds_the_same_partition_and_only_that() {
        let sys = std::env::var("SystemDrive").unwrap().chars().next().unwrap();
        let (disk, at, _) = where_is(sys).unwrap();
        let t = this_pc(disk);
        let c = t.parts.iter().find(|p| p.start * 512 == at).unwrap().clone();
        assert_eq!(powershell(&format!("{}; [string]$p.DriveLetter", exactly(disk, &c))).unwrap(), sys.to_string());
        assert_eq!(contents(disk, &c).unwrap().0, "NTFS");
        assert!(usable(disk, &c).is_err(), "Windows' own drive must never be used");
        // Anything that doesn't match exactly stops it.
        for f in [|p: &mut gpt::Part| p.start += 2048, |p: &mut gpt::Part| p.len -= 1, |p: &mut gpt::Part| p.id[15] ^= 1] {
            let mut p = c.clone();
            f(&mut p);
            assert!(powershell(&exactly(disk, &p)).is_err());
            assert!(contents(disk, &p).is_err());
        }
    }

    /// Needs Sienna's WSL box, with nothing of this odd size in it yet.
    #[test]
    #[ignore]
    fn sees_whether_a_disk_is_connected() {
        let p = try_folder("wsl").join("sienna-test.vhd");
        blank_file(&p, 37 * MB).unwrap();
        let w = |a: &[&str]| wsl(a).output().unwrap().status.success();
        assert!(!connected(37 * MB));
        assert!(w(&["--mount", "--vhd", &p.to_string_lossy(), "--bare"]));
        assert!(connected(37 * MB) && !connected(37 * MB + 512) && !connected(7 * MB));
        assert!(unchanging(&p).is_err(), "while it's connected somebody can change it");
        assert!(w(&["--unmount", &p.to_string_lossy()]));
        assert!(!connected(37 * MB));
        drop(hold(&mut Con::nobody(), &p).unwrap());
        fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    /// Files made with administrator rights belong to the administrators, and
    /// WSL can't connect those for a normal user. Needs Sienna's WSL box.
    #[test]
    #[ignore]
    fn sienna_s_window_may_use_a_file_the_swap_made() {
        let d = try_folder("rights");
        let w = |a: &[&str]| {
            let o = wsl(a).output().unwrap();
            (o.status.success(), String::from_utf8_lossy(&o.stdout).replace('\0', ""))
        };
        let me = my_id().unwrap();
        assert!(me.starts_with("S-1-5-21-"));
        for given in [false, true] {
            let p = d.join(format!("sienna-{given}.vhd"));
            blank_file(&p, 35 * MB).unwrap();
            // The rights such a file has: everybody may use it, only the
            // administrators may decide who else can (S-1-3-4 is its owner).
            let ok = Command::new(system("icacls.exe")).arg(&p).args(["/inheritance:r", "/grant:r", "*S-1-5-32-544:F", "*S-1-5-18:F", "*S-1-5-11:M"]).output().unwrap().status.success();
            assert!(ok);
            if given {
                give_access(&p).unwrap();
            }
            assert!(Command::new(system("icacls.exe")).arg(&p).args(["/grant", "*S-1-3-4:M"]).output().unwrap().status.success());
            let (ok, said) = w(&["--mount", "--vhd", &p.to_string_lossy(), "--bare"]);
            assert_eq!(ok, given, "{said}");
            if given {
                assert!(connected(35 * MB));
                assert!(w(&["--unmount", &p.to_string_lossy()]).0);
            } else {
                assert!(said.contains("ACCESSDENIED"), "{said}");
            }
            fs::remove_file(&p).unwrap();
        }
        fs::remove_dir(&d).unwrap();
    }

    /// What goes in the log after a failure mustn't fail itself. SIENNA_TEST_VHD
    /// is any disk file; it stands in for the PC's disk.
    #[test]
    #[ignore]
    fn the_survey_copes_with_anything() {
        let f = File::open(std::env::var("SIENNA_TEST_VHD").unwrap()).unwrap();
        let mut d = Disk { size: f.metadata().unwrap().len() - vhd::FOOTER, d: f };
        let table = d.table().unwrap();
        let start_up = table.parts[0].clone();
        let mut pc = Pc { disk: 0, d, table, start_up, secure: true };
        let mut c = Con::nobody();
        let before = letters();
        survey(&mut c, &mut pc);
        println!("{}", c.log);
        assert_eq!(letters(), before, "no drive letter is left behind");
    }

    /// Shows what the first-time setup would use on this PC. Changes nothing.
    #[test]
    #[ignore]
    fn what_would_be_used_here() {
        let t = this_pc(0);
        println!("partitions {}\nplace for a new one {:?}", list(&t), place(&t));
        if let Some(p) = left_over(&t) {
            println!("from last time: {}+{} {}, contents {:?}, formatted {:?}", p.start * 512, p.len * 512, gpt::guid(&p.id), contents(0, &p), usable(0, &p));
            println!("{}", exactly(0, &p));
            if let Ok(l) = letter(0, &p) {
                let root = PathBuf::from(format!(r"{l}:\"));
                println!("on {l}: room for {:?} MB, not ours {:?}, clearing it without rights: {:?}", size_for(&root).map(|n| n / MB), strangers(&root), let_go(l));
            }
        }
    }

    /// Another program that has a file open, until it's dropped.
    struct Other(std::process::Child);
    impl Other {
        fn has(p: &Path, access: &str) -> Self {
            let s = format!("$f = [IO.File]::Open('{}', 'Open', '{access}', 'ReadWrite, Delete'); 'ready'; [Console]::In.ReadLine() | Out-Null", p.display());
            let mut c = Command::new(system(r"WindowsPowerShell\v1.0\powershell.exe")).args(["-NoProfile", "-Command", &s]).creation_flags(crate::NO_WINDOW).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
            let mut l = String::new();
            BufReader::new(c.stdout.as_mut().unwrap()).read_line(&mut l).unwrap();
            assert_eq!(l.trim(), "ready");
            Self(c)
        }
    }
    impl Drop for Other {
        fn drop(&mut self) {
            drop(self.0.stdin.take());
            let _ = self.0.wait();
        }
    }
    fn try_folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sienna-{name}-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn others_may_look_at_the_finished_disk_but_not_change_it() {
        let d = try_folder("look");
        let p = d.join(UNFINISHED);
        let mut c = Con::nobody();
        blank_file(&p, 24 * MB).unwrap();
        {
            let _other = Other::has(&p, "Read");
            assert!(OpenOptions::new().read(true).share_mode(0).open(&p).is_err(), "this is what went wrong the first time");
            assert!(who_has(&p).to_lowercase().contains("powershell"), "{}", who_has(&p));
            // Checking, naming, holding and starting over all work meanwhile.
            drop(hold(&mut c, &p).unwrap());
            fs::rename(&p, d.join(FILE)).unwrap();
            drop(hold(&mut c, &d.join(FILE)).unwrap());
            fs::rename(d.join(FILE), &p).unwrap();
            blank_file(&p, 32 * MB).unwrap();
        }
        {
            let _other = Other::has(&p, "ReadWrite");
            assert!(unchanging(&p).is_err(), "somebody could still change it");
        }
        let own = unchanging(&p).unwrap();
        assert!(OpenOptions::new().write(true).open(&p).is_err(), "nobody can change it from here on");
        drop(own);
        assert_eq!(who_has(&p), "");
        fs::remove_file(&p).unwrap();
        fs::remove_dir(&d).unwrap();
    }

    #[test]
    fn drives_can_be_used_by_their_id() {
        // The way the start-up partition is used, on Windows' own drive.
        let sys = std::env::var("SystemDrive").unwrap().chars().next().unwrap();
        let (disk, at, _) = where_is(sys).unwrap();
        let c = this_pc(disk).parts.into_iter().find(|p| p.start * 512 == at).unwrap();
        assert_eq!(place_of(&address(&c)), where_is(sys));
        let s = StartUp { at: address(&c), letter: None };
        let same = |a: u64, b: u64| a.abs_diff(b) < GB;
        assert!(same(room(&s.path("\\").to_string_lossy()).unwrap(), room(&format!("{sys}:\\")).unwrap()));
        // Folders, files, and swapping a new one in for an old one.
        let d = try_folder("by-id");
        let there = s.path(&d.to_string_lossy()[2..]);
        fs::create_dir_all(there.join("EFI").join("Sienna")).unwrap();
        let p = there.join(r"EFI\Sienna\linux.efi");
        for text in ["old", "new"] {
            let n = p.with_extension("new");
            let mut f = File::create(&n).unwrap();
            f.write_all(text.as_bytes()).unwrap();
            f.sync_all().unwrap();
            drop(f);
            fs::rename(&n, &p).unwrap();
            assert_eq!(fs::read(d.join(r"EFI\Sienna\linux.efi")).unwrap(), text.as_bytes());
        }
        fs::remove_dir_all(&d).unwrap();
        // Every other partition has an address too, and it's the right place.
        for p in this_pc(disk).parts {
            if let Some(w) = place_of(&address(&p)) {
                assert_eq!((w.0, w.1, w.2), (disk, p.start * 512, p.len * 512));
            }
        }
    }

    #[test]
    fn an_unfinished_disk_file_is_used_again() {
        let d = try_folder("again");
        let p = d.join(UNFINISHED);
        let mut c = Con::nobody();
        for (old, new) in [(60 * MB, 40 * MB), (20 * MB, 50 * MB), (50 * MB, 50 * MB)] {
            // Something in it from before, right up to both ends.
            fs::write(&p, vec![0xa5u8; old as usize]).unwrap();
            // Data, a gap, data across pieces, and data at the very end.
            let part = |n: u64, seed: u32| -> Vec<u8> { (0..n as u32).map(|i| (i.wrapping_mul(seed) >> 7) as u8).collect() };
            let (a, b, z) = (part(MB, 31), part(3 * MB, 77), part(4096, 5));
            let mut want = vec![0u8; new as usize];
            want[..a.len()].copy_from_slice(&a);
            want[(7 * MB) as usize..][..b.len()].copy_from_slice(&b);
            let l = want.len();
            want[l - z.len()..].copy_from_slice(&z);
            let mut sent = vec![];
            let mut s = stream::Sender::new(&mut sent);
            s.data(&a).unwrap();
            s.zeros(6 * MB).unwrap();
            b.chunks(stream::CHUNK).for_each(|x| s.data(x).unwrap());
            s.zeros(new - 10 * MB - 4096).unwrap();
            s.data(&z).unwrap();
            s.end().unwrap();
            let mut f = new_file(&p, new).unwrap();
            // Stopped halfway: never accepted.
            assert!(receive(&mut c, &mut f, &sent[..sent.len() / 2], new).is_err());
            let map = receive(&mut c, &mut f, &sent[..], new).unwrap();
            finish(f, new).unwrap();
            let got = fs::read(&p).unwrap();
            assert!(got[..new as usize] == want[..] && got.len() as u64 == new + 512);
            verify(&mut c, &p, &map).unwrap();
            // One wrong byte, in data or in a gap, is found.
            for at in [5u64, 3 * MB, 8 * MB + 9, new - 1] {
                let mut f = OpenOptions::new().write(true).open(&p).unwrap();
                f.seek(SeekFrom::Start(at)).unwrap();
                f.write_all(&[want[at as usize] ^ 1]).unwrap();
                f.sync_all().unwrap();
                assert!(verify(&mut c, &p, &map).is_err(), "{at}");
                f.seek(SeekFrom::Start(at)).unwrap();
                f.write_all(&[want[at as usize]]).unwrap();
                f.sync_all().unwrap();
            }
            verify(&mut c, &p, &map).unwrap();
        }
        assert_eq!(size_for(&d).unwrap() % MB, 0);
        assert!(size_for(&d).unwrap() >= 50 * MB, "the unfinished one counts as room");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn other_peoples_files_are_noticed() {
        let d = try_folder("drive");
        for f in [LOG, "about this DRIVE.txt", "sienna-test.vhd", UNFINISHED] {
            fs::write(d.join(f), "x").unwrap();
        }
        fs::create_dir(d.join("sienna-try")).unwrap();
        fs::create_dir(d.join("$RECYCLE.BIN")).unwrap();
        assert_eq!(strangers(&d).unwrap(), Vec::<String>::new());
        // Sienna itself, and anything a person put there.
        for f in [FILE, "holiday.jpg", "Sienna-notes.txt"] {
            fs::write(d.join(f), "x").unwrap();
            assert_eq!(strangers(&d).unwrap(), [f]);
            fs::remove_file(d.join(f)).unwrap();
        }
        fs::remove_dir_all(&d).unwrap();
    }

    /// The whole of making a disk file with Sienna on it (see below).
    #[test]
    #[ignore]
    fn puts_sienna_on_a_disk_file_to_try_out() {
        let p = PathBuf::from(std::env::var("SIENNA_TEST_VHD").unwrap());
        let mb: u64 = std::env::var("SIENNA_TEST_MB").unwrap().parse().unwrap();
        let mut c = Con { out: File::open("NUL").unwrap(), inp: File::open("NUL").unwrap(), log: String::new() };
        let r = fill(&mut c, &p, mb * MB);
        println!("{}", c.log);
        println!("in use by: {}", who_has(&p));
        r.unwrap();
        // What comes next on the real drive.
        let done = p.with_file_name(FILE);
        fs::rename(&p, &done).unwrap();
        let mut own = hold(&mut c, &done).unwrap();
        inside(&mut own, mb * MB + vhd::FOOTER).unwrap();
        println!("named, held and checked");
    }

    /// The checks before a restart, on a pretend PC's disk: SIENNA_TEST_PC is
    /// a copy of the whole disk, SIENNA_TEST_VHD the disk file that is on it.
    #[test]
    #[ignore]
    fn checks_a_pretend_pc() {
        let f = File::open(std::env::var("SIENNA_TEST_PC").unwrap()).unwrap();
        let mut d = Disk { size: f.metadata().unwrap().len() - vhd::FOOTER, d: f };
        let table = d.table().unwrap();
        println!("partitions {}", list(&table));
        let start_up = table.parts.iter().find(|p| p.kind == gpt::EFI).unwrap().clone();
        let mut pc = Pc { disk: 99, d, table: table.clone(), start_up, secure: false };
        let (part, file) = pc.d.sienna(&table).unwrap().expect("Sienna's drive is found");
        println!("line {}, {} pieces", part.number, file.pieces.len());
        let path = std::env::var("SIENNA_TEST_VHD").unwrap();
        let (boot, state) = check_disk(&mut pc, &part, &file, &mut File::open(&path).unwrap()).unwrap();
        println!("boot file of {} bytes, state {state}, options {}", boot.len(), fat::split(&boot).unwrap().options);
        let c = table.parts.iter().find(|p| p.kind == gpt::BASIC).unwrap();
        let mut v = ntfs::Volume::open(&mut pc.d.d, c.start * 512).unwrap();
        println!("C: file list in {} pieces, asleep {:?}", v.list_pieces(), v.asleep());
        // A file that isn't the one on the disk is noticed.
        let mut other = File::open(std::env::var("SIENNA_TEST_PC").unwrap()).unwrap();
        assert!(check_disk(&mut pc, &part, &file, &mut other).is_err());
    }

    #[test]
    fn windows_keeps_its_place_in_the_order() {
        assert_eq!(efi::order(&with_last(&[0, 3, 1], 0x10)), [0, 3, 1, 0x10]);
        assert_eq!(efi::order(&with_last(&[0, 0x10, 1], 0x10)), [0, 1, 0x10]);
        assert_eq!(efi::order(&without(&[0, 1, 0x10], 0x10)), [0, 1]);
        assert_eq!(efi::order(&without(&[0, 1], 0x10)), [0, 1]);
    }

    #[test]
    fn notices_when_the_pc_never_got_to_sienna() {
        let run = |at: u64, state: &str| format!("  Swap to Sienna\r\n    [{ASKED}{at} {state}]\r\n  Restarting...\r\n");
        // Nothing asked yet, or something else in the log.
        assert!(!never_arrived("", "aa", 100));
        assert!(!never_arrived("  Okay, nothing was changed.\r\n", "aa", 100));
        // Asked, restarted since, and Sienna's disk is exactly as it was.
        assert!(never_arrived(&run(50, "aa01"), "aa01", 100));
        // It was used since, so it did arrive.
        assert!(!never_arrived(&run(50, "aa01"), "bb02", 100));
        // Windows was never restarted (someone cancelled it).
        assert!(!never_arrived(&run(150, "aa01"), "aa01", 100));
        // Only the latest time counts, whatever came after it in the log.
        let l = run(10, "aa01") + &run(50, "bb02") + "  Okay. Nothing will happen, and the next restart goes to Windows.\r\n";
        assert!(never_arrived(&l, "bb02", 100));
        assert!(!never_arrived(&l, "aa01", 100));
        assert!(!never_arrived(&format!("[{ASKED}"), "aa01", 100));
        assert!(!never_arrived(&format!("[{ASKED}x y]"), "y", 100));
    }

    #[test]
    fn windows_is_recognised() {
        let p = efi::Place { number: 1, start: 2048, len: 204_800, id: [1; 16] };
        assert!(efi::parse(&efi::build("Windows Boot Manager", &p, r"\EFI\Microsoft\Boot\bootmgfw.efi", "")).unwrap().is_windows());
        assert!(!efi::parse(&efi::build("Windows Boot Manager", &p, r"\EFI\Boot\bootx64.efi", "")).unwrap().is_windows());
    }

    #[test]
    fn finds_where_this_pcs_drives_are() {
        // Reading this needs no special rights.
        let sys = std::env::var("SystemDrive").unwrap().chars().next().unwrap();
        let (_, at, len) = where_is(sys).expect("Windows is on a disk");
        assert!(at > 0 && at % 512 == 0 && len > GB);
        assert!(!letters().contains(&free_letter("ZYXWVUTSRQPONMLKJIHGFED").unwrap()));
    }

    /// A disk file with nothing on it.
    fn blank_file(p: &Path, disk: u64) -> Res<()> {
        let mut sent = vec![];
        let mut s = stream::Sender::new(&mut sent);
        s.zeros(disk).unwrap();
        s.end().unwrap();
        let mut f = new_file(p, disk)?;
        receive(&mut Con::nobody(), &mut f, &sent[..], disk)?;
        finish(f, disk)
    }

    #[test]
    fn makes_a_disk_file_windows_accepts() {
        let d = try_folder("make");
        let p = d.join("x.vhd");
        blank_file(&p, 24 * MB).unwrap();
        let mut f = File::open(&p).unwrap();
        let n = f.metadata().unwrap().len();
        assert_eq!(n, 24 * MB + 512);
        assert_eq!(vhd::check(&read_at(&mut f, n - 512, 512).unwrap()), Ok(24 * MB));
        assert!(read_at(&mut f, 0, 4096).unwrap().iter().all(|b| *b == 0));
        drop(f);
        assert!(new_file(&p, 24 * MB).is_err(), "never writes over an existing file");
        fs::remove_dir_all(&d).unwrap();
    }

    /// For trying the whole thing out: cargo test -- --ignored, with
    /// SIENNA_TEST_VHD (a path) and SIENNA_TEST_MB set.
    #[test]
    #[ignore]
    fn makes_a_disk_file_to_try_out() {
        let p = PathBuf::from(std::env::var("SIENNA_TEST_VHD").unwrap());
        let mb: u64 = std::env::var("SIENNA_TEST_MB").unwrap().parse().unwrap();
        blank_file(&p, mb * MB).unwrap();
    }

    /// Reads a finished disk file the way the swap does (see above).
    #[test]
    #[ignore]
    fn reads_a_disk_file_to_try_out() {
        let mut f = File::open(std::env::var("SIENNA_TEST_VHD").unwrap()).unwrap();
        let n = f.metadata().unwrap().len();
        let size = vhd::check(&read_at(&mut f, n - 512, 512).unwrap()).unwrap();
        let inner = gpt::read(|at, n| read_at(&mut f, at, n), size).unwrap();
        println!("{inner:#?}");
        let efi = inner.iter().find(|p| p.kind == gpt::EFI).unwrap().start * 512;
        let boot = fat::read(|at, n| read_at(&mut f, efi + at, n), "EFI/BOOT/BOOTX64.EFI").unwrap();
        let b = fat::split(&boot).unwrap();
        println!("boot file: {} bytes; kernel {}, start-up files {}, options {}", boot.len(), b.kernel.len(), b.start.len(), b.options);
        assert!(fat::split(&boot[..boot.len() - 5000]).is_err(), "a cut-off boot file is refused");
        assert!(fat::split(&boot[1..]).is_err());
        assert!(fat::read(|at, n| read_at(&mut f, efi + at, n), "EFI/BOOT/NOTHERE.EFI").is_err());
    }
}
