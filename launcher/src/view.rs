//! The window that shows Sienna. Windows draws the pointer itself, so it's
//! always exactly where your mouse is, and the picture comes straight from
//! the virtual machine.

use crate::win::wide;
use std::collections::HashSet;
use std::io::{Read, Write};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering::*};
use std::sync::{mpsc, Mutex, OnceLock};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, DragQueryPoint, HDROP};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const WM_FRAME: u32 = WM_APP + 1;
const WM_CURSOR: u32 = WM_APP + 2;
const WM_BYE: u32 = WM_APP + 3;
const RESIZE_TIMER: usize = 7;

struct Frame {
    px: Vec<u32>,
    w: i32,
    h: i32,
    dirty: Option<RECT>,
    cursor: Option<Vec<u8>>,
    live: bool,
}

static FRAME: Mutex<Frame> = Mutex::new(Frame { px: vec![], w: 0, h: 0, dirty: None, cursor: None, live: false });
static OUT: OnceLock<mpsc::Sender<Vec<u8>>> = OnceLock::new();
static HWND_: AtomicIsize = AtomicIsize::new(0);
static ASKED_OFF: AtomicBool = AtomicBool::new(false);
static ENDED: AtomicBool = AtomicBool::new(false);
static FULL: AtomicBool = AtomicBool::new(false);
static KEYS: Mutex<Option<HashSet<u16>>> = Mutex::new(None);
static STATE: Mutex<St> = Mutex::new(St { cursor: 0, buttons: 0, old: [0; 4], sized: (0, 0) });

struct St {
    cursor: isize,
    buttons: u8,
    old: [i32; 4],
    sized: (i32, i32),
}

fn send(kind: u8, d: &[u8]) {
    let mut m = vec![kind];
    m.extend((d.len() as u32).to_le_bytes());
    m.extend(d);
    if let Some(o) = OUT.get() {
        let _ = o.send(m);
    }
}

/// Shows the window until Sienna shuts down or the window is closed.
pub fn run(from: impl Read + Send + 'static, mut to: impl Write + Send + 'static) {
    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    let _ = OUT.set(tx);
    std::thread::spawn(move || {
        while let Ok(mut m) = rx.recv() {
            while let Ok(more) = rx.try_recv() {
                m.extend(more);
            }
            if to.write_all(&m).and_then(|_| to.flush()).is_err() {
                return;
            }
        }
    });
    *KEYS.lock().unwrap() = Some(HashSet::new());
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let inst = GetModuleHandleW(null_mut());
        let class = wide("SiennaView");
        let icon = LoadIconW(inst, 1 as *const u16);
        let wc = WNDCLASSW { style: 0, lpfnWndProc: Some(proc), cbClsExtra: 0, cbWndExtra: 0, hInstance: inst, hIcon: icon, hCursor: null_mut(), hbrBackground: null_mut(), lpszMenuName: null_mut(), lpszClassName: class.as_ptr() };
        RegisterClassW(&wc);
        // As big as fits: 1440x900, or a bit less on small screens.
        let mut wa: RECT = std::mem::zeroed();
        SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut wa as *mut _ as *mut _, 0);
        let (ww, wh) = (wa.right - wa.left, wa.bottom - wa.top);
        let mut r = RECT { left: 0, top: 0, right: 1440.min(ww - 40) & !7, bottom: 900.min(wh - 60) & !1 };
        AdjustWindowRectEx(&mut r, WS_OVERLAPPEDWINDOW, 0, 0);
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let hwnd = CreateWindowExW(0, class.as_ptr(), wide("Sienna OS").as_ptr(), WS_OVERLAPPEDWINDOW, wa.left + (ww - w) / 2, wa.top + (wh - h) / 2, w, h, null_mut(), null_mut(), inst, null_mut());
        HWND_.store(hwnd as isize, SeqCst);
        DragAcceptFiles(hwnd, 1);
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        std::thread::spawn(move || receive(from));
        let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), inst, 0);
        let mut m: MSG = std::mem::zeroed();
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            DispatchMessageW(&m);
        }
        UnhookWindowsHookEx(hook);
    }
}

pub fn ended_well() -> bool {
    ENDED.load(SeqCst) || ASKED_OFF.load(SeqCst)
}

