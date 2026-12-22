//! Wi-Fi and Bluetooth, for PCs that have them. Talks to the system services
//! that run them (iwd and BlueZ) from a background thread.

use crate::sys;
use sienna_kit::{client, ui::hash_id, Align, Color, Look, Rect, Sym, TextStyle, Ui};
use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use zbus::blocking::Connection;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

#[derive(Clone, Default)]
pub struct Net {
    path: String,
    name: String,
    secure: bool,
    /// Networks for offices and schools, which need more than a password.
    office: bool,
    known: Option<String>,
    on: bool,
    /// 0 to 3.
    bars: u8,
}
#[derive(Clone, Default)]
pub struct Wifi {
    pub here: bool,
    on: bool,
    nets: Vec<Net>,
}
#[derive(Clone, Default)]
pub struct Dev {
    path: String,
    name: String,
    icon: &'static str,
    paired: bool,
    on: bool,
}
#[derive(Clone, Default)]
pub struct Blue {
    pub here: bool,
    on: bool,
    looking: bool,
    devs: Vec<Dev>,
}

enum Ask {
    Join(String, Option<String>),
    Leave,
    Forget(String),
    Power(bool),
    BluePower(bool),
    Look(bool),
    Connect(String, bool),
    Disconnect(String),
    Remove(String),
}
enum News {
    Wifi(Wifi),
    Blue(Blue),
    Code(Option<String>),
    Done(String, Result<(), String>),
}

type Props = HashMap<String, OwnedValue>;
type Objects = HashMap<OwnedObjectPath, HashMap<String, Props>>;

const IWD: &str = "net.connman.iwd";
const BLUEZ: &str = "org.bluez";

fn text(p: &Props, k: &str) -> String {
    p.get(k).and_then(|v| <&str>::try_from(v).ok()).unwrap_or("").to_string()
}
fn yes(p: &Props, k: &str) -> bool {
    p.get(k).and_then(|v| bool::try_from(v).ok()).unwrap_or(false)
}
fn objects(c: &Connection, who: &str) -> Objects {
    c.call_method(Some(who), "/", Some("org.freedesktop.DBus.ObjectManager"), "GetManagedObjects", &()).ok().and_then(|m| m.body().deserialize().ok()).unwrap_or_default()
}
fn call(c: &Connection, who: &str, path: &str, iface: &str, m: &str) -> Result<(), String> {
    c.call_method(Some(who), path, Some(iface), m, &()).map(|_| ()).map_err(|e| match e {
        zbus::Error::MethodError(n, why, _) => format!("{}: {}", n.as_str(), why.unwrap_or_default()),
        e => e.to_string(),
    })
}
fn set(c: &Connection, who: &str, path: &str, iface: &str, k: &str, v: bool) -> Result<(), String> {
    c.call_method(Some(who), path, Some("org.freedesktop.DBus.Properties"), "Set", &(iface, k, Value::from(v))).map(|_| ()).map_err(|e| e.to_string())
}

/// Hands the typed password to iwd when it asks.
struct Password(Arc<Mutex<Option<String>>>);
#[zbus::interface(name = "net.connman.iwd.Agent")]
impl Password {
    fn release(&self) {}
    fn request_passphrase(&self, _network: OwnedObjectPath) -> zbus::fdo::Result<String> {
        self.0.lock().unwrap().clone().ok_or_else(|| zbus::fdo::Error::Failed("no password was given".into()))
    }
    fn cancel(&self, _reason: String) {}
}

/// Answers BlueZ' questions while pairing, and shows codes to type.
struct Pairing(Sender<News>, client::Waker);
impl Pairing {
    fn show(&self, s: Option<String>) {
        let _ = self.0.send(News::Code(s));
        self.1.wake();
    }
}
#[zbus::interface(name = "org.bluez.Agent1")]
impl Pairing {
    fn release(&self) {}
    fn request_pin_code(&self, _d: OwnedObjectPath) -> String {
        self.show(Some("0000".into()));
        "0000".into()
    }
    fn display_pin_code(&self, _d: OwnedObjectPath, pin: String) {
        self.show(Some(pin));
    }
    fn request_passkey(&self, _d: OwnedObjectPath) -> u32 {
        0
    }
    fn display_passkey(&self, _d: OwnedObjectPath, key: u32, _entered: u16) {
        self.show(Some(format!("{key:06}")));
    }
    fn request_confirmation(&self, _d: OwnedObjectPath, key: u32) {
        self.show(Some(format!("{key:06}")));
    }
    fn request_authorization(&self, _d: OwnedObjectPath) {}
    fn authorize_service(&self, _d: OwnedObjectPath, _uuid: String) {}
    fn cancel(&self) {
        self.show(None);
    }
}

