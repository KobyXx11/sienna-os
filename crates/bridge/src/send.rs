//! Makes a fresh disk with Sienna on it and sends it to Windows on standard
//! output, for "Swap to Sienna".

use sienna_boot::stream::{Sender, CHUNK};
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileExt;
use std::process::{Command, Stdio};

const NEW: &str = "/var/lib/sienna/new.img";

pub fn run(size: u64) -> bool {
    let mut s = Sender::new(BufWriter::with_capacity(4 << 20, std::io::stdout().lock()));
    let r = make(&mut s, size).and_then(|()| send(&mut s, NEW, size));
    let _ = std::fs::remove_file(NEW);
    match r {
        Ok(()) => s.end().is_ok(),
        Err(e) => {
            let _ = s.say(b'X', &e);
            false
        }
    }
}

fn make(s: &mut Sender<impl Write>, size: u64) -> Result<(), String> {
    let mut c = Command::new("/opt/sienna/fill-disk.sh").args([NEW, &size.to_string()]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
    let err = c.stderr.take().unwrap();
    let errors = std::thread::spawn(move || BufReader::new(err).lines().map_while(Result::ok).last());
    for l in BufReader::new(c.stdout.take().unwrap()).lines().map_while(Result::ok) {
        s.say(b'P', &l).map_err(|e| e.to_string())?;
    }
    let ok = c.wait().is_ok_and(|s| s.success());
    let e = errors.join().ok().flatten();
    if ok { Ok(()) } else { Err(e.unwrap_or("it stopped without saying why".into())) }
}

/// Every byte of the image, in order. The parts that were never written are
/// zeros, and only their length is sent.
fn send(s: &mut Sender<impl Write>, path: &str, size: u64) -> Result<(), String> {
    const BLOCK: u64 = 4096;
    let e = |e: std::io::Error| e.to_string();
    let f = File::open(path).map_err(e)?;
    if f.metadata().map_err(e)?.len() != size || size % BLOCK != 0 {
        return Err("the new disk has the wrong size".into());
    }
    let seek = |from: u64, what: i32| -> u64 {
        // No more data after this point counts as the end.
        let r = unsafe { libc::lseek(f.as_raw_fd(), from as libc::off_t, what) };
        if r < 0 { size } else { (r as u64).min(size) }
    };
    let mut b = vec![0u8; CHUNK];
    let mut at = 0;
    while at < size {
        let data = (seek(at, libc::SEEK_DATA) / BLOCK * BLOCK).max(at);
        s.zeros(data - at).map_err(e)?;
        let end = if data < size { seek(data, libc::SEEK_HOLE).div_ceil(BLOCK).max(data / BLOCK + 1) * BLOCK } else { size }.min(size);
        at = data;
        while at < end {
            let n = (end - at).min(CHUNK as u64) as usize;
            f.read_exact_at(&mut b[..n], at).map_err(e)?;
            s.data(&b[..n]).map_err(e)?;
            at += n as u64;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sienna_boot::stream::{Piece, Receiver};

    #[test]
    fn an_image_with_gaps_arrives_exactly() {
        let p = std::env::temp_dir().join(format!("sienna-send-{}", std::process::id()));
        let size = 40 << 20;
        let f = File::create(&p).unwrap();
        f.set_len(size).unwrap();
        // Data at odd places, across pieces, written zeros, and the very end.
        for (at, len, v) in [(5000u64, 100usize, 7u8), (3 << 20, 3 << 20, 1), (9 << 20, 1 << 20, 0), ((20 << 20) - 1, 2, 9), (size - 1, 1, 3)] {
            f.write_all_at(&vec![v; len], at).unwrap();
        }
        f.sync_all().unwrap();
        let want = std::fs::read(&p).unwrap();
        let mut sent = vec![];
        let mut s = Sender::new(&mut sent);
        s.say(b'P', "hello").unwrap();
        send(&mut s, p.to_str().unwrap(), size).unwrap();
        s.end().unwrap();
        std::fs::remove_file(&p).unwrap();
        assert!(sent.len() < 8 << 20, "gaps aren't sent");
        let (mut r, mut b, mut got) = (Receiver::new(&sent[..], size), vec![], vec![0xeeu8; size as usize]);
        loop {
            match r.next(&mut b).unwrap() {
                Piece::Data(at) => got[at as usize..][..b.len()].copy_from_slice(&b),
                Piece::Zeros(at, n) => got[at as usize..][..n as usize].fill(0),
                Piece::Text(t) => assert_eq!(t, "hello"),
                Piece::End => break,
            }
        }
        assert!(got == want);
    }
}