fn hwnd() -> HWND {
    HWND_.load(SeqCst) as HWND
}

/// Once a second, notes frame rate and sound level in the file named by
/// SIENNA_LOG. For finding problems; off unless that's set.
struct Log {
    to: Option<std::fs::File>,
    at: std::time::Instant,
    frames: u32,
    bytes: usize,
    peak: i32,
}
impl Log {
    fn new() -> Self {
        let to = std::env::var("SIENNA_LOG").ok().and_then(|p| std::fs::OpenOptions::new().create(true).append(true).open(p).ok());
        Self { to, at: std::time::Instant::now(), frames: 0, bytes: 0, peak: 0 }
    }
    fn note(&mut self, t: &str) {
        if let Some(f) = &mut self.to {
            let _ = writeln!(f, "{t}");
        }
    }
    fn tick(&mut self) {
        if self.to.is_some() && self.at.elapsed().as_millis() >= 1000 {
            let t = format!("fps {} data {} KB sound {}", self.frames, self.bytes / 1000, self.peak);
            self.note(&t);
            (self.at, self.frames, self.bytes, self.peak) = (std::time::Instant::now(), 0, 0, 0);
        }
    }
}

fn receive(mut r: impl Read) {
    let mut log = Log::new();
    let mut sound = crate::audio::Player::default();
    let mut head = [0u8; 5];
    let mut d = vec![];
    let mut raw: Vec<u8> = vec![];
    while r.read_exact(&mut head).is_ok() {
        let n = u32::from_le_bytes(head[1..].try_into().unwrap()) as usize;
        if n > 64 << 20 {
            break;
        }
        d.resize(n, 0);
        if r.read_exact(&mut d).is_err() {
            break;
        }
        let u = |i: usize| u16::from_le_bytes([d[i], d[i + 1]]) as usize;
        log.tick();
        log.bytes += n;
        match head[0] {
            1 if n == 4 => {
                log.note(&format!("screen {}x{}", u(0), u(2)));
                let mut f = FRAME.lock().unwrap();
                (f.w, f.h) = (u(0) as i32, u(2) as i32);
                f.px = vec![0; u(0) * u(2)];
                f.live = true;
                f.dirty = Some(RECT { left: 0, top: 0, right: f.w, bottom: f.h });
                unsafe { PostMessageW(hwnd(), WM_FRAME, 1, 0) };
            }
            2 if n > 8 => {
                let (x, y, w, h) = (u(0), u(2), u(4), u(6));
                log.frames += 1;
                raw.resize(w * h * 4, 0);
                if !matches!(lz4_flex::block::decompress_into(&d[8..], &mut raw), Ok(k) if k == raw.len()) {
                    continue;
                }
                let mut f = FRAME.lock().unwrap();
                let (fw, fh) = (f.w as usize, f.h as usize);
                if x + w > fw || y + h > fh {
                    continue;
                }
                for row in 0..h {
                    let src = &raw[row * w * 4..][..w * 4];
                    let to = &mut f.px[(y + row) * fw + x..][..w];
                    unsafe { std::ptr::copy_nonoverlapping(src.as_ptr(), to.as_mut_ptr() as *mut u8, w * 4) };
                }
                let r = RECT { left: x as i32, top: y as i32, right: (x + w) as i32, bottom: (y + h) as i32 };
                let first = f.dirty.is_none();
                f.dirty = Some(f.dirty.map_or(r, |o| RECT { left: o.left.min(r.left), top: o.top.min(r.top), right: o.right.max(r.right), bottom: o.bottom.max(r.bottom) }));
                drop(f);
                if first {
                    unsafe { PostMessageW(hwnd(), WM_FRAME, 0, 0) };
                }
            }
            3 if n >= 8 => {
                FRAME.lock().unwrap().cursor = Some(d.clone());
                unsafe { PostMessageW(hwnd(), WM_CURSOR, 0, 0) };
            }
            4 if n == 8 => {
                let rate = u32::from_le_bytes(d[..4].try_into().unwrap());
                let ok = sound.open(rate, d[4], d[5], d[7] != 0);
                log.note(&format!("sound {rate} Hz, {} channels, {} bits, opened: {ok}", d[4], d[5]));
            }
            5 => {
                if log.to.is_some() {
                    log.peak = d.chunks_exact(2).map(|c| (i16::from_le_bytes([c[0], c[1]]) as i32).abs()).max().unwrap_or(0).max(log.peak);
                }
                sound.play(&d)
            }
            7 => {
                ENDED.store(true, SeqCst);
                break;
            }
            8 => crate::drop::answer(&d),
            _ => {}
        }
    }
    unsafe { PostMessageW(hwnd(), WM_BYE, 0, 0) };
}