fn wifi(c: &Connection) -> (Wifi, Option<String>, Option<String>) {
    let all = objects(c, IWD);
    let find = |i: &str| all.iter().find(|(_, v)| v.contains_key(i)).map(|(p, _)| p.to_string());
    let device = find("net.connman.iwd.Device");
    let station = find("net.connman.iwd.Station");
    let mut w = Wifi { here: device.is_some(), ..Default::default() };
    w.on = all.values().filter_map(|v| v.get("net.connman.iwd.Device")).any(|p| yes(p, "Powered"));
    if let Some(s) = &station {
        let near: Vec<(OwnedObjectPath, i16)> = c.call_method(Some(IWD), s.as_str(), Some("net.connman.iwd.Station"), "GetOrderedNetworks", &()).ok().and_then(|m| m.body().deserialize().ok()).unwrap_or_default();
        for (p, signal) in near {
            let Some(n) = all.get(&p).and_then(|v| v.get("net.connman.iwd.Network")) else { continue };
            let kind = text(n, "Type");
            let known = n.get("KnownNetwork").and_then(|v| <&ObjectPath>::try_from(v).ok()).map(|p| p.to_string());
            w.nets.push(Net {
                path: p.to_string(),
                name: text(n, "Name"),
                secure: kind != "open",
                office: kind == "8021x",
                known,
                on: yes(n, "Connected"),
                bars: match signal { s if s > -5800 => 3, s if s > -7000 => 2, s if s > -8000 => 1, _ => 0 },
            });
        }
    }
    (w, device, station)
}

fn blue(c: &Connection) -> (Blue, Option<String>) {
    let all = objects(c, BLUEZ);
    let ad = all.iter().find_map(|(p, v)| v.get("org.bluez.Adapter1").map(|a| (p.to_string(), a)));
    let mut b = Blue { here: ad.is_some(), ..Default::default() };
    if let Some((_, a)) = &ad {
        (b.on, b.looking) = (yes(a, "Powered"), yes(a, "Discovering"));
    }
    for (p, v) in &all {
        let Some(d) = v.get("org.bluez.Device1") else { continue };
        let name = text(d, "Name");
        let (paired, near) = (yes(d, "Paired"), d.contains_key("RSSI"));
        if name.is_empty() || !(paired || near) {
            continue;
        }
        let icon = match text(d, "Icon").as_str() {
            i if i.starts_with("audio") => "speaker",
            "input-keyboard" => "keyboard",
            "input-mouse" => "mouse",
            "input-gaming" => "gamepad",
            i if i.starts_with("computer") => "desktop",
            _ => "bluetooth",
        };
        b.devs.push(Dev { path: p.to_string(), name, icon, paired, on: yes(d, "Connected") });
    }
    b.devs.sort_by(|x, y| (y.paired, y.on, &x.name).cmp(&(x.paired, x.on, &y.name)));
    (b, ad.map(|a| a.0))
}

