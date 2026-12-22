//! How a whole disk travels from Sienna's Linux box to Windows: through a pipe,
//! as a row of pieces that together cover every byte of it, in order.
//!
//! Each piece starts with a letter, where it goes and how long it is:
//!   D  data, which follows
//!   Z  that many zeros (nothing follows)
//!   P  a line of text to show; X  what went wrong, and the end
//!   E  the end: the size of the disk, and a checksum of everything before

use std::io::{self, Read, Write};

/// The most data in one piece.
pub const CHUNK: usize = 1 << 20;

/// A quick checksum. It only has to notice mistakes, not attacks.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Sum(u64);
impl Default for Sum {
    fn default() -> Self {
        Sum(0x5349_454e_4e41_4f53)
    }
}
impl Sum {
    pub fn add(&mut self, b: &[u8]) {
        let mut c = b.chunks_exact(8);
        for w in &mut c {
            self.word(u64::from_le_bytes(w.try_into().unwrap()));
        }
        let r = c.remainder();
        if !r.is_empty() {
            let mut w = [0u8; 8];
            w[..r.len()].copy_from_slice(r);
            self.word(u64::from_le_bytes(w));
        }
        self.word(b.len() as u64);
    }
    fn word(&mut self, w: u64) {
        self.0 = (self.0 ^ w).wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(29).wrapping_add(0x2545_f491_4f6c_dd1d);
    }
    pub fn of(b: &[u8]) -> u64 {
        let mut s = Self::default();
        s.add(b);
        s.0
    }
}

/// True if there's nothing but zeros in it.
pub fn is_blank(b: &[u8]) -> bool {
    b.chunks(4096).all(|c| c.iter().fold(0, |a, x| a | x) == 0)
}

pub struct Sender<W> {
    out: W,
    at: u64,
    sum: Sum,
}

impl<W: Write> Sender<W> {
    pub fn new(out: W) -> Self {
        Self { out, at: 0, sum: Sum::default() }
    }
    fn head(&mut self, tag: u8, at: u64, len: u64) -> io::Result<()> {
        let mut h = [0u8; 17];
        h[0] = tag;
        h[1..9].copy_from_slice(&at.to_le_bytes());
        h[9..].copy_from_slice(&len.to_le_bytes());
        self.out.write_all(&h)
    }
    pub fn say(&mut self, tag: u8, s: &str) -> io::Result<()> {
        let b = &s.as_bytes()[..s.len().min(4000)];
        self.head(tag, 0, b.len() as u64)?;
        self.out.write_all(b)?;
        self.out.flush()
    }
    pub fn data(&mut self, b: &[u8]) -> io::Result<()> {
        if is_blank(b) {
            return self.zeros(b.len() as u64);
        }
        self.head(b'D', self.at, b.len() as u64)?;
        self.sum.add(b);
        self.at += b.len() as u64;
        self.out.write_all(b)
    }
    pub fn zeros(&mut self, len: u64) -> io::Result<()> {
        if len > 0 {
            self.head(b'Z', self.at, len)?;
            self.at += len;
        }
        Ok(())
    }
    pub fn end(mut self) -> io::Result<()> {
        self.head(b'E', self.at, self.sum.0)?;
        self.out.flush()
    }
}

pub enum Piece {
    /// Where it goes. The bytes are in the buffer.
    Data(u64),
    Zeros(u64, u64),
    Text(String),
    End,
}

pub struct Receiver<R> {
    from: R,
    at: u64,
    size: u64,
    sum: Sum,
}

impl<R: Read> Receiver<R> {
    pub fn new(from: R, size: u64) -> Self {
        Self { from, at: 0, size, sum: Sum::default() }
    }
    /// The next piece. Anything out of order, missing or damaged is an error,
    /// and so is a pipe that simply stops.
    pub fn next(&mut self, b: &mut Vec<u8>) -> Result<Piece, String> {
        let mut h = [0u8; 17];
        self.from.read_exact(&mut h).map_err(|_| "it stopped halfway".to_string())?;
        let n = |i: usize| u64::from_le_bytes(h[i..i + 8].try_into().unwrap());
        let (at, len) = (n(1), n(9));
        let fits = at == self.at && len > 0 && at.checked_add(len).is_some_and(|e| e <= self.size);
        match h[0] {
            b'D' if fits && len <= CHUNK as u64 => {
                b.resize(len as usize, 0);
                self.from.read_exact(b).map_err(|_| "it stopped halfway".to_string())?;
                self.sum.add(b);
                self.at += len;
                Ok(Piece::Data(at))
            }
            b'Z' if fits => {
                self.at += len;
                Ok(Piece::Zeros(at, len))
            }
            t @ (b'P' | b'X') if len <= 4000 => {
                let mut s = vec![0; len as usize];
                self.from.read_exact(&mut s).map_err(|_| "it stopped halfway".to_string())?;
                let s = String::from_utf8_lossy(&s).into_owned();
                if t == b'P' { Ok(Piece::Text(s)) } else { Err(s) }
            }
            b'E' if at == self.size && self.at == self.size => {
                if len == self.sum.0 { Ok(Piece::End) } else { Err("it arrived damaged".into()) }
            }
            _ => Err("it arrived out of order".into()),
        }
    }
}
