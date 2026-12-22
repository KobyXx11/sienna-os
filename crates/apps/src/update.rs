//! Newer versions of Sienna: looking for them, saying so and installing them.
//! System Settings shows all this under Software Update.
//!   sienna-apps update [FILE]            says what's there
//!   sienna-apps update --install [FILE]  installs it
//!   sienna-apps update --back            goes back to the version before
//!   sienna-apps update --watch           what the desktop runs now and then

use crate::{sys, Res};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Clone, Default, Deserialize)]
#[serde(default)]
pub struct News {
    /// The version that's installed.
    pub have: String,
    pub new: Option<New>,
    /// What's wrong with an update that was found but can't be used.
    pub bad: Option<String>,
    /// The version to go back to, if there is one.
    pub back: Option<String>,
    /// Set after a new version didn't start and the old one came back by itself.
    pub went_back: Option<String>,
}
#[derive(Clone, Default, Deserialize)]
#[serde(default)]
pub struct New {
    pub version: String,
    pub date: String,
    pub notes: Vec<String>,
    pub size: u64,
}

impl New {
    /// "22 December 2026 · 9.4 MB"
    pub fn details(&self) -> String {
        let day = chrono::NaiveDate::parse_from_str(&self.date, "%Y-%m-%d").map(|d| d.format("%-d %B %Y").to_string());
        format!("{} · {}", day.unwrap_or_else(|_| self.date.clone()), sienna_kit::files::human_size(self.size))
    }
}

pub fn look(file: Option<&str>) -> Result<News, String> {
    let mut news = None;
    sys::helper(json!({"op": "look", "file": file}), |l| {
        if l.starts_with('{') {
            news = serde_json::from_str(l).ok();
        }
    })?;
    news.ok_or_else(|| "Sienna's system helper gave no answer.".into())
}

/// Which versions people have heard about already, so nobody is told twice.
#[derive(Default, PartialEq, Clone, Serialize, Deserialize)]
#[serde(default)]
struct Told {
    new: String,
    back: String,
}

fn watch() -> Result<(), String> {
    // Getting this far means the desktop has been up for a while.
    sys::helper(json!({"op": "settled"}), |_| {})?;
    let news = look(None)?;
    let f = sienna_kit::theme::config_dir().join("update-told.json");
    let mut told: Told = std::fs::read_to_string(&f).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let before = told.clone();
    if let Some(v) = &news.went_back {
        if told.back != *v {
            told.back = v.clone();
            sys::notify_app(&format!("Sienna went back to version {}", v.trim()), "The new version didn't start properly. Everything is as it was before.", "sienna-settings", "sienna-settings:update");
        }
    } else {
        told.back.clear();
    }
    if let Some(n) = news.new.filter(|n| n.version != told.new) {
        told.new = n.version.clone();
        sys::notify_app(&format!("Sienna {} is ready", n.version), "Click here to see what's new and to install it.", "sienna-settings", "sienna-settings:update");
    }
    if told != before {
        let _ = std::fs::write(f, serde_json::to_string(&told).unwrap_or_default());
    }
    Ok(())
}

pub fn run(args: Vec<String>) -> Res {
    let (flag, rest) = match args.first() {
        Some(a) if a.starts_with("--") => (a.as_str(), args.get(1)),
        a => ("", a),
    };
    let file = rest.map(|f| std::path::absolute(f).map_or(f.clone(), |p| p.to_string_lossy().into_owned()));
    match flag {
        "--watch" => watch()?,
        "--back" => sys::helper(json!({"op": "go-back"}), |l| println!("{l}"))?,
        "--reopen" => sys::helper(json!({"op": "reopen"}), |_| {})?,
        "--install" => {
            sys::helper(json!({"op": "renew", "file": file}), |l| println!("{l}"))?;
            println!("Installed. `sienna-apps update --reopen` starts using it, and closes all apps.");
        }
        "" => {
            let n = look(file.as_deref())?;
            println!("Sienna {}", n.have);
            match n.new {
                Some(n) => println!("Sienna {} is ready ({})\n{}", n.version, n.details(), n.notes.iter().map(|l| format!("  - {l}")).collect::<Vec<_>>().join("\n")),
                None => println!("{}", n.bad.unwrap_or_else(|| "That's the newest version.".into())),
            }
        }
        f => return Err(format!("{f} isn't something this can do").into()),
    }
    Ok(())
}