fn work(asks: Receiver<Ask>, news: Sender<News>, waker: client::Waker) {
    let Ok(c) = Connection::system() else { return };
    let send = |n: News| {
        let _ = news.send(n);
        waker.wake();
    };
    let pass = Arc::new(Mutex::new(None));
    let _ = c.object_server().at("/sienna/wifi", Password(pass.clone()));
    let _ = c.object_server().at("/sienna/bluetooth", Pairing(news.clone(), waker.clone()));
    let mut scanned: Option<Instant> = None;
    let mut agents = (false, false);
    // Joining needs this program to be known as the one that has the password.
    // Said again before each try, in case the service has restarted since.
    let known = |c: &Connection| {
        let p = ObjectPath::try_from("/sienna/wifi").unwrap();
        c.call_method(Some(IWD), "/net/connman/iwd", Some("net.connman.iwd.AgentManager"), "RegisterAgent", &(p,)).is_ok()
    };
    loop {
        let (w, device, station) = wifi(&c);
        let (b, adapter) = blue(&c);
        if w.here && !agents.0 {
            agents.0 = known(&c);
        }
        if b.here && !agents.1 {
            let p = ObjectPath::try_from("/sienna/bluetooth").unwrap();
            agents.1 = c.call_method(Some(BLUEZ), "/org/bluez", Some("org.bluez.AgentManager1"), "RegisterAgent", &(p.clone(), "KeyboardDisplay")).is_ok();
            let _ = c.call_method(Some(BLUEZ), "/org/bluez", Some("org.bluez.AgentManager1"), "RequestDefaultAgent", &(p,));
        }
        if w.on && scanned.is_none_or(|t| t.elapsed() > Duration::from_secs(12)) {
            if let Some(s) = &station {
                let _ = call(&c, IWD, s, "net.connman.iwd.Station", "Scan");
                scanned = Some(Instant::now());
            }
        }
        send(News::Wifi(w));
        send(News::Blue(b));
        let ask = match asks.recv_timeout(Duration::from_millis(1500)) {
            Ok(a) => a,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(_) => return,
        };
        let on = |p: &Option<String>, i: &str, m: &str| p.as_ref().map_or(Err("The adapter was unplugged.".into()), |p| call(&c, if i.starts_with("org") { BLUEZ } else { IWD }, p, i, m));
        match ask {
            Ask::Join(p, pw) => {
                known(&c);
                *pass.lock().unwrap() = pw;
                let r = call(&c, IWD, &p, "net.connman.iwd.Network", "Connect").map_err(|e| match e {
                    e if e.contains("Failed") || e.contains("Aborted") => "Couldn't join. Check the password and try again.".to_string(),
                    e if e.contains("InvalidFormat") => "Wi-Fi passwords have 8 to 63 characters.".into(),
                    e => e,
                });
                *pass.lock().unwrap() = None;
                send(News::Done(p, r));
            }
            Ask::Leave => {
                let _ = on(&station, "net.connman.iwd.Station", "Disconnect");
            }
            Ask::Forget(p) => {
                let _ = call(&c, IWD, &p, "net.connman.iwd.KnownNetwork", "Forget");
            }
            Ask::Power(v) => {
                if let Some(d) = &device {
                    let _ = set(&c, IWD, d, "net.connman.iwd.Device", "Powered", v);
                }
            }
            Ask::BluePower(v) => {
                if let Some(a) = &adapter {
                    let r = set(&c, BLUEZ, a, "org.bluez.Adapter1", "Powered", v);
                    send(News::Done(String::new(), r));
                }
            }
            Ask::Look(v) => {
                let _ = on(&adapter, "org.bluez.Adapter1", if v { "StartDiscovery" } else { "StopDiscovery" });
            }
            Ask::Connect(p, paired) => {
                let d = "org.bluez.Device1";
                let r = if paired { Ok(()) } else { call(&c, BLUEZ, &p, d, "Pair").and_then(|_| set(&c, BLUEZ, &p, d, "Trusted", true)) };
                let r = r.and_then(|_| call(&c, BLUEZ, &p, d, "Connect")).map_err(|_| "Couldn't connect. Make sure it's switched on, close by and ready to pair.".to_string());
                send(News::Code(None));
                send(News::Done(p, r));
            }
            Ask::Disconnect(p) => {
                let _ = call(&c, BLUEZ, &p, "org.bluez.Device1", "Disconnect");
            }
            Ask::Remove(p) => {
                if let (Some(a), Ok(o)) = (&adapter, ObjectPath::try_from(p.as_str())) {
                    let _ = c.call_method(Some(BLUEZ), a.as_str(), Some("org.bluez.Adapter1"), "RemoveDevice", &(o,));
                }
            }
        }
    }
}

