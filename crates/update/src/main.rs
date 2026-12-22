//! sienna-update: makes update files. `os/build/make-update.sh` uses this.
//!   sienna-update key KEYFILE                    prints the public half
//!   sienna-update make KEYFILE FOLDER OUT VERSION DATE PACKAGES NOTE...
//!   sienna-update show FILE                      checks one and says what's in it

use sienna_update::{hex, make, open, public_key, secret_key, unpack, About};
use std::path::Path;

fn run(a: &[&str]) -> Result<(), String> {
    match a {
        ["key", key] => println!("{}", hex(secret_key(Path::new(key))?.verifying_key().as_bytes())),
        ["make", key, from, to, version, date, packages, notes @ ..] if !notes.is_empty() => {
            let key = secret_key(Path::new(key))?;
            if key.verifying_key() != public_key()? {
                return Err("that key doesn't go with crates/update/public-key.txt, so no Sienna would accept the update".into());
            }
            let list = std::fs::read_to_string(packages).map_err(|e| format!("{packages}: {e}"))?;
            let packages = list.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(String::from).collect();
            let notes = notes.iter().map(|n| n.to_string()).collect();
            let a = make(About { version: version.to_string(), date: date.to_string(), notes, packages, ..Default::default() }, Path::new(from), &key, Path::new(to))?;
            println!("Sienna {} with {} files, {:.1} MB", a.version, a.files.len(), a.size as f64 / 1e6);
        }
        ["show", file] => {
            let mut f = std::fs::File::open(file).map_err(|e| format!("{file}: {e}"))?;
            let a = open(&mut f, &public_key()?)?;
            let tmp = std::env::temp_dir().join(format!("sienna-show-{}", std::process::id()));
            let r = unpack(&a, &mut f, &tmp);
            let _ = std::fs::remove_dir_all(&tmp);
            r?;
            println!("Sienna {} of {}: {} files, complete and signed", a.version, a.date, a.files.len());
            a.notes.iter().for_each(|n| println!("  - {n}"));
        }
        _ => return Err("use: sienna-update key|make|show ...".into()),
    }
    Ok(())
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if let Err(e) = run(&a.iter().map(|s| s.as_str()).collect::<Vec<_>>()) {
        eprintln!("sienna-update: {e}");
        std::process::exit(1);
    }
}
