//! Server side of the small protocol Sienna's own apps use for menus and
//! see-through sidebars.

use crate::state::Sienna;
use sienna_kit::{Menu, MenuItem, Rect};
use smithay::reexports::wayland_server::{
    backend::ClientId, protocol::wl_surface::WlSurface, Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
};
use std::sync::Mutex;

pub mod server {
    #![allow(clippy::all, unused_imports, dead_code, non_upper_case_globals, non_camel_case_types, unused_unsafe)]
    use wayland_server;
    use wayland_server::protocol::*;
    pub mod __interfaces {
        use wayland_server::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("../../protocol/sienna-shell-v1.xml");
    }
    use self::__interfaces::*;
    wayland_scanner::generate_server_code!("../../protocol/sienna-shell-v1.xml");
}

use server::{
    sienna_shell_v1::{self, SiennaShellV1},
    sienna_window_v1::{self, SiennaWindowV1},
};

pub struct WindowData {
    pub surface: WlSurface,
    json: Mutex<String>,
}

pub fn init(dh: &DisplayHandle) {
    dh.create_global::<Sienna, SiennaShellV1, ()>(1, ());
}

impl GlobalDispatch<SiennaShellV1, ()> for Sienna {
    fn bind(_: &mut Self, _: &DisplayHandle, _: &Client, r: New<SiennaShellV1>, _: &(), init: &mut DataInit<'_, Self>) {
        init.init(r, ());
    }
}

impl Dispatch<SiennaShellV1, ()> for Sienna {
    fn request(st: &mut Self, _: &Client, _: &SiennaShellV1, r: sienna_shell_v1::Request, _: &(), _: &DisplayHandle, init: &mut DataInit<'_, Self>) {
        match r {
            sienna_shell_v1::Request::GetWindow { id, surface } => {
                let w = init.init(id, WindowData { surface: surface.clone(), json: Mutex::default() });
                st.sienna_windows.push(w);
            }
            sienna_shell_v1::Request::Notify { title, body, icon } => {
                st.notify(&title, &body, &icon, "");
            }
            _ => {}
        }
    }
}

impl Dispatch<SiennaWindowV1, WindowData> for Sienna {
    fn request(st: &mut Self, _: &Client, res: &SiennaWindowV1, r: sienna_window_v1::Request, d: &WindowData, _: &DisplayHandle, _: &mut DataInit<'_, Self>) {
        use sienna_window_v1::Request as R;
        match r {
            R::MenuData { chunk } => {
                let mut j = d.json.lock().unwrap();
                if j.len() < 400_000 {
                    j.push_str(&chunk);
                }
            }
            R::SetMenubar => {
                let j = std::mem::take(&mut *d.json.lock().unwrap());
                let menus: Vec<Menu> = serde_json::from_str(&j).unwrap_or_default();
                st.with_sienna(d, |w| w.menus = menus);
                st.ui.bar.dirty = true;
                st.queue_redraw();
            }
            R::PopupMenu { x, y, min_width } => {
                let j = std::mem::take(&mut *d.json.lock().unwrap());
                let items: Vec<MenuItem> = serde_json::from_str(&j).unwrap_or_default();
                let at = st.win_of(&d.surface).and_then(|i| st.win(i)).map(|w| w.content());
                if let Some(c) = at {
                    st.open_client_menu(res.clone(), c.x + x as f32, c.y + y as f32, min_width as f32, items);
                } else {
                    res.menu_closed();
                }
            }
            R::SetLights { x, y } => st.with_sienna(d, |w| w.lights_at = (x as f32, y as f32)),
            R::SetFrost { x, y, width, height } => {
                let r = (width > 0 && height > 0).then(|| Rect::new(x as f32, y as f32, width as f32, height as f32));
                st.with_sienna(d, |w| w.frost = r);
                st.queue_redraw();
            }
            _ => {}
        }
    }
    fn destroyed(st: &mut Self, _: ClientId, res: &SiennaWindowV1, _: &WindowData) {
        st.sienna_windows.retain(|w| w != res);
    }
}

impl Sienna {
    fn with_sienna(&mut self, d: &WindowData, f: impl FnOnce(&mut crate::windows::Win)) {
        if let Some(id) = self.win_of(&d.surface) {
            f(self.win_mut(id).unwrap());
        }
    }
    /// The app-side handle for a window, if it's one of Sienna's own apps.
    pub fn sienna_handle(&self, id: u64) -> Option<SiennaWindowV1> {
        let s = self.win(id)?.toplevel.wl_surface().clone();
        self.sienna_windows.iter().find(|w| w.is_alive() && w.data::<WindowData>().is_some_and(|d| d.surface == s)).cloned()
    }
}