/// Where the picture goes in the window: pixel for pixel when it fits,
/// otherwise scaled to fill it.
fn place(hw: HWND) -> (i32, i32, i32, i32) {
    let mut c: RECT = unsafe { std::mem::zeroed() };
    unsafe { GetClientRect(hw, &mut c) };
    let f = FRAME.lock().unwrap();
    if f.w == 0 || c.right == 0 || c.bottom == 0 {
        return (0, 0, c.right, c.bottom);
    }
    if (0..8).contains(&(c.right - f.w)) && (0..8).contains(&(c.bottom - f.h)) {
        return (0, 0, f.w, f.h);
    }
    let k = (c.right as f64 / f.w as f64).min(c.bottom as f64 / f.h as f64);
    let (w, h) = ((f.w as f64 * k) as i32, (f.h as f64 * k) as i32);
    ((c.right - w) / 2, (c.bottom - h) / 2, w, h)
}

unsafe fn paint(hw: HWND) {
    let (x, y, w, h) = place(hw);
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let dc = BeginPaint(hw, &mut ps);
    let mut c: RECT = std::mem::zeroed();
    GetClientRect(hw, &mut c);
    let f = FRAME.lock().unwrap();
    let black = GetStockObject(BLACK_BRUSH);
    if f.w > 0 {
        let bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER { biSize: 40, biWidth: f.w, biHeight: -f.h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB, biSizeImage: 0, biXPelsPerMeter: 0, biYPelsPerMeter: 0, biClrUsed: 0, biClrImportant: 0 },
            bmiColors: [RGBQUAD { rgbBlue: 0, rgbGreen: 0, rgbRed: 0, rgbReserved: 0 }],
        };
        if (w, h) == (f.w, f.h) {
            // Just the rows that changed.
            let (t, b) = ((ps.rcPaint.top - y).clamp(0, h), (ps.rcPaint.bottom - y).clamp(0, h));
            if b > t {
                let bi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biHeight: -(b - t), ..bi.bmiHeader }, ..bi };
                SetDIBitsToDevice(dc, x, y + t, w as u32, (b - t) as u32, 0, 0, 0, (b - t) as u32, f.px[(t * f.w) as usize..].as_ptr() as *const _, &bi, DIB_RGB_COLORS);
            }
        } else {
            SetStretchBltMode(dc, HALFTONE);
            StretchDIBits(dc, x, y, w, h, 0, 0, f.w, f.h, f.px.as_ptr() as *const _, &bi, DIB_RGB_COLORS, SRCCOPY);
        }
        for r in [RECT { left: 0, top: 0, right: x, bottom: c.bottom }, RECT { left: x + w, top: 0, right: c.right, bottom: c.bottom }, RECT { left: 0, top: 0, right: c.right, bottom: y }, RECT { left: 0, top: y + h, right: c.right, bottom: c.bottom }] {
            if r.right > r.left && r.bottom > r.top {
                FillRect(dc, &r, black);
            }
        }
    } else {
        FillRect(dc, &c, black);
        SetBkMode(dc, TRANSPARENT as _);
        SetTextColor(dc, 0x00b0b0b0);
        let mut t = wide("Starting Sienna…");
        let n = t.len() as i32 - 1;
        let font = CreateFontW(-22, 0, 0, 0, 400, 0, 0, 0, 0, 0, 0, 5, 0, wide("Segoe UI").as_ptr());
        let old = SelectObject(dc, font);
        DrawTextW(dc, t.as_mut_ptr(), n, &mut c, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        SelectObject(dc, old);
        DeleteObject(font);
    }
    EndPaint(hw, &ps);
}

