//! sienna-kit: drawing, text, icons, widgets and windows for Sienna's desktop and apps.

/// The version all of Sienna's programs have in common.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub mod apps;
pub mod calc;
#[cfg(feature = "client")]
pub mod client;
pub mod editor;
pub mod files;
pub mod gfx;
pub mod icons;
pub mod menu;
pub mod symbols;
pub mod text;
pub mod theme;
pub mod ui;
pub mod wallpaper;

pub use gfx::{Align, Canvas, Color, Image, Paint, Radii, Rect};
pub use menu::{Menu, MenuItem};
pub use text::TextStyle;
pub use theme::{Settings, Theme};
pub use ui::{Cmd, Cursor, Input, Key, Look, Memory, Mods, Sym, Ui};

/// The desktop integration protocol, generated from protocol/sienna-shell-v1.xml.
#[cfg(feature = "client")]
pub mod protocol {
    pub mod client {
        #![allow(clippy::all, unused_imports, dead_code, non_upper_case_globals, non_camel_case_types, unused_unsafe)]
        use wayland_client;
        use wayland_client::protocol::*;
        pub mod __interfaces {
            use wayland_client::protocol::__interfaces::*;
            wayland_scanner::generate_interfaces!("../../protocol/sienna-shell-v1.xml");
        }
        use self::__interfaces::*;
        wayland_scanner::generate_client_code!("../../protocol/sienna-shell-v1.xml");
    }
}
