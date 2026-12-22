use sienna_boot::{crc32, efi, gpt, ntfs, pieces::tidy, stream, vhd};
use std::io::Cursor;

#[test]
fn checksum_is_the_standard_one() {
    assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
}

#[test]
fn ids_are_written_the_usual_way() {
    assert_eq!(gpt::guid(&gpt::EFI), "c12a7328-f81f-11d2-ba4b-00a0c93ec93b");
    assert_eq!(gpt::guid(&gpt::BASIC), "ebd0a0a2-b9e5-4433-87c0-68b6b72699c7");
}

#[test]
fn a_disk_on_its_way_is_never_accepted_damaged() {
    let mut good = vec![];
    let mut s = stream::Sender::new(&mut good);
    s.say(b'P', "10%").unwrap();
    s.data(&[5; 8192]).unwrap();
    s.zeros(4096).unwrap();
    s.data(&[0; 4096]).unwrap();
    s.data(&(0..4096u32).map(|i| i as u8).collect::<Vec<_>>()).unwrap();
    s.end().unwrap();
    let read = |b: &[u8], size: u64| {
        let (mut r, mut buf, mut n) = (stream::Receiver::new(b, size), vec![], 0);
        loop {
            match r.next(&mut buf)? {
                stream::Piece::End => return Ok::<u64, String>(n),
                stream::Piece::Data(_) => n += buf.len() as u64,
                stream::Piece::Zeros(_, l) => n += l,
                stream::Piece::Text(_) => {}
            }
        }
    };
    assert_eq!(read(&good, 20480), Ok(20480));
    // Another size, cut off anywhere, or any single byte of the disk changed.
    assert!(read(&good, 24576).is_err() && read(&good, 16384).is_err());
    for n in 0..good.len() {
        assert!(read(&good[..n], 20480).is_err(), "cut off after {n}");
    }
    let text = 17 + 3;
    for i in text..good.len() {
        let mut b = good.clone();
        b[i] ^= 1 << (i % 8);
        assert!(read(&b, 20480).is_err(), "byte {i} changed but wasn't noticed");
    }
    // What went wrong on the other side is passed on.
    let mut bad = vec![];
    stream::Sender::new(&mut bad).say(b'X', "no room").unwrap();
    assert_eq!(read(&bad, 20480), Err("no room".into()));
}

#[test]
fn footer_survives_a_round_trip_and_notices_damage() {
    for size in [64 << 20, 40_000_000_000u64 / 512 * 512, 38 << 30] {
        let f = vhd::footer(size, 850_000_000, [7; 16]);
        assert_eq!(vhd::check(&f), Ok(size));
        for i in [0, 9, 49, 63, 70, 200] {
            let mut g = f;
            g[i] ^= 1;
            assert!(vhd::check(&g).is_err(), "byte {i} changed but wasn't noticed");
        }
    }
}

#[test]
fn start_entry_matches_a_known_good_one() {
    // What efibootmgr on Linux made for partition 1 of a test disk.
    let good = "0100000060005300690065006e006e006100000004012a00010000000008000000000000002003000000000049b8d12f76b7664e9de37d94ab8a3ea40202040432005c004500460049005c005300690065006e006e0061005c007300690065006e006e0061002e0065006600690000007fff0400";
    let good: Vec<u8> = (0..good.len() / 2).map(|i| u8::from_str_radix(&good[i * 2..i * 2 + 2], 16).unwrap()).collect();
    let id = [73, 184, 209, 47, 118, 183, 102, 78, 157, 227, 125, 148, 171, 138, 62, 164];
    let b = efi::build("Sienna", &efi::Place { number: 1, start: 2048, len: 204800, id }, "\\EFI\\Sienna\\sienna.efi", "");
    assert_eq!(b, good);
    let e = efi::parse(&b).unwrap();
    assert_eq!((e.name.as_str(), e.file.as_str(), e.part, e.active), ("Sienna", "\\EFI\\Sienna\\sienna.efi", Some(id), true));
    let p = efi::place(&b).unwrap();
    assert_eq!((p.number, p.start, p.len, p.id), (1, 2048, 204800, id));
    assert!(!e.is_windows());
}

#[test]
fn broken_start_entries_are_ignored_not_fatal() {
    let id = [9; 16];
    let b = efi::build("Sienna", &efi::Place { number: 1, start: 2048, len: 4096, id }, "\\a.efi", "quiet");
    for n in 0..b.len() {
        let _ = efi::parse(&b[..n]);
        let _ = efi::place(&b[..n]);
    }
}

#[test]
fn rubbish_is_refused_everywhere() {
    // A cheap random generator: thousands of nonsense partitions, no panics.
    let mut x = 0x1234_5678_9abc_def1u64;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    for _ in 0..60_000 {
        let mut b = vec![0u8; 16384];
        for c in b.chunks_mut(8) {
            c.copy_from_slice(&next().to_le_bytes());
        }
        b[3..11].copy_from_slice(b"NTFS    ");
        b[510..512].copy_from_slice(&[0x55, 0xaa]);
        b[11..13].copy_from_slice(&512u16.to_le_bytes());
        b[13] = 8;
        b[0x40] = 0xf6;
        b[0x30..0x38].copy_from_slice(&1u64.to_le_bytes());
        b[4096..4100].copy_from_slice(b"FILE");
        if let Ok(mut v) = ntfs::Volume::open(Cursor::new(b.clone()), 0) {
            let _ = v.find("sienna.vhd");
        }
        assert!(gpt::read(|at, n| Ok(b[at as usize..][..n].to_vec()), b.len() as u64).is_err());
        assert!(vhd::check(&b[..512]).is_err());
    }
}