/// What the settings window keeps about both.
pub struct Wireless {
    asks: Sender<Ask>,
    news: Receiver<News>,
    pub wifi: Option<Wifi>,
    pub blue: Option<Blue>,
    busy: Option<String>,
    code: Option<String>,
    err: Option<String>,
    /// The network whose password is being typed.
    typing: Option<Net>,
    pw: String,
    /// The password question has only just opened.
    fresh: bool,
}

impl Wireless {
    pub fn start(waker: client::Waker) -> Self {
        let (asks, rx) = channel();
        let (tx, news) = channel();
        std::thread::spawn(move || work(rx, tx, waker));
        Self { asks, news, wifi: None, blue: None, busy: None, code: None, err: None, typing: None, pw: String::new(), fresh: false }
    }
    pub fn update(&mut self) {
        while let Ok(n) = self.news.try_recv() {
            match n {
                News::Wifi(w) => self.wifi = Some(w),
                News::Blue(b) => self.blue = Some(b),
                News::Code(c) => self.code = c,
                News::Done(p, r) => {
                    if self.busy.as_ref() == Some(&p) {
                        self.busy = None;
                    }
                    self.err = r.err();
                }
            }
        }
    }
    fn ask(&mut self, a: Ask) {
        self.err = None;
        let _ = self.asks.send(a);
    }

    fn list_row(ui: &mut Ui, r: Rect, first: bool, id: &str) -> bool {
        let th = ui.th;
        if !first {
            ui.hline(r.x + 46.0, r.y, r.w - 46.0);
        }
        let resp = ui.interact(hash_id(("row", id)), r);
        if resp.hovered {
            ui.cv.fill(r.inset(2.0), 6.0, th.hover);
        }
        resp.clicked
    }
    fn trouble(&self, ui: &mut Ui, x: f32, w: f32, y: &mut f32) {
        if let Some(e) = &self.err {
            let c = ui.th.red;
            *y += ui.cv.paragraph(Rect::new(x + 4.0, *y - 8.0, w - 8.0, 60.0), e, &TextStyle::new(12.5, c), Align::Left) + 8.0;
        }
    }

