//! Colours for light and dark mode, and the user's saved settings.

use crate::gfx::Color;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub dark: bool,
    pub accent: Color,
    /// Window background behind controls.
    pub window: Color,
    /// Lists, documents and other content.
    pub content: Color,
    pub content_alt: Color,
    /// See-through, so the blurred desktop tints it.
    pub sidebar: Color,
    pub toolbar: Color,
    pub text: Color,
    pub text2: Color,
    pub text3: Color,
    pub line: Color,
    pub control: Color,
    pub control_edge: Color,
    pub hover: Color,
    pub press: Color,
    pub field: Color,
    pub group: Color,
    pub select_dim: Color,
    pub red: Color,
    pub orange: Color,
    pub yellow: Color,
    pub green: Color,
    pub blue: Color,
    pub purple: Color,
    pub panel: Color,
    pub panel_edge: Color,
}

pub const ACCENTS: &[(&str, u32, u32)] = &[
    ("Blue", 0x007aff, 0x0a84ff),
    ("Purple", 0x9a4fd1, 0xbf5af2),
    ("Pink", 0xf74f9e, 0xff5fa8),
    ("Red", 0xe0383e, 0xff5257),
    ("Orange", 0xf7821b, 0xff9230),
    ("Yellow", 0xe5a800, 0xffc726),
    ("Green", 0x4fa83d, 0x62ba46),
    ("Sienna", 0xb5532f, 0xd9703f),
    ("Graphite", 0x7f7f84, 0x98989d),
];

impl Theme {
    pub fn new(dark: bool, accent: &str) -> Self {
        let a = ACCENTS.iter().find(|a| a.0 == accent).unwrap_or(&ACCENTS[0]);
        if dark {
            Theme {
                dark,
                accent: Color::hex(a.2),
                window: Color::hex(0x2a2a2c),
                content: Color::hex(0x1e1e20),
                content_alt: Color::hex(0x252527),
                sidebar: Color::rgba(0.150, 0.150, 0.162, 0.80),
                toolbar: Color::hex(0x2f2f32),
                text: Color::white(0.88),
                text2: Color::white(0.56),
                text3: Color::white(0.30),
                line: Color::white(0.10),
                control: Color::white(0.14),
                control_edge: Color::white(0.06),
                hover: Color::white(0.07),
                press: Color::white(0.14),
                field: Color::white(0.07),
                group: Color::white(0.045),
                select_dim: Color::white(0.13),
                red: Color::hex(0xff453a),
                orange: Color::hex(0xff9f0a),
                yellow: Color::hex(0xffd60a),
                green: Color::hex(0x32d74b),
                blue: Color::hex(0x0a84ff),
                purple: Color::hex(0xbf5af2),
                panel: Color::rgba(0.135, 0.135, 0.150, 0.70),
                panel_edge: Color::white(0.17),
            }
        } else {
            Theme {
                dark,
                accent: Color::hex(a.1),
                window: Color::hex(0xf0f0f2),
                content: Color::WHITE,
                content_alt: Color::hex(0xf6f6f8),
                sidebar: Color::rgba(0.945, 0.945, 0.960, 0.80),
                toolbar: Color::hex(0xfafafb),
                text: Color::black(0.86),
                text2: Color::black(0.52),
                text3: Color::black(0.28),
                line: Color::black(0.10),
                control: Color::WHITE,
                control_edge: Color::black(0.13),
                hover: Color::black(0.05),
                press: Color::black(0.11),
                field: Color::WHITE,
                group: Color::white(0.72),
                select_dim: Color::black(0.10),
                red: Color::hex(0xff3b30),
                orange: Color::hex(0xff9500),
                yellow: Color::hex(0xffcc00),
                green: Color::hex(0x28c840),
                blue: Color::hex(0x007aff),
                purple: Color::hex(0xaf52de),
                panel: Color::rgba(0.965, 0.965, 0.980, 0.68),
                panel_edge: Color::white(0.55),
            }
        }
    }
    pub fn of(s: &Settings) -> Self {
        Self::new(s.dark, &s.accent)
    }
}

/// Everything the user can change in System Settings. Saved as JSON; the
/// desktop and every app watch the file and update themselves when it changes.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub dark: bool,
    pub accent: String,
    pub wallpaper: String,
    pub dock_size: f32,
    pub dock_magnify: bool,
    pub dock_zoom: f32,
    pub dock_autohide: bool,
    pub dock_pins: Vec<String>,
    /// Apps whose icons were taken away from Launchpad and search.
    pub hidden_apps: Vec<String>,
    pub show_running_dots: bool,
    pub clock_24h: bool,
    pub clock_seconds: bool,
    pub clock_date: bool,
    pub natural_scroll: bool,
    pub pointer_speed: f32,
    pub scroll_speed: f32,
    pub key_layout: String,
    pub repeat_delay: i32,
    pub repeat_rate: i32,
    pub volume: u32,
    pub muted: bool,
    pub brightness: f32,
    pub night_shift: bool,
    pub do_not_disturb: bool,
    pub animations: bool,
    pub scale: f32,
    pub resolution: Option<(u16, u16)>,
    pub lock_minutes: u32,
    pub full_name: String,
    pub welcomed: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            dark: false,
            accent: "Blue".into(),
            wallpaper: "dunes".into(),
            dock_size: 52.0,
            dock_magnify: true,
            dock_zoom: 1.55,
            dock_autohide: false,
            dock_pins: [
                "sienna-files",
                "sienna-launcher",
                "sienna-browser",
                "microsoft-edge",
                "sienna-notes",
                "sienna-calendar",
                "sienna-photos",
                "sienna-music",
                "sienna-store",
                "sienna-winapps",
                "claude",
                "sienna-terminal",
                "sienna-settings",
            ]
            .map(String::from)
            .to_vec(),
            hidden_apps: vec![],
            show_running_dots: true,
            clock_24h: false,
            clock_seconds: false,
            clock_date: true,
            natural_scroll: false,
            pointer_speed: 0.0,
            scroll_speed: 1.0,
            key_layout: "us".into(),
            repeat_delay: 320,
            repeat_rate: 32,
            volume: 60,
            muted: false,
            brightness: 1.0,
            night_shift: false,
            do_not_disturb: false,
            animations: true,
            scale: 1.0,
            resolution: None,
            lock_minutes: 0,
            full_name: "Sienna User".into(),
            welcomed: false,
        }
    }
}

pub fn config_dir() -> PathBuf {
    let base = std::env::var("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|_| {
        PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/root".into())).join(".config")
    });
    base.join("sienna")
}

impl Settings {
    pub fn path() -> PathBuf {
        config_dir().join("settings.json")
    }
    pub fn load() -> Self {
        std::fs::read_to_string(Self::path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }
    pub fn save(&self) {
        let p = Self::path();
        let _ = std::fs::create_dir_all(p.parent().unwrap());
        // Write to the side and rename, so nobody reads a half-written file.
        let tmp = p.with_extension(format!("tmp{}", std::process::id()));
        if let Ok(s) = serde_json::to_string_pretty(self) {
            if std::fs::write(&tmp, s).is_ok() {
                let _ = std::fs::rename(&tmp, &p);
            }
        }
    }
    /// Loads, changes and saves in one step, so two programs changing different
    /// settings don't undo each other.
    pub fn change(f: impl FnOnce(&mut Settings)) -> Settings {
        let mut s = Self::load();
        f(&mut s);
        s.save();
        s
    }
    pub fn mtime() -> Option<std::time::SystemTime> {
        std::fs::metadata(Self::path()).ok()?.modified().ok()
    }
}