/// A place in the window as a place on Sienna's screen.
fn there(hw: HWND, (mx, my): (i32, i32)) -> Option<(u16, u16)> {
    let (x, y, w, h) = place(hw);
    let f = FRAME.lock().unwrap();
    if f.w == 0 || w == 0 || h == 0 {
        return None;
    }
    let gx = ((mx - x) as i64 * f.w as i64 / w as i64).clamp(0, f.w as i64 - 1) as u16;
    let gy = ((my - y) as i64 * f.h as i64 / h as i64).clamp(0, f.h as i64 - 1) as u16;
    Some((gx, gy))
}

fn mouse_at(hw: HWND, l: LPARAM) {
    if let Some((x, y)) = there(hw, ((l & 0xffff) as i16 as i32, (l >> 16 & 0xffff) as i16 as i32)) {
        send(1, &[x.to_le_bytes(), y.to_le_bytes()].concat());
    }
}

/// Files from Windows were let go over the window.
unsafe fn dropped(hw: HWND, h: HDROP) {
    let mut p: POINT = std::mem::zeroed();
    DragQueryPoint(h, &mut p);
    let mut files = vec![];
    for i in 0..DragQueryFileW(h, u32::MAX, null_mut(), 0) {
        let mut b = vec![0u16; DragQueryFileW(h, i, null_mut(), 0) as usize + 1];
        let n = DragQueryFileW(h, i, b.as_mut_ptr(), b.len() as u32) as usize;
        files.push(std::path::PathBuf::from(<std::ffi::OsString as std::os::windows::ffi::OsStringExt>::from_wide(&b[..n])));
    }
    DragFinish(h);
    if let Some(at) = there(hw, (p.x, p.y)) {
        crate::drop::start(files, at, send, |r| {
            if let Err(e) = r {
                crate::win::message(&format!("Those files couldn't be brought into Sienna.\n\n{e}"), false);
            }
        });
    }
}

fn button(hw: HWND, l: LPARAM, b: u8, down: bool) {
    mouse_at(hw, l);
    send(2, &[b, down as u8]);
    let mut s = STATE.lock().unwrap();
    let was = s.buttons;
    if down { s.buttons |= 1 << b } else { s.buttons &= !(1 << b) }
    unsafe {
        // Keep following the mouse outside the window while dragging.
        if was == 0 && s.buttons != 0 {
            drop(s);
            SetCapture(hw);
        } else if s.buttons == 0 {
            drop(s);
            ReleaseCapture();
        }
    }
}

/// Sends a key by its place on the keyboard, so Sienna's own layout applies.
fn key(code: u16, down: bool) {
    let mut k = KEYS.lock().unwrap();
    let Some(k) = k.as_mut() else { return };
    if down != k.contains(&code) {
        if down { k.insert(code); } else { k.remove(&code); }
        send(3, &[code as u8, (code >> 8) as u8, down as u8]);
    }
}
fn release_all() {
    let all: Vec<u16> = KEYS.lock().unwrap().iter().flatten().copied().collect();
    for c in all {
        key(c, false);
    }
    let b = std::mem::take(&mut STATE.lock().unwrap().buttons);
    for i in 0..3 {
        if b & 1 << i != 0 {
            send(2, &[i, 0]);
        }
    }
}

/// Catches the Windows key while Sienna is in front, so it opens Launchpad
/// there instead of the Start menu here.
unsafe extern "system" fn hook(n: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if n == HC_ACTION as i32 && GetForegroundWindow() == hwnd() {
        let k = &*(l as *const KBDLLHOOKSTRUCT);
        if matches!(k.vkCode as u16, VK_LWIN | VK_RWIN) {
            let code = if k.vkCode as u16 == VK_LWIN { 0xdb } else { 0xdc };
            key(code, matches!(w as u32, WM_KEYDOWN | WM_SYSKEYDOWN));
            return 1;
        }
    }
    CallNextHookEx(null_mut(), n, w, l)
}

