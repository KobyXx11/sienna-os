//! "Give Sienna 100 GB more.bat": takes space from C: and gives it to Sienna,
//! as a drive of its own for people's files, games and Windows programs.
//!
//! What this changes on the PC, and nothing else:
//!   1. C: gets smaller. Windows' own tool does that, and files on C: stay.
//!   2. One new drive called "Sienna files", exactly in the space that came
//!      free, holding one big file: Sienna's extra disk.
//! How the PC starts isn't touched. Every step is checked before and after,
//! and a run that stopped halfway carries on where it was.

use crate::swap::*;
use sienna_boot::{gpt, ntfs, read_at, vhd, MORE};
use std::fs::{self, File, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
use std::path::{Path, PathBuf};
use windows_sys::Win32::Storage::FileSystem::*;

/// How much Sienna gets, and what the drive around it needs for itself.
const WANT: u64 = 100 * GB;
const AROUND: u64 = GB;
/// Windows needs room for its updates, and gets slow on a full drive.
const LEAVE: u64 = 50 * GB;
const LABEL: &str = "Sienna files";
const LOG: &str = "Sienna space log.txt";
const UNFINISHED: &str = "sienna-more-new.vhd";

pub fn run() -> i32 {
    let Ok(mut c) = Con::open("More space for Sienna") else { return 1 };
    c.say("");
    c.say("  More space for Sienna");
    c.say("  ---------------------");
    let r = go(&mut c);
    if let Err(e) = &r {
        c.say("");
        c.say(&format!("  Stopped: {e}."));
        c.say("  Your files on C: and your Sienna are as they were.");
    }
    let to = shared_disk().map_or(std::env::temp_dir(), |s| Path::new(&s.0).with_file_name(""));
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(to.join(LOG)) {
        let _ = f.write_all(c.log.as_bytes());
    }
    c.ask("\r\n  Press Enter to close this window. ");
    r.is_err() as i32
}

/// What comes right after C: on the disk.
#[derive(Debug, PartialEq)]
enum Next {
    /// Nothing, or too little to use: C: has to get smaller first.
    Full,
    /// Room that came free in a run that stopped after that.
    Free(u64, u64),
    /// The drive that such a run made there.
    Made(gpt::Part),
}

/// Start and length in sectors of the space between C: and whatever is next.
/// Drives start at whole megabytes.
fn gap(t: &gpt::Table, windows: &gpt::Part) -> (u64, u64) {
    let from = (windows.start + windows.len).next_multiple_of(SPARE);
    let to = t.parts.iter().map(|p| p.start).filter(|s| *s >= from).min().unwrap_or(t.last + 1);
    (from, to.saturating_sub(from) / SPARE * SPARE)
}

fn next(t: &gpt::Table, windows: &gpt::Part) -> Next {
    let without = |p: &gpt::Part| gpt::Table { parts: t.parts.iter().filter(|q| q.id != p.id).cloned().collect(), first: t.first, last: t.last };
    let fits = |(start, len): (u64, u64)| (start, len.saturating_sub(SPARE));
    // Only one that fills the space exactly the way this makes them.
    if let Some(p) = t.parts.iter().find(|p| p.kind == gpt::BASIC && p.id != windows.id && p.len * 512 >= SMALLEST && fits(gap(&without(p), windows)) == (p.start, p.len)) {
        return Next::Made(p.clone());
    }
    match fits(gap(t, windows)) {
        (start, len) if len * 512 >= SMALLEST => Next::Free(start, len),
        _ => Next::Full,
    }
}

/// C: got exactly as small as it should, and nothing else moved.
fn only_smaller(before: &gpt::Table, after: &gpt::Table, id: [u8; 16], len: u64) -> Res<()> {
    let mut want = before.clone();
    let p = want.parts.iter_mut().find(|p| p.id == id).ok_or("C: can't be found any more")?;
    p.len = len;
    untouched(&want, after)?;
    if after.parts.len() != before.parts.len() { Err("the disk has another number of partitions than before".into()) } else { Ok(()) }
}

struct Pc {
    disk: u32,
    d: Disk<File>,
    table: gpt::Table,
    windows: gpt::Part,
    letter: char,
}

fn look(c: &mut Con) -> Res<Pc> {
    if !elevated() {
        return Err("this needs administrator rights. Start it with \"Give Sienna 100 GB more.bat\"".into());
    }
    let letter = std::env::var("SystemDrive").ok().and_then(|s| s.chars().next()).unwrap_or('C');
    let (disk, at, _) = where_is(letter).ok_or("the disk Windows is on can't be found")?;
    let mut d = open_disk(disk)?;
    let table = d.table()?;
    let windows = table.parts.iter().find(|p| p.start * 512 == at).ok_or("Windows' own partition isn't where it should be")?.clone();
    let head = read_at(&mut d.d, at, 512).map_err(|e| e.to_string())?;
    if &head[3..11] != b"NTFS    " {
        return Err("Windows' drive is encrypted (BitLocker) or of an unusual kind, so this doesn't go any further".into());
    }
    c.note(&format!("disk {disk}, partitions {}", list(&table)));
    Ok(Pc { disk, d, table, windows, letter })
}

fn go(c: &mut Con) -> Res<()> {
    if let Some((p, n)) = more_disk() {
        // From here on it's only about using it.
        give_access(Path::new(&p))?;
        c.say(&format!("  Sienna has its extra space already: {} on {}. There's nothing to do.", gb(n), &p[..2]));
        return Ok(());
    }
    if shared_disk().is_none() {
        return Err("Sienna isn't on a drive of its own yet. Run \"Swap to Sienna.bat\" once, then this again".into());
    }
    let mut pc = look(c)?;
    let c_root = format!("{}:\\", pc.letter);
    let free = room(&c_root)?;
    let state = next(&pc.table, &pc.windows);
    c.note(&format!("{} MB free on C:, next to it: {state:?}", free / MB));
    close_window(c)?;
    let (mut take, mut now) = (WANT + AROUND, 0);
    if state == Next::Full {
        if free < SMALLEST + LEAVE {
            return Err(format!("C: has only {} free, and Windows needs that itself. Make some room on C: first", gb(free)));
        }
        c.say("  Asking Windows how much C: can spare. This can take a minute...");
        let s = powershell(&format!("{}; $s = $p | Get-PartitionSupportedSize; [string]$s.SizeMin + ' ' + [string]$p.Size", exactly(pc.disk, &pc.windows)))?;
        let mut n = s.split_whitespace().filter_map(|n| n.parse::<u64>().ok());
        let (Some(min), Some(size)) = (n.next(), n.next()) else { return Err(format!("Windows gave an odd answer ({s})")) };
        if size != pc.windows.len * 512 {
            return Err("Windows and the disk don't agree on how big C: is".into());
        }
        now = size;
        // What Windows can let go of, and what it should keep.
        let most = (size.saturating_sub(min)).min(free.saturating_sub(LEAVE)) / MB * MB;
        c.note(&format!("C: is {} MB and can go down to {} MB; at most {} MB to take", size / MB, min / MB, most / MB));
        if most < take {
            if most < SMALLEST {
                return Err(format!("Windows can only let go of {} right now, because some of its own files are in the way. Restart Windows and run this again right away; if that doesn't help, ask Claude about \"System Restore\" and the \"page file\"", gb(most)));
            }
            c.say("");
            c.say(&format!("  C: can only spare {} right now: Windows' own files, or the room it needs,", gb(most)));
            c.say("  are in the way of the rest.");
            if !c.yes(&format!("  Take {} instead of 100 GB?", gb(most - AROUND))) {
                c.say("  Okay, nothing was changed.");
                return Ok(());
            }
            take = most;
        }
    }
    c.say("");
    c.say("  Here is everything that will happen:");
    c.say("");
    match &state {
        Next::Full => {
            c.say(&format!("   1. C: gets {} smaller. It has {} free now and {} afterwards.", gb(take), gb(free), gb(free - take)));
            c.say("      Your files on it stay.");
            c.say(&format!("   2. The space becomes a new drive called \"{LABEL}\", for Sienna alone."));
        }
        Next::Free(_, len) => c.say(&format!("   1. The {} that came free last time become a new drive called \"{LABEL}\".", gb(len * 512))),
        Next::Made(p) => c.say(&format!("   1. The new {} drive from last time gets used.", gb(p.len * 512))),
    }
    c.say("");
    c.say("  Your files in Sienna move there by themselves, the next time you open it.");
    c.say("  How the PC starts doesn't change. Don't switch it off while this runs.");
    c.say("");
    if !c.yes("  Go ahead?") {
        c.say("  Okay, nothing was changed.");
        return Ok(());
    }
    c.say("");
    let again = |e: String| format!("{e}. You can run this again; it carries on from here");
    let state = if state == Next::Full {
        shrink(c, &mut pc, now - take).map_err(again)?;
        next(&pc.table, &pc.windows)
    } else {
        state
    };
    let (p, fresh) = match state {
        Next::Made(p) => (p, false),
        Next::Free(start, len) => (make(c, &mut pc, start, len).map_err(again)?, true),
        Next::Full => return Err(again("the space from C: didn't come free".into())),
    };
    let l = format(c, &mut pc, &p, fresh).map_err(again)?;
    fill(c, &mut pc, &p, l).map_err(again)?;
    c.say("");
    c.say(&format!("  Done: Sienna has {} more. Open Sienna now, in its window or on the PC.", gb(more_disk().map_or(0, |m| m.1))));
    c.say("  The first start takes a minute or two longer, while your files move over.");
    Ok(())
}

fn shrink(c: &mut Con, pc: &mut Pc, size: u64) -> Res<()> {
    c.say("  Making C: smaller. This can take several minutes...");
    let r = powershell(&format!("{}; $p | Resize-Partition -Size {size}", exactly(pc.disk, &pc.windows)));
    // Whatever Windows says, what's on the disk counts.
    let after = pc.d.table()?;
    c.note(&format!("{r:?}; partitions now {}", list(&after)));
    let got = after.parts.iter().find(|p| p.id == pc.windows.id).ok_or("C: can't be found any more")?.clone();
    if got == pc.windows {
        r?;
        return Err("Windows left C: as big as it was".into());
    }
    only_smaller(&pc.table, &after, got.id, size / 512)?;
    let inner = ntfs::Volume::open(&mut pc.d.d, got.start * 512)?.size;
    if inner > got.len * 512 {
        return Err("C: is bigger on the inside than its partition. Restart Windows before anything else".into());
    }
    (pc.table, pc.windows) = (after, got);
    Ok(())
}

fn make(c: &mut Con, pc: &mut Pc, start: u64, len: u64) -> Res<gpt::Part> {
    c.say("  Making the drive...");
    powershell(&format!("New-Partition -DiskNumber {} -Offset {} -Size {} | Out-Null", pc.disk, start * 512, len * 512))?;
    let after = pc.d.table()?;
    c.note(&format!("partitions now {}", list(&after)));
    let p = only_added(&pc.table, &after, start, len)?;
    pc.table = after;
    Ok(p)
}

/// Formats the drive, unless that was done by an earlier run, and returns its
/// letter. Anything that isn't Sienna's own is never formatted.
fn format(c: &mut Con, pc: &mut Pc, p: &gpt::Part, fresh: bool) -> Res<char> {
    let this = exactly(pc.disk, p);
    let (kind, name) = contents(pc.disk, p)?;
    c.note(&format!("on the new drive: {kind:?} {name:?}, just made: {fresh}"));
    let ready = kind == "NTFS" && name == LABEL;
    if !ready {
        if !fresh && !kind.is_empty() {
            return Err(format!("a {kind} drive called \"{name}\" is where the space for Sienna would go. If you made it yourself and don't need it any more, delete it in Windows' Disk Management, then run this again"));
        }
        c.say("  Formatting it...");
        powershell(&format!("{this}; $p | Format-Volume -FileSystem NTFS -NewFileSystemLabel '{LABEL}' -AllocationUnitSize 4096 -Force -Confirm:$false | Out-Null"))?;
    }
    let seen = format!("{this}; if ([int]$p.DriveLetter) {{ [string]$p.DriveLetter }}");
    let mut l = powershell(&seen)?;
    if l.is_empty() {
        let wish = free_letter("TFUVWXYNOPQRLMKJIHG")?;
        powershell(&format!("{this}; $p | Set-Partition -NewDriveLetter {wish}"))?;
        l = powershell(&seen)?;
    }
    let l = l.chars().next().ok_or("the new drive has no letter")?;
    let at = p.start * 512;
    patiently(c, 15, || if where_is(l).map(|w| (w.0, w.1)) == Some((pc.disk, at)) { Ok(()) } else { Err("the new drive's letter points somewhere else".into()) })?;
    flush(&format!(r"\\.\{l}:"))?;
    let size = ntfs::Volume::open(&mut pc.d.d, at)?.size;
    if size > p.len * 512 || size + MB < p.len * 512 {
        return Err("the new drive doesn't have the right size".into());
    }
    let last = pc.d.table()?;
    if last.parts.len() != pc.table.parts.len() || untouched(&pc.table, &last).is_err() {
        c.note(&format!("partitions now {}", list(&last)));
        return Err("the disk changed while the drive was being made".into());
    }
    c.say(&format!("  The new drive is ready ({l}:)."));
    Ok(l)
}

/// The disk file on it.
fn fill(c: &mut Con, pc: &mut Pc, p: &gpt::Part, l: char) -> Res<()> {
    let root = PathBuf::from(format!(r"{l}:\"));
    let new = root.join(UNFINISHED);
    let have = fs::metadata(&new).map_or(0, |m| m.len());
    let disk = ((room(&root.to_string_lossy())? + have).saturating_sub(SLACK) / MB * MB).min(WANT);
    if disk < SMALLEST - 2 * GB {
        return Err(format!("the new drive ({l}:) has something else on it already"));
    }
    c.say("  Making Sienna's extra disk on it...");
    blank(c, &new, disk)?;
    give_access(&new)?;
    patiently(c, 30, || fs::rename(&new, root.join(MORE)).map_err(|e| format!("Sienna's extra disk can't get its name: {e} In use by: {}", who_has(&new))))?;
    let _ = fs::write(root.join("About this drive.txt"), ABOUT);
    flush(&format!(r"\\.\{l}:"))?;
    let at = p.start * 512;
    let f = patiently(c, 20, || {
        flush(&format!(r"\\.\{l}:"))?;
        whole(&mut pc.d, at, MORE)
    })?;
    c.note(&format!("the disk file is {} MB in {} pieces", f.size / MB, f.pieces.len()));
    Ok(())
}

/// Makes a disk file that Sienna sees as never used. Its middle isn't written:
/// Windows is told that what's there counts, which takes a second instead of
/// ten minutes. Sienna formats it before use, so old contents never show.
pub(crate) fn blank(c: &mut Con, path: &Path, disk: u64) -> Res<()> {
    let e = |e: std::io::Error| format!("Sienna's extra disk can't be made: {e}");
    // This right has to be there before the file is opened.
    let may = privilege("SeManageVolumePrivilege");
    let mut f = OpenOptions::new().write(true).create(true).truncate(false).custom_flags(FILE_FLAG_NO_BUFFERING | FILE_FLAG_SEQUENTIAL_SCAN).open(path).map_err(e)?;
    f.set_len(disk + vhd::FOOTER).map_err(e)?;
    let quick = may.is_ok() && unsafe { SetFileValidData(f.as_raw_handle(), (disk + vhd::FOOTER) as i64) } != 0;
    c.note(&format!("telling Windows that the whole file counts: {quick} {may:?} {}", if quick { String::new() } else { std::io::Error::last_os_error().to_string() }));
    let zeros = vec![Block([0; 4096]); (4 * MB / 4096) as usize];
    // The first and the last bit are what anyone looks at to see what this is.
    let edge = 64 * MB;
    let mut at = 0;
    let mut shown = 101;
    while at < disk {
        if quick && at == edge && disk > 2 * edge {
            at = disk - edge;
        }
        f.seek(SeekFrom::Start(at)).map_err(e)?;
        let n = (disk - at).min(4 * MB);
        f.write_all(&bytes(&zeros)[..n as usize]).map_err(e)?;
        at += n;
        let p = at * 100 / disk;
        if !quick && p != shown {
            shown = p;
            c.put(&format!("\r    {p}%{}", if p == 100 { "\r\n" } else { "" }));
        }
    }
    finish(f, disk)
}

const ABOUT: &str = "This drive belongs to Sienna.\r\n\r\nsienna-more.vhd       Your files in Sienna: documents, games and Windows programs. Don't delete, compress or encrypt it.\r\n\r\nSienna itself is on the drive called \"Sienna\".\r\n";

#[cfg(test)]
mod tests {
    use super::*;

    fn p(number: u32, kind: [u8; 16], start: u64, len: u64) -> gpt::Part {
        gpt::Part { number, kind, id: [number as u8; 16], start: start / 512, len: len / 512, name: String::new() }
    }
    /// The disk this was first used on, with Sienna's own drive on it.
    fn first_pc() -> gpt::Table {
        let (reserved, recovery) = ([2; 16], [3; 16]);
        let parts = vec![
            p(1, gpt::EFI, 1_048_576, 104_857_600),
            p(2, reserved, 105_906_176, 16_777_216),
            p(3, gpt::BASIC, 122_683_392, 956_461_744_128),
            p(4, recovery, 956_584_427_520, 984_612_864),
            p(5, gpt::BASIC, 957_569_040_384, 41_944_088_576),
            p(6, recovery, 999_514_177_536, 688_914_432),
        ];
        gpt::Table { parts, first: 34, last: 1_953_525_134 }
    }

    #[test]
    fn a_hundred_gigabytes_from_start_to_finish() {
        let before = first_pc();
        let c = before.parts[2].clone();
        assert_eq!(next(&before, &c), Next::Full);
        // C: gets smaller.
        let len = (956_461_744_128 - WANT - AROUND) / 512;
        let mut after = before.clone();
        after.parts[2].len = len;
        only_smaller(&before, &after, c.id, len).unwrap();
        let c = after.parts[2].clone();
        let Next::Free(start, n) = next(&after, &c) else { panic!("{:?}", next(&after, &c)) };
        assert_eq!((start, n * 512), (c.start + c.len, WANT + AROUND - MB));
        assert_eq!(start % SPARE, 0);
        // The new drive, on line 4, with the lines below moving down.
        let mut made = after.clone();
        made.parts.insert(3, gpt::Part { number: 4, kind: gpt::BASIC, id: [0xaa; 16], start, len: n, name: String::new() });
        for (i, p) in made.parts.iter_mut().enumerate() {
            p.number = i as u32 + 1;
        }
        let new = only_added(&after, &made, start, n).unwrap();
        // Another run finds exactly that one, and Sienna's own drive isn't it.
        assert_eq!(next(&made, &c), Next::Made(new));
    }

    #[test]
    fn anything_unexpected_after_c_is_left_alone() {
        let mut t = first_pc();
        t.parts[2].len -= (WANT + AROUND) / 512;
        let c = t.parts[2].clone();
        let (start, len) = gap(&t, &c);
        let made = |start, len| {
            let mut u = t.clone();
            u.parts.push(gpt::Part { number: 7, kind: gpt::BASIC, id: [7; 16], start, len, name: String::new() });
            u
        };
        assert!(matches!(next(&made(start, len - SPARE), &c), Next::Made(_)));
        // Somebody's own drive: not at the start, or not the usual size.
        assert!(!matches!(next(&made(start + SPARE, len - 2 * SPARE), &c), Next::Made(_)));
        assert!(!matches!(next(&made(start, len), &c), Next::Made(_)));
        assert!(!matches!(next(&made(start, len / 2), &c), Next::Made(_)));
        // One that belongs to another system.
        let mut u = made(start, len - SPARE);
        u.parts.last_mut().unwrap().kind = [9; 16];
        assert_eq!(next(&u, &c), Next::Full);
    }

    #[test]
    fn notices_if_making_c_smaller_did_anything_else() {
        let before = first_pc();
        let id = before.parts[2].id;
        let len = before.parts[2].len - 1_000_000;
        let mut good = before.clone();
        good.parts[2].len = len;
        assert!(only_smaller(&before, &good, id, len).is_ok());
        assert!(only_smaller(&before, &good, id, len + 1).is_err());
        assert!(only_smaller(&before, &before, id, len).is_err());
        for f in [|t: &mut gpt::Table| t.parts[2].start += 8, |t: &mut gpt::Table| t.parts[4].len -= 1, |t: &mut gpt::Table| t.parts[0].id = [0; 16], |t: &mut gpt::Table| drop(t.parts.pop())] {
            let mut bad = good.clone();
            f(&mut bad);
            assert!(only_smaller(&before, &bad, id, len).is_err());
        }
    }

    #[test]
    fn makes_a_disk_file_that_looks_unused() {
        let d = std::env::temp_dir().join(format!("sienna-more-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        let f = d.join(UNFINISHED);
        // An unfinished one from last time is used again.
        fs::write(&f, vec![7u8; 3_000_000]).unwrap();
        let mut c = Con::nobody();
        blank(&mut c, &f, 200 * MB).unwrap();
        let mut r = File::open(&f).unwrap();
        assert_eq!(r.metadata().unwrap().len(), 200 * MB + 512);
        assert_eq!(vhd::check(&read_at(&mut r, 200 * MB, 512).unwrap()), Ok(200 * MB));
        assert!(read_at(&mut r, 0, 8 << 20).unwrap().iter().all(|b| *b == 0));
        drop(r);
        fs::remove_dir_all(d).unwrap();
    }
}
