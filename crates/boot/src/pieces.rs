//! Comparing two lists of where a file's pieces are.

/// The same places written one way: neighbours joined, and cut off exactly at
/// the end of the file, since the last block is usually only partly used.
/// None if the pieces don't reach the end of the file.
pub fn tidy(v: &[(u64, u64)], size: u64) -> Option<Vec<(u64, u64)>> {
    let mut o: Vec<(u64, u64)> = vec![];
    let mut left = size;
    for (s, n) in v {
        let n = (*n).min(left);
        if n == 0 {
            continue;
        }
        left -= n;
        match o.last_mut() {
            Some(l) if l.0 + l.1 == *s => l.1 += n,
            _ => o.push((*s, n)),
        }
    }
    (left == 0).then_some(o)
}