unsafe fn fullscreen(hw: HWND) {
    let on = !FULL.load(SeqCst);
    let mut s = STATE.lock().unwrap();
    let mut r: RECT = std::mem::zeroed();
    if on {
        GetWindowRect(hw, &mut r);
        s.old = [r.left, r.top, r.right - r.left, r.bottom - r.top];
    }
    let old = s.old;
    drop(s);
    FULL.store(on, SeqCst);
    if on {
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(MonitorFromWindow(hw, MONITOR_DEFAULTTONEAREST), &mut mi);
        let m = mi.rcMonitor;
        SetWindowLongPtrW(hw, GWL_STYLE, (WS_POPUP | WS_VISIBLE) as isize);
        SetWindowPos(hw, null_mut(), m.left, m.top, m.right - m.left, m.bottom - m.top, SWP_FRAMECHANGED | SWP_NOZORDER);
    } else {
        SetWindowLongPtrW(hw, GWL_STYLE, (WS_OVERLAPPEDWINDOW | WS_VISIBLE) as isize);
        SetWindowPos(hw, null_mut(), old[0], old[1], old[2], old[3], SWP_FRAMECHANGED | SWP_NOZORDER);
    }
}

/// Turns the pointer picture from Sienna into a Windows cursor.
unsafe fn make_cursor(d: &[u8]) -> HCURSOR {
    let u = |i: usize| u16::from_le_bytes([d[i], d[i + 1]]) as i32;
    let (w, h, hx, hy) = (u(0), u(2), u(4), u(6));
    if w == 0 || h == 0 || d.len() < 8 + (w * h * 4) as usize {
        return null_mut();
    }
    let mut bi: BITMAPV5HEADER = std::mem::zeroed();
    bi.bV5Size = std::mem::size_of::<BITMAPV5HEADER>() as u32;
    (bi.bV5Width, bi.bV5Height, bi.bV5Planes, bi.bV5BitCount, bi.bV5Compression) = (w, -h, 1, 32, BI_BITFIELDS);
    (bi.bV5RedMask, bi.bV5GreenMask, bi.bV5BlueMask, bi.bV5AlphaMask) = (0xff0000, 0xff00, 0xff, 0xff000000);
    let mut bits: *mut core::ffi::c_void = null_mut();
    let dc = GetDC(null_mut());
    let color = CreateDIBSection(dc, &bi as *const _ as *const BITMAPINFO, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    ReleaseDC(null_mut(), dc);
    if color.is_null() {
        return null_mut();
    }
    let out = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);
    for (o, i) in out.chunks_exact_mut(4).zip(d[8..].chunks_exact(4)) {
        o.copy_from_slice(&[i[2], i[1], i[0], i[3]]);
    }
    let mask = CreateBitmap(w, h, 1, 1, null_mut());
    let ii = ICONINFO { fIcon: 0, xHotspot: hx as u32, yHotspot: hy as u32, hbmMask: mask, hbmColor: color };
    let c = CreateIconIndirect(&ii);
    DeleteObject(color);
    DeleteObject(mask);
    c
}