    /// The Wi-Fi part of the Network page. Nothing if the PC has no Wi-Fi.
    pub fn wifi_ui(&mut self, ui: &mut Ui, x: f32, w: f32, y: &mut f32) {
        let Some(wi) = self.wifi.clone().filter(|w| w.here) else { return };
        let th = ui.th;
        let g = Rect::new(x, *y, w, 48.0);
        ui.group(g);
        ui.label(Rect::new(x + 14.0, g.y, 200.0, g.h), "Wi-Fi", &TextStyle::new(13.0, th.text).semibold(), Align::Left);
        let mut on = wi.on;
        if ui.toggle(Rect::new(g.right() - 52.0, g.y + 13.0, 38.0, 22.0), "wifi-on", &mut on) {
            self.ask(Ask::Power(on));
            if let Some(w) = &mut self.wifi {
                w.on = on;
            }
        }
        *y += g.h + 14.0;
        if !wi.on {
            return;
        }
        self.trouble(ui, x, w, y);
        if wi.nets.is_empty() {
            ui.label(Rect::new(x + 30.0, *y, w, 24.0), "Looking for networks…", &TextStyle::new(12.5, th.text2), Align::Left);
            ui.spinner(Rect::new(x + 4.0, *y + 4.0, 16.0, 16.0));
            *y += 40.0;
            return;
        }
        let h = 40.0;
        let g = Rect::new(x, *y, w, h * wi.nets.len() as f32);
        ui.group(g);
        for (i, n) in wi.nets.iter().enumerate() {
            let r = Rect::new(x, g.y + i as f32 * h, w, h);
            let clicked = Self::list_row(ui, r, i == 0, &n.path);
            let col = if n.on { th.accent } else { th.text.fade([0.3, 0.5, 0.75, 1.0][n.bars as usize]) };
            ui.cv.symbol("wifi", Rect::new(r.x + 14.0, r.cy() - 9.0, 18.0, 18.0), col, 1.4);
            ui.label(Rect::new(r.x + 46.0, r.y, w - 230.0, h), &n.name, &TextStyle::new(13.0, th.text), Align::Left);
            if n.secure {
                ui.cv.symbol("lock", Rect::new(r.right() - 28.0, r.cy() - 7.0, 14.0, 14.0), th.text2, 1.2);
            }
            let side = Rect::new(r.right() - 150.0, r.y, 114.0, h);
            if self.busy.as_ref() == Some(&n.path) {
                ui.spinner(Rect::new(side.right() - 18.0, r.cy() - 8.0, 16.0, 16.0));
            } else if n.on {
                ui.label(side, "Connected", &TextStyle::new(12.5, th.green), Align::Right);
            } else if n.known.is_some() {
                ui.label(side, "Saved", &TextStyle::new(12.5, th.text2), Align::Right);
            }
            let id = hash_id(("net", &n.path));
            let mut m = vec![sienna_kit::MenuItem::new(if n.on { "leave" } else { "join" }, if n.on { "Disconnect" } else { "Join" })];
            if n.known.is_some() {
                m.push(sienna_kit::MenuItem::new("forget", "Forget This Network"));
            }
            if ui.hovering(r) && ui.inp.pressed[1] {
                ui.context_menu(id, m);
            }
            let pick = ui.menu_choice(id);
            match pick.as_deref() {
                Some("leave") => self.ask(Ask::Leave),
                Some("forget") => {
                    if let Some(k) = &n.known {
                        self.ask(Ask::Forget(k.clone()));
                    }
                }
                _ => {}
            }
            if (clicked && !n.on || pick.as_deref() == Some("join")) && self.busy.is_none() {
                if n.office {
                    self.err = Some("This network needs a user name as well as a password, which Sienna can't do yet.".into());
                } else if n.secure && n.known.is_none() {
                    (self.typing, self.pw, self.err, self.fresh) = (Some(n.clone()), String::new(), None, true);
                    ui.repaint();
                } else {
                    self.busy = Some(n.path.clone());
                    self.ask(Ask::Join(n.path.clone(), None));
                }
            }
        }
        *y += g.h + 18.0;
    }

    pub fn asking(&self) -> bool {
        self.typing.is_some()
    }
    /// The password question, on top of everything.
    pub fn dialog(&mut self, ui: &mut Ui) {
        let Some(n) = self.typing.clone() else { return };
        // Not during the click that opened this: that would count as clicking
        // outside the box, and take the keyboard away again.
        if self.fresh && ui.inp.pressed[0] {
            ui.repaint();
        } else if std::mem::take(&mut self.fresh) {
            ui.focus("wifi-pw");
        }
        let th = ui.th;
        let b = ui.bounds();
        ui.cv.rect(b, Color::black(if th.dark { 0.42 } else { 0.22 }));
        let r = b.centered(380.0, 156.0);
        sys::sheet(ui, r);
        ui.label(Rect::new(r.x + 22.0, r.y + 16.0, r.w - 44.0, 22.0), &format!("Join \u{201c}{}\u{201d}", n.name), &TextStyle::new(14.5, th.text).semibold(), Align::Left);
        ui.label(Rect::new(r.x + 22.0, r.y + 40.0, r.w - 44.0, 18.0), "Type the network's password.", &TextStyle::new(12.5, th.text2), Align::Left);
        let f = ui.password(Rect::new(r.x + 22.0, r.y + 68.0, r.w - 44.0, 28.0), "wifi-pw", &mut self.pw, "Password");
        let ok = self.pw.len() >= 8;
        if ui.button_look(Rect::new(r.right() - 122.0, r.bottom() - 42.0, 100.0, 27.0), "Join", Look::Primary, ok) || (f.submitted && ok) {
            self.busy = Some(n.path.clone());
            let pw = std::mem::take(&mut self.pw);
            self.ask(Ask::Join(n.path, Some(pw)));
            self.typing = None;
        } else if ui.button(Rect::new(r.right() - 222.0, r.bottom() - 42.0, 90.0, 27.0), "Cancel") || ui.key_sym(Sym::Escape) {
            self.typing = None;
            self.pw.clear();
        }
    }