fn table(first: u64, last: u64, parts: &[(u64, u64)]) -> gpt::Table {
    let p = |(i, (start, len)): (usize, &(u64, u64))| gpt::Part { number: i as u32 + 1, kind: [1; 16], id: [i as u8 + 1; 16], start: *start, len: *len, name: String::new() };
    gpt::Table { parts: parts.iter().enumerate().map(p).collect(), first, last }
}

#[test]
fn finds_the_unused_space_on_this_kind_of_disk() {
    // The layout this was written for: start-up, reserved, Windows, two recovery partitions.
    let mb = 2048;
    let t = table(34, 1_953_525_134, &[(mb, 100 * mb), (101 * mb, 16 * mb), (117 * mb, 912_153 * mb), (912_270 * mb, 939 * mb), (953_212 * mb, 657 * mb)]);
    let (start, len) = t.gap().unwrap();
    assert_eq!(start, 913_209 * mb, "right after the first recovery partition");
    assert_eq!(start + len, 953_212 * mb, "up to the second one");
    for p in &t.parts {
        assert!(start + len <= p.start || start >= p.start + p.len, "must not touch partition {}", p.number);
    }
}

#[test]
fn free_space_edge_cases() {
    assert_eq!(table(34, 10_000_000, &[]).gap(), Some((2048, 9_998_336 - 2048)));
    // Full disk, and gaps smaller than a megabyte.
    assert_eq!(table(34, 409_599, &[(2048, 407_552)]).gap(), None);
    assert_eq!(table(34, 409_599, &[(2048, 2000), (4100, 405_500)]).gap(), None);
    // Partitions listed out of order.
    let t = table(34, 1_000_000, &[(600_000, 100_000), (2048, 100_000)]);
    let (s, n) = t.gap().unwrap();
    assert!(s >= 102_048 && s + n <= 600_000 && s % 2048 == 0 && n % 2048 == 0);
}

#[test]
fn lists_of_pieces_compare_exactly() {
    // The last block counted whole, or cut at the end of the file: the same.
    let (a, b) = ([(4096, 8192), (40960, 8192)], [(4096, 4096), (8192, 4096), (40960, 4608)]);
    assert_eq!(tidy(&a, 12800), tidy(&b, 12800));
    assert!(tidy(&a, 12800).is_some());
    // Any real difference shows: another place, another order, or too short.
    assert_ne!(tidy(&a, 12800), tidy(&[(4096, 8192), (45056, 8192)], 12800));
    assert_ne!(tidy(&a, 12800), tidy(&[(40960, 8192), (4096, 8192)], 12800));
    assert_ne!(tidy(&a, 12800), tidy(&[(4096, 8192), (40961, 8192)], 12800));
    assert_eq!(tidy(&[(4096, 8192)], 12800), None);
}

/// Reads a real Windows-format partition with thousands of small damages in its
/// lists. Whatever happens, it must end, and never crash. To run it:
/// SIENNA_TEST_NTFS=image cargo test -p sienna-boot -- --ignored
#[test]
#[ignore]
fn damaged_partitions_are_survived() {
    let mut b = std::fs::read(std::env::var("SIENNA_TEST_NTFS").unwrap()).unwrap();
    let mut good = ntfs::Volume::open(Cursor::new(&b[..]), 0).unwrap();
    let all = (good.lookup("hiberfil.sys"), good.asleep(), good.list_pieces());
    println!("undamaged: {all:?}");
    drop(good);
    // Every sector that holds a record or a folder list.
    let spots: Vec<usize> = (0..b.len() / 1024).map(|i| i * 1024).filter(|i| matches!(&b[*i..*i + 4], b"FILE" | b"INDX")).collect();
    let mut x = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = |n: usize| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x % n as u64) as usize
    };
    let mut seen = [0usize; 3];
    for round in 0..40_000 {
        // Mostly the records everything hangs on: the first two dozen.
        let s = spots[if round % 4 == 0 { next(spots.len()) } else { next(spots.len().min(28)) }];
        let old: Vec<(usize, u8)> = (0..1 + next(3)).map(|_| s + next(1024)).map(|at| (at, b[at])).collect();
        for (at, _) in &old {
            b[*at] = if next(3) == 0 { 0xff } else { next(256) as u8 };
        }
        let r = ntfs::Volume::open(Cursor::new(&b[..]), 0).and_then(|mut v| v.asleep());
        seen[match r { Ok(false) => 0, Ok(true) => 1, Err(_) => 2 }] += 1;
        for (at, v) in old.iter().rev() {
            b[*at] = *v;
        }
    }
    println!("awake, asleep, refused: {seen:?}");
}