unsafe extern "system" fn proc(hw: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match m {
        WM_PAINT => paint(hw),
        WM_ERASEBKGND => return 1,
        WM_FRAME => {
            let d = FRAME.lock().unwrap().dirty.take();
            if let Some(d) = d {
                let (x, y, pw, _) = place(hw);
                let same = FRAME.lock().unwrap().w == pw;
                if w == 1 || !same {
                    InvalidateRect(hw, null_mut(), 0);
                } else {
                    InvalidateRect(hw, &RECT { left: d.left + x, top: d.top + y, right: d.right + x, bottom: d.bottom + y }, 0);
                }
                UpdateWindow(hw);
            }
        }
        WM_CURSOR => {
            let d = FRAME.lock().unwrap().cursor.take();
            if let Some(d) = d {
                let c = make_cursor(&d);
                let old = std::mem::replace(&mut STATE.lock().unwrap().cursor, if c.is_null() { -1 } else { c as isize });
                let mut p: POINT = std::mem::zeroed();
                GetCursorPos(&mut p);
                if WindowFromPoint(p) == hw {
                    SetCursor(c);
                }
                if old > 0 {
                    DestroyCursor(old as HCURSOR);
                }
            }
        }
        WM_BYE => {
            DestroyWindow(hw);
        }
        WM_SETCURSOR if l as u32 & 0xffff == HTCLIENT => {
            let c = STATE.lock().unwrap().cursor;
            SetCursor(match c {
                0 => LoadCursorW(null_mut(), IDC_ARROW),
                -1 => null_mut(),
                c => c as HCURSOR,
            });
            return 1;
        }
        WM_MOUSEMOVE => mouse_at(hw, l),
        WM_LBUTTONDOWN | WM_LBUTTONUP => button(hw, l, 0, m == WM_LBUTTONDOWN),
        WM_MBUTTONDOWN | WM_MBUTTONUP => button(hw, l, 1, m == WM_MBUTTONDOWN),
        WM_RBUTTONDOWN | WM_RBUTTONUP => button(hw, l, 2, m == WM_RBUTTONDOWN),
        WM_XBUTTONDOWN | WM_XBUTTONUP => {
            button(hw, l, if w >> 16 & 1 != 0 { 5 } else { 6 }, m == WM_XBUTTONDOWN);
            return 1;
        }
        WM_MOUSEWHEEL => {
            let n = (w >> 16) as i16 as i32;
            let b = if n > 0 { 3 } else { 4 };
            for _ in 0..(n.abs() + 60) / 120 {
                send(2, &[b, 1]);
                send(2, &[b, 0]);
            }
        }
        WM_KEYDOWN | WM_SYSKEYDOWN | WM_KEYUP | WM_SYSKEYUP => {
            let down = matches!(m, WM_KEYDOWN | WM_SYSKEYDOWN);
            let (sc, ext) = ((l >> 16 & 0xff) as u16, l >> 24 & 1 != 0);
            if w as u16 == VK_CONTROL && !ext {
                // AltGr arrives as Ctrl and then Alt; only the second is real.
                let mut nx: MSG = std::mem::zeroed();
                if PeekMessageW(&mut nx, hw, WM_KEYFIRST, WM_KEYLAST, PM_NOREMOVE) != 0 && nx.wParam as u16 == VK_MENU && nx.lParam >> 24 & 1 != 0 && nx.time == GetMessageTime() as u32 {
                    return 0;
                }
            }
            if down && w as u16 == b'F' as u16 && GetKeyState(VK_CONTROL as i32) < 0 && GetKeyState(VK_MENU as i32) < 0 {
                release_all();
                fullscreen(hw);
                return 0;
            }
            // Pause and Num Lock share a code; Windows tells them apart.
            let code = if w as u16 == VK_PAUSE { 0xc6 } else if w as u16 == VK_NUMLOCK { 0x45 } else { sc | if ext { 0x80 } else { 0 } };
            if sc != 0 {
                key(code, down);
            }
        }
        WM_SYSCHAR | WM_CHAR | WM_SYSCOMMAND if m != WM_SYSCOMMAND || w & 0xfff0 == SC_KEYMENU as usize => {}
        WM_KILLFOCUS => release_all(),
        WM_DROPFILES => dropped(hw, w as HDROP),
        WM_SIZE => {
            InvalidateRect(hw, null_mut(), 0);
            if w as u32 != SIZE_MINIMIZED {
                SetTimer(hw, RESIZE_TIMER, 220, None);
            }
        }
        WM_TIMER if w == RESIZE_TIMER => {
            let mut c: RECT = std::mem::zeroed();
            GetClientRect(hw, &mut c);
            let live = FRAME.lock().unwrap().live;
            // Ask Sienna to change its screen to match the window.
            let want = (c.right.max(1024) & !7, c.bottom.max(700) & !1);
            let mut s = STATE.lock().unwrap();
            if live {
                KillTimer(hw, RESIZE_TIMER);
                if s.sized != want {
                    s.sized = want;
                    drop(s);
                    send(4, &[(want.0 as u16).to_le_bytes(), (want.1 as u16).to_le_bytes()].concat());
                }
            }
        }
        WM_GETMINMAXINFO => {
            let i = &mut *(l as *mut MINMAXINFO);
            i.ptMinTrackSize = POINT { x: 660, y: 460 };
        }
        WM_CLOSE => {
            if ASKED_OFF.swap(true, SeqCst) {
                // Closed twice: stop at once.
                send(6, &[]);
                std::thread::sleep(std::time::Duration::from_millis(300));
                DestroyWindow(hw);
            } else {
                send(5, &[]);
                SetWindowTextW(hw, wide("Sienna OS is shutting down… (close again to stop it at once)").as_ptr());
            }
        }
        WM_DESTROY => PostQuitMessage(0),
        _ => return DefWindowProcW(hw, m, w, l),
    }
    0
}