    pub fn blue_ui(&mut self, ui: &mut Ui, x: f32, w: f32, y: &mut f32) {
        let th = ui.th;
        let Some(b) = self.blue.clone() else {
            ui.spinner(Rect::new(x + w / 2.0 - 12.0, *y + 20.0, 24.0, 24.0));
            *y += 70.0;
            return;
        };
        if !b.here {
            ui.label(Rect::new(x, *y + 30.0, w, 24.0), "No Bluetooth adapter was found.", &TextStyle::new(13.0, th.text2), Align::Center);
            *y += 80.0;
            return;
        }
        let g = Rect::new(x, *y, w, 48.0);
        ui.group(g);
        ui.label(Rect::new(x + 14.0, g.y, 200.0, g.h), "Bluetooth", &TextStyle::new(13.0, th.text).semibold(), Align::Left);
        let mut on = b.on;
        if ui.toggle(Rect::new(g.right() - 52.0, g.y + 13.0, 38.0, 22.0), "bt-on", &mut on) {
            self.ask(Ask::BluePower(on));
            if let Some(b) = &mut self.blue {
                b.on = on;
            }
        }
        *y += g.h + 14.0;
        if !b.on {
            return;
        }
        if !b.looking && self.busy.is_none() {
            self.busy = Some("look".into());
            let _ = self.asks.send(Ask::Look(true));
        } else if b.looking && self.busy.as_deref() == Some("look") {
            self.busy = None;
        }
        self.trouble(ui, x, w, y);
        if let Some(c) = &self.code {
            ui.label(Rect::new(x, *y - 6.0, w, 24.0), &format!("Code: {c}   Type it on the device if it asks."), &TextStyle::new(13.5, th.text).semibold(), Align::Left);
            *y += 26.0;
        }
        for (mine, title) in [(true, "My devices"), (false, "Nearby")] {
            let v: Vec<Dev> = b.devs.iter().filter(|d| d.paired == mine).cloned().collect();
            if v.is_empty() && mine {
                continue;
            }
            ui.label(Rect::new(x + 2.0, *y, 300.0, 20.0), title, &TextStyle::new(13.0, th.text).semibold(), Align::Left);
            if !mine {
                ui.spinner(Rect::new(x + 60.0, *y + 3.0, 14.0, 14.0));
            }
            *y += 26.0;
            if v.is_empty() {
                ui.label(Rect::new(x + 2.0, *y, w, 20.0), "Switch your device to pairing mode and it will show up here.", &TextStyle::new(12.5, th.text2), Align::Left);
                *y += 34.0;
                continue;
            }
            let g = Rect::new(x, *y, w, 42.0 * v.len() as f32);
            ui.group(g);
            for (i, d) in v.iter().enumerate() {
                let r = Rect::new(x, g.y + i as f32 * 42.0, w, 42.0);
                Self::list_row(ui, r, i == 0, &d.path);
                ui.cv.symbol(d.icon, Rect::new(r.x + 14.0, r.cy() - 9.0, 18.0, 18.0), if d.on { th.accent } else { th.text2 }, 1.3);
                ui.label(Rect::new(r.x + 46.0, r.y, w - 250.0, 42.0), &d.name, &TextStyle::new(13.0, th.text), Align::Left);
                let btn = Rect::new(r.right() - 104.0, r.cy() - 13.0, 92.0, 26.0);
                if self.busy.as_ref() == Some(&d.path) {
                    ui.spinner(Rect::new(btn.right() - 20.0, r.cy() - 8.0, 16.0, 16.0));
                } else if ui.button(btn, if d.on { "Disconnect" } else { "Connect" }) {
                    if d.on {
                        self.ask(Ask::Disconnect(d.path.clone()));
                    } else {
                        self.busy = Some(d.path.clone());
                        self.ask(Ask::Connect(d.path.clone(), d.paired));
                    }
                }
                if d.paired && !d.on && ui.icon_button(Rect::new(btn.x - 32.0, r.cy() - 13.0, 26.0, 26.0), "trash") {
                    self.ask(Ask::Remove(d.path.clone()));
                }
            }
            *y += g.h + 18.0;
        }
    }
}
