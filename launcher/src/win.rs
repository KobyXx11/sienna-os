//! The few Windows functions the launcher needs.

use std::net::Ipv4Addr;
use windows_sys::Win32::NetworkManagement::IpHelper::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// A name that only one program at a time can have. Dropping it gives it up,
/// and so does ending in any way.
pub struct Claim(windows_sys::Win32::Foundation::HANDLE);
impl Claim {
    /// Waits up to this long for whoever has it now.
    pub fn on(name: &str, ms: u32) -> Option<Self> {
        use windows_sys::Win32::{Foundation::*, System::Threading::*};
        unsafe {
            let h = CreateMutexW(std::ptr::null(), 0, wide(name).as_ptr());
            if h.is_null() {
                return None;
            }
            if matches!(WaitForSingleObject(h, ms), WAIT_OBJECT_0 | WAIT_ABANDONED) {
                return Some(Self(h));
            }
            CloseHandle(h);
            None
        }
    }
}
impl Drop for Claim {
    fn drop(&mut self) {
        use windows_sys::Win32::{Foundation::CloseHandle, System::Threading::ReleaseMutex};
        unsafe {
            ReleaseMutex(self.0);
            CloseHandle(self.0);
        }
    }
}

/// A question with Yes and No.
pub fn ask(text: &str) -> bool {
    unsafe { MessageBoxW(std::ptr::null_mut(), wide(text).as_ptr(), wide("Sienna OS").as_ptr(), MB_YESNO | MB_ICONQUESTION) == IDYES }
}

pub fn message(text: &str, error: bool) {
    let icon = if error { MB_ICONERROR } else { MB_ICONINFORMATION };
    unsafe { MessageBoxW(std::ptr::null_mut(), wide(text).as_ptr(), wide("Sienna OS").as_ptr(), icon | MB_SETFOREGROUND) };
}

/// The DNS servers this PC uses, with public ones as a fallback.
pub fn dns_servers() -> Vec<Ipv4Addr> {
    let mut out: Vec<Ipv4Addr> = vec![];
    unsafe {
        let mut n = 16_384u32;
        let mut buf = vec![0u64; n as usize / 8];
        if GetNetworkParams(buf.as_mut_ptr() as *mut FIXED_INFO_W2KSP1, &mut n) == 0 {
            let info = &*(buf.as_ptr() as *const FIXED_INFO_W2KSP1);
            let mut p: *const IP_ADDR_STRING = &info.DnsServerList;
            while !p.is_null() {
                let s = (*p).IpAddress.String;
                let b: Vec<u8> = s.iter().take_while(|c| **c != 0).map(|c| *c as u8).collect();
                if let Some(a) = std::str::from_utf8(&b).ok().and_then(|s| s.parse::<Ipv4Addr>().ok()) {
                    if !a.is_unspecified() && !out.contains(&a) {
                        out.push(a);
                    }
                }
                p = (*p).Next;
            }
        }
    }
    out.truncate(2);
    for a in [Ipv4Addr::new(1, 1, 1, 1), Ipv4Addr::new(8, 8, 8, 8)] {
        if !out.contains(&a) {
            out.push(a);
        }
    }
    out
}

/// Sends a real ping, and says whether an answer came back.
pub fn ping(to: Ipv4Addr, data: &[u8]) -> bool {
    unsafe {
        let h = IcmpCreateFile();
        if h as isize == -1 || h.is_null() {
            return false;
        }
        let d = &data[..data.len().min(1400)];
        let mut reply = vec![0u64; (std::mem::size_of::<ICMP_ECHO_REPLY>() + d.len() + 64) / 8 + 1];
        let n = IcmpSendEcho(h, u32::from_ne_bytes(to.octets()), d.as_ptr() as *const _, d.len() as u16, std::ptr::null(), reply.as_mut_ptr() as *mut _, (reply.len() * 8) as u32, 3000);
        let ok = n > 0 && (*(reply.as_ptr() as *const ICMP_ECHO_REPLY)).Status == 0;
        IcmpCloseHandle(h);
        ok
    }
}
