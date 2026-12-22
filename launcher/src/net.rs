//! A small router that gives the virtual machine internet access.
//!
//! QEMU sends the VM's network packets here over standard input, and gets
//! replies on standard output. Connections are then made with ordinary Windows
//! sockets. This avoids WSL's own network path, which is very slow on PCs
//! whose Wi-Fi adapter merges packets.
//!
//! The VM can reach the internet and the local network, but not programs
//! listening on this PC itself.

use smoltcp::iface::{Config, Interface, SocketHandle, SocketSet};
use smoltcp::phy::{Device, DeviceCapabilities, Medium, RxToken, TxToken};
use smoltcp::socket::tcp;
use smoltcp::time::Instant as SmolInstant;
use smoltcp::wire::{EthernetAddress, EthernetFrame, EthernetProtocol, HardwareAddress, IpAddress, IpCidr, IpEndpoint, IpListenEndpoint, IpProtocol, Ipv4Address, Ipv4Packet, TcpPacket, UdpPacket};
use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, SocketAddrV4, TcpStream, UdpSocket};
use std::sync::mpsc::{channel, sync_channel, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const GATEWAY: Ipv4Addr = Ipv4Addr::new(10, 0, 2, 2);
const DNS: Ipv4Addr = Ipv4Addr::new(10, 0, 2, 3);
const GUEST: Ipv4Addr = Ipv4Addr::new(10, 0, 2, 15);
const MAC: [u8; 6] = [0x52, 0x55, 0x0a, 0x00, 0x02, 0x02];
const MTU: usize = 1500;
const BUF: usize = 512 * 1024;

type Flow = (SocketAddrV4, SocketAddrV4);

enum Ev {
    Frame(Vec<u8>),
    Up(Flow, TcpStream),
    Refused(Flow),
    Data(Flow, Vec<u8>),
    Closed(Flow),
    Drained,
    Udp { from: SocketAddrV4, to_port: u16, data: Vec<u8> },
    Pong { from: Ipv4Addr, id: u16, seq: u16, data: Vec<u8> },
    End,
}

/// Counts bytes on their way, so a fast sender waits for a slow receiver.
#[derive(Default)]
struct Meter(Mutex<(usize, bool)>, Condvar);
impl Meter {
    fn add(&self, n: usize) {
        self.0.lock().unwrap().0 += n;
    }
    fn done(&self, n: usize) {
        let mut g = self.0.lock().unwrap();
        g.0 = g.0.saturating_sub(n);
        self.1.notify_all();
    }
    fn stop(&self) {
        self.0.lock().unwrap().1 = true;
        self.1.notify_all();
    }
    /// Waits until there's room. False when the connection is over.
    fn wait(&self) -> bool {
        let mut g = self.0.lock().unwrap();
        while g.0 > BUF && !g.1 {
            g = self.1.wait(g).unwrap();
        }
        !g.1
    }
    fn level(&self) -> usize {
        self.0.lock().unwrap().0
    }
}

struct Conn {
    handle: SocketHandle,
    host: TcpStream,
    to_host: Option<Sender<Vec<u8>>>,
    out: Arc<Meter>,
    inn: Arc<Meter>,
    pending: VecDeque<Vec<u8>>,
    host_closed: bool,
}

struct Wire {
    rx: VecDeque<Vec<u8>>,
    tx: SyncSender<Vec<u8>>,
}
struct Rx(Vec<u8>);
struct Tx<'a>(&'a SyncSender<Vec<u8>>);
impl RxToken for Rx {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, f: F) -> R {
        f(&self.0)
    }
}
impl TxToken for Tx<'_> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, len: usize, f: F) -> R {
        let mut b = vec![0; len];
        let r = f(&mut b);
        let _ = self.0.send(b);
        r
    }
}
impl Device for Wire {
    type RxToken<'a> = Rx;
    type TxToken<'a> = Tx<'a>;
    fn receive(&mut self, _: SmolInstant) -> Option<(Rx, Tx<'_>)> {
        self.rx.pop_front().map(|b| (Rx(b), Tx(&self.tx)))
    }
    fn transmit(&mut self, _: SmolInstant) -> Option<Tx<'_>> {
        Some(Tx(&self.tx))
    }
    fn capabilities(&self) -> DeviceCapabilities {
        let mut c = DeviceCapabilities::default();
        c.medium = Medium::Ethernet;
        c.max_transmission_unit = MTU + 14;
        c
    }
}

/// Runs until the VM goes away.
pub fn run(input: impl Read + Send + 'static, output: impl Write + Send + 'static) {
    let (ev, events) = channel::<Ev>();
    let (tx, frames) = sync_channel::<Vec<u8>>(1024);
    let e = ev.clone();
    std::thread::spawn(move || read_frames(input, e));
    std::thread::spawn(move || write_frames(output, frames));
    Router::new(ev, tx).run(events);
}

fn read_frames(mut r: impl Read, ev: Sender<Ev>) {
    let mut buf = vec![0u8; 256 * 1024];
    let mut have = 0;
    loop {
        match r.read(&mut buf[have..]) {
            Ok(n) if n > 0 => have += n,
            _ => break,
        }
        let mut at = 0;
        while have - at >= 4 {
            let n = u32::from_be_bytes(buf[at..at + 4].try_into().unwrap()) as usize;
            if n > 65_600 {
                let _ = ev.send(Ev::End);
                return;
            }
            if have - at - 4 < n {
                break;
            }
            if ev.send(Ev::Frame(buf[at + 4..at + 4 + n].to_vec())).is_err() {
                return;
            }
            at += 4 + n;
        }
        buf.copy_within(at..have, 0);
        have -= at;
    }
    let _ = ev.send(Ev::End);
}

fn write_frames(mut w: impl Write, frames: Receiver<Vec<u8>>) {
    let mut out = Vec::with_capacity(128 * 1024);
    while let Ok(f) = frames.recv() {
        out.clear();
        let mut next = Some(f);
        // Send whatever is waiting in one go; it's much faster.
        while let Some(f) = next {
            out.extend_from_slice(&(f.len() as u32).to_be_bytes());
            out.extend_from_slice(&f);
            next = if out.len() < 96 * 1024 { frames.try_recv().ok() } else { None };
        }
        if w.write_all(&out).and_then(|_| w.flush()).is_err() {
            return;
        }
    }
}

struct Router {
    ev: Sender<Ev>,
    wire: Wire,
    iface: Interface,
    sockets: SocketSet<'static>,
    conns: HashMap<Flow, Conn>,
    /// Connection requests held back until the real connection is made.
    dialing: HashMap<Flow, Vec<u8>>,
    closing: Vec<SocketHandle>,
    udp: HashMap<u16, (Arc<UdpSocket>, Instant)>,
    dns: Vec<Ipv4Addr>,
    guest_mac: [u8; 6],
    start: Instant,
}

fn v4(a: Ipv4Address) -> Ipv4Addr {
    a
}

impl Router {
    fn new(ev: Sender<Ev>, tx: SyncSender<Vec<u8>>) -> Self {
        let mut wire = Wire { rx: VecDeque::new(), tx };
        let cfg = Config::new(HardwareAddress::Ethernet(EthernetAddress(MAC)));
        let mut iface = Interface::new(cfg, &mut wire, SmolInstant::ZERO);
        iface.update_ip_addrs(|a| {
            a.push(IpCidr::new(IpAddress::Ipv4(GATEWAY), 24)).unwrap();
            a.push(IpCidr::new(IpAddress::Ipv4(DNS), 24)).unwrap();
        });
        // Answer for every address: this router stands in for the internet.
        iface.set_any_ip(true);
        iface.routes_mut().add_default_ipv4_route(GATEWAY).unwrap();
        let dns = crate::win::dns_servers();
        Self { ev, wire, iface, sockets: SocketSet::new(vec![]), conns: HashMap::new(), dialing: HashMap::new(), closing: vec![], udp: HashMap::new(), dns, guest_mac: [0xff; 6], start: Instant::now() }
    }

    fn now(&self) -> SmolInstant {
        SmolInstant::from_micros(self.start.elapsed().as_micros() as i64)
    }

    fn run(mut self, events: Receiver<Ev>) {
        let mut swept = Instant::now();
        loop {
            let now = self.now();
            let wait = self.iface.poll_delay(now, &self.sockets).map(Duration::from).unwrap_or(Duration::from_millis(500)).min(Duration::from_millis(500));
            let mut next = match events.recv_timeout(wait) {
                Ok(e) => Some(e),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            };
            let mut n = 0;
            while let Some(e) = next {
                if matches!(e, Ev::End) {
                    return;
                }
                self.handle(e);
                n += 1;
                next = if n < 256 { events.try_recv().ok() } else { None };
            }
            let now = self.now();
            while self.iface.poll(now, &mut self.wire, &mut self.sockets) == smoltcp::iface::PollResult::SocketStateChanged {
                self.pump();
                if self.wire.rx.is_empty() {
                    break;
                }
            }
            self.pump();
            self.iface.poll(now, &mut self.wire, &mut self.sockets);
            if swept.elapsed() > Duration::from_secs(10) {
                swept = Instant::now();
                self.udp.retain(|_, u| u.1.elapsed() < Duration::from_secs(120));
            }
        }
    }

    fn handle(&mut self, e: Ev) {
        match e {
            Ev::Frame(f) => self.frame(f),
            Ev::Up(flow, host) => {
                let Some(syn) = self.dialing.remove(&flow) else { return };
                let mut s = tcp::Socket::new(tcp::SocketBuffer::new(vec![0; BUF]), tcp::SocketBuffer::new(vec![0; BUF]));
                s.set_nagle_enabled(false);
                s.set_ack_delay(None);
                s.set_keep_alive(Some(smoltcp::time::Duration::from_secs(60)));
                s.set_timeout(Some(smoltcp::time::Duration::from_secs(300)));
                let at = IpListenEndpoint { addr: Some(IpAddress::Ipv4(*flow.1.ip())), port: flow.1.port() };
                if s.listen(at).is_err() {
                    return;
                }
                let handle = self.sockets.add(s);
                let _ = host.set_nodelay(true);
                let (out, inn) = (Arc::new(Meter::default()), Arc::new(Meter::default()));
                let (tx, rx) = channel::<Vec<u8>>();
                if let (Ok(r), Ok(w)) = (host.try_clone(), host.try_clone()) {
                    self.spawn_reader(flow, r, inn.clone());
                    self.spawn_writer(w, rx, out.clone());
                }
                self.conns.insert(flow, Conn { handle, host, to_host: Some(tx), out, inn, pending: VecDeque::new(), host_closed: false });
                self.wire.rx.push_back(syn);
            }
            Ev::Refused(flow) => {
                // With nobody listening, the request is answered with "refused".
                if let Some(syn) = self.dialing.remove(&flow) {
                    self.wire.rx.push_back(syn);
                }
            }
            Ev::Data(flow, d) => {
                if let Some(c) = self.conns.get_mut(&flow) {
                    c.pending.push_back(d);
                }
            }
            Ev::Closed(flow) => {
                if let Some(c) = self.conns.get_mut(&flow) {
                    c.host_closed = true;
                }
            }
            Ev::Drained | Ev::End => {}
            Ev::Udp { from, to_port, data } => self.send_udp(from, to_port, &data),
            Ev::Pong { from, id, seq, data } => self.send_pong(from, id, seq, &data),
        }
    }

    fn spawn_reader(&self, flow: Flow, mut r: TcpStream, m: Arc<Meter>) {
        let ev = self.ev.clone();
        std::thread::Builder::new().stack_size(128 * 1024).spawn(move || {
            let mut b = vec![0u8; 64 * 1024];
            while m.wait() {
                match r.read(&mut b) {
                    Ok(n) if n > 0 => {
                        m.add(n);
                        if ev.send(Ev::Data(flow, b[..n].to_vec())).is_err() {
                            return;
                        }
                    }
                    _ => break,
                }
            }
            let _ = ev.send(Ev::Closed(flow));
        }).ok();
    }
    fn spawn_writer(&self, mut w: TcpStream, rx: Receiver<Vec<u8>>, m: Arc<Meter>) {
        let ev = self.ev.clone();
        std::thread::Builder::new().stack_size(128 * 1024).spawn(move || {
            while let Ok(d) = rx.recv() {
                let ok = w.write_all(&d).is_ok();
                let was = m.level();
                m.done(d.len());
                if was > BUF / 2 {
                    let _ = ev.send(Ev::Drained);
                }
                if !ok {
                    return;
                }
            }
            let _ = w.shutdown(Shutdown::Write);
        }).ok();
    }

    /// Moves data between the VM's connections and the real ones.
    fn pump(&mut self) {
        let mut dead = vec![];
        for (flow, c) in &mut self.conns {
            let s = self.sockets.get_mut::<tcp::Socket>(c.handle);
            while s.can_recv() && c.out.level() < BUF {
                let Ok(d) = s.recv(|b| {
                    let n = b.len().min(64 * 1024);
                    (n, b[..n].to_vec())
                }) else { break };
                if d.is_empty() {
                    break;
                }
                c.out.add(d.len());
                if c.to_host.as_ref().is_none_or(|t| t.send(d).is_err()) {
                    s.abort();
                }
            }
            // The VM finished sending: pass that on once everything is out.
            if !s.may_recv() && !s.can_recv() && !matches!(s.state(), tcp::State::Listen | tcp::State::SynReceived) {
                c.to_host = None;
            }
            while s.can_send() {
                let Some(d) = c.pending.front_mut() else { break };
                match s.send_slice(d) {
                    Ok(n) if n > 0 => {
                        c.inn.done(n);
                        if n == d.len() {
                            c.pending.pop_front();
                        } else {
                            d.drain(..n);
                        }
                    }
                    _ => break,
                }
            }
            if c.host_closed && c.pending.is_empty() && s.may_send() {
                s.close();
            }
            if matches!(s.state(), tcp::State::Closed | tcp::State::TimeWait) {
                dead.push(*flow);
            }
        }
        for f in dead {
            if let Some(c) = self.conns.remove(&f) {
                c.inn.stop();
                let _ = c.host.shutdown(Shutdown::Both);
                self.closing.push(c.handle);
            }
        }
        // Closed sockets stay until their last packet has gone out.
        let sockets = &mut self.sockets;
        self.closing.retain(|h| {
            let gone = matches!(sockets.get::<tcp::Socket>(*h).state(), tcp::State::Closed);
            if gone {
                sockets.remove(*h);
            }
            !gone
        });
    }

    fn frame(&mut self, f: Vec<u8>) {
        let Ok(eth) = EthernetFrame::new_checked(&f[..]) else { return };
        self.guest_mac = eth.src_addr().0;
        if eth.ethertype() == EthernetProtocol::Ipv4 {
            let Ok(ip) = Ipv4Packet::new_checked(eth.payload()) else { return };
            let (src, dst) = (v4(ip.src_addr()), v4(ip.dst_addr()));
            match ip.next_header() {
                IpProtocol::Udp => {
                    if let Ok(u) = UdpPacket::new_checked(ip.payload()) {
                        self.udp_out(src, dst, u.src_port(), u.dst_port(), u.payload());
                    }
                    return;
                }
                IpProtocol::Icmp => {
                    let p = ip.payload();
                    if p.len() >= 8 && p[0] == 8 {
                        let (id, seq) = (u16::from_be_bytes([p[4], p[5]]), u16::from_be_bytes([p[6], p[7]]));
                        self.ping(dst, id, seq, p[8..].to_vec());
                    }
                    return;
                }
                IpProtocol::Tcp => {
                    if let Ok(t) = TcpPacket::new_checked(ip.payload()) {
                        let flow = (SocketAddrV4::new(src, t.src_port()), SocketAddrV4::new(dst, t.dst_port()));
                        if t.syn() && !t.ack() && !self.conns.contains_key(&flow) {
                            if self.dialing.contains_key(&flow) {
                                return;
                            }
                            // This PC's own services stay out of reach.
                            if dst.octets()[..3] == [10, 0, 2] || dst.is_loopback() || dst.is_unspecified() || dst.is_broadcast() || dst.is_multicast() {
                                self.wire.rx.push_back(f);
                                return;
                            }
                            self.dialing.insert(flow, f);
                            let ev = self.ev.clone();
                            std::thread::Builder::new().stack_size(128 * 1024).spawn(move || {
                                let r = TcpStream::connect_timeout(&SocketAddr::V4(flow.1), Duration::from_secs(20));
                                let _ = ev.send(match r {
                                    Ok(s) => Ev::Up(flow, s),
                                    Err(_) => Ev::Refused(flow),
                                });
                            }).ok();
                            return;
                        }
                    }
                }
                _ => return,
            }
        }
        self.wire.rx.push_back(f);
    }

    // ------------------------------------------------------------- UDP

    fn udp_out(&mut self, src: Ipv4Addr, dst: Ipv4Addr, sp: u16, dp: u16, data: &[u8]) {
        if dp == 67 {
            return self.dhcp(data);
        }
        if dst == DNS && dp == 53 {
            return self.dns_query(src, sp, data.to_vec());
        }
        if dst.octets()[..3] == [10, 0, 2] || dst.is_broadcast() || dst.is_multicast() || dst.is_loopback() {
            return;
        }
        let ev = self.ev.clone();
        let e = self.udp.entry(sp);
        let (sock, seen) = match e {
            std::collections::hash_map::Entry::Occupied(o) => o.into_mut(),
            std::collections::hash_map::Entry::Vacant(v) => {
                let Ok(s) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)) else { return };
                let _ = s.set_read_timeout(Some(Duration::from_secs(130)));
                let s = Arc::new(s);
                let weak = Arc::downgrade(&s);
                std::thread::Builder::new().stack_size(128 * 1024).spawn(move || {
                    let mut b = vec![0u8; 65_536];
                    while let Some(s) = weak.upgrade() {
                        match s.recv_from(&mut b) {
                            Ok((n, SocketAddr::V4(from))) => {
                                if ev.send(Ev::Udp { from, to_port: sp, data: b[..n].to_vec() }).is_err() {
                                    return;
                                }
                            }
                            // Windows reports "port unreachable" as an error here; carry on.
                            Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => {}
                            Err(_) => return,
                            _ => {}
                        }
                    }
                }).ok();
                v.insert((s, Instant::now()))
            }
        };
        *seen = Instant::now();
        let _ = sock.send_to(data, (dst, dp));
    }

    fn dns_query(&self, _src: Ipv4Addr, sp: u16, q: Vec<u8>) {
        let (ev, servers) = (self.ev.clone(), self.dns.clone());
        std::thread::Builder::new().stack_size(128 * 1024).spawn(move || {
            let Ok(s) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)) else { return };
            let mut b = vec![0u8; 65_536];
            for (i, d) in servers.iter().chain(servers.iter()).enumerate() {
                let _ = s.set_read_timeout(Some(Duration::from_millis(if i < servers.len() { 900 } else { 2500 })));
                if s.send_to(&q, (*d, 53)).is_err() {
                    continue;
                }
                while let Ok((n, _)) = s.recv_from(&mut b) {
                    if n >= 12 && q.len() >= 2 && b[..2] == q[..2] {
                        let _ = ev.send(Ev::Udp { from: SocketAddrV4::new(DNS, 53), to_port: sp, data: b[..n].to_vec() });
                        return;
                    }
                }
            }
        }).ok();
    }

    fn ping(&self, dst: Ipv4Addr, id: u16, seq: u16, data: Vec<u8>) {
        let ev = self.ev.clone();
        if dst == GATEWAY || dst == DNS {
            let _ = ev.send(Ev::Pong { from: dst, id, seq, data });
            return;
        }
        std::thread::Builder::new().stack_size(128 * 1024).spawn(move || {
            if crate::win::ping(dst, &data) {
                let _ = ev.send(Ev::Pong { from: dst, id, seq, data });
            }
        }).ok();
    }

    /// Wraps a payload in IPv4 and Ethernet headers and sends it to the VM,
    /// in several pieces when it's too big for one packet.
    fn send_ip(&self, from: Ipv4Addr, proto: u8, body: &[u8]) {
        static ID: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(1);
        let id = ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let max = (MTU - 20) & !7;
        let mut off = 0;
        while off == 0 || off < body.len() {
            let n = (body.len() - off).min(max);
            let more = off + n < body.len();
            let mut p = Vec::with_capacity(34 + n);
            p.extend_from_slice(&self.guest_mac);
            p.extend_from_slice(&MAC);
            p.extend_from_slice(&[8, 0]);
            let mut h = [0u8; 20];
            h[0] = 0x45;
            h[2..4].copy_from_slice(&((20 + n) as u16).to_be_bytes());
            h[4..6].copy_from_slice(&id.to_be_bytes());
            h[6..8].copy_from_slice(&(((off / 8) as u16) | if more { 0x2000 } else { 0 }).to_be_bytes());
            h[8] = 64;
            h[9] = proto;
            h[12..16].copy_from_slice(&from.octets());
            h[16..20].copy_from_slice(&GUEST.octets());
            let c = checksum(&h, 0);
            h[10..12].copy_from_slice(&c.to_be_bytes());
            p.extend_from_slice(&h);
            p.extend_from_slice(&body[off..off + n]);
            let _ = self.wire.tx.send(p);
            off += n;
            if n == 0 {
                break;
            }
        }
    }
    fn send_udp(&self, from: SocketAddrV4, port: u16, data: &[u8]) {
        let len = (8 + data.len()) as u16;
        let mut u = Vec::with_capacity(len as usize);
        u.extend_from_slice(&from.port().to_be_bytes());
        u.extend_from_slice(&port.to_be_bytes());
        u.extend_from_slice(&len.to_be_bytes());
        u.extend_from_slice(&[0, 0]);
        u.extend_from_slice(data);
        let mut pseudo = vec![];
        pseudo.extend_from_slice(&from.ip().octets());
        pseudo.extend_from_slice(&GUEST.octets());
        pseudo.extend_from_slice(&[0, 17]);
        pseudo.extend_from_slice(&len.to_be_bytes());
        let c = checksum(&u, sum(&pseudo));
        u[6..8].copy_from_slice(&(if c == 0 { 0xffff } else { c }).to_be_bytes());
        self.send_ip(*from.ip(), 17, &u);
    }
    fn send_pong(&self, from: Ipv4Addr, id: u16, seq: u16, data: &[u8]) {
        let mut p = vec![0, 0, 0, 0];
        p.extend_from_slice(&id.to_be_bytes());
        p.extend_from_slice(&seq.to_be_bytes());
        p.extend_from_slice(data);
        let c = checksum(&p, 0);
        p[2..4].copy_from_slice(&c.to_be_bytes());
        self.send_ip(from, 1, &p);
    }

    fn dhcp(&self, q: &[u8]) {
        if let Some(r) = dhcp_reply(q) {
            self.send_udp(SocketAddrV4::new(GATEWAY, 67), 68, &r);
        }
    }
}

/// Answers a request for a network address. The VM always gets the same one.
fn dhcp_reply(q: &[u8]) -> Option<Vec<u8>> {
    if q.len() < 240 || q[0] != 1 || q[236..240] != [99, 130, 83, 99] {
        return None;
    }
    let mut kind = 0;
    let mut i = 240;
    while i + 1 < q.len() && q[i] != 255 {
        if q[i] == 0 {
            i += 1;
            continue;
        }
        let n = q[i + 1] as usize;
        if q[i] == 53 && n == 1 && i + 2 < q.len() {
            kind = q[i + 2];
        }
        i += 2 + n;
    }
    let answer = match kind {
        1 => 2,     // discover -> offer
        3 | 8 => 5, // request, inform -> ack
        _ => return None,
    };
    let mut r = vec![0u8; 240];
    r[0] = 2;
    r[1..4].copy_from_slice(&q[1..4]);
    r[4..8].copy_from_slice(&q[4..8]);
    r[10..12].copy_from_slice(&q[10..12]);
    r[16..20].copy_from_slice(&GUEST.octets());
    r[20..24].copy_from_slice(&GATEWAY.octets());
    r[28..44].copy_from_slice(&q[28..44]);
    r[236..240].copy_from_slice(&[99, 130, 83, 99]);
    let mut opt = |k: u8, v: &[u8]| {
        r.push(k);
        r.push(v.len() as u8);
        r.extend_from_slice(v);
    };
    opt(53, &[answer]);
    opt(54, &GATEWAY.octets());
    opt(51, &86_400u32.to_be_bytes());
    opt(1, &[255, 255, 255, 0]);
    opt(3, &GATEWAY.octets());
    opt(6, &DNS.octets());
    opt(26, &(MTU as u16).to_be_bytes());
    r.push(255);
    Some(r)
}

fn sum(b: &[u8]) -> u32 {
    b.chunks(2).map(|c| u16::from_be_bytes([c[0], *c.get(1).unwrap_or(&0)]) as u32).sum()
}
fn checksum(b: &[u8], start: u32) -> u16 {
    let mut s = start + sum(b);
    while s > 0xffff {
        s = (s & 0xffff) + (s >> 16);
    }
    !(s as u16)
}

#[allow(dead_code)]
fn endpoint(a: SocketAddrV4) -> IpEndpoint {
    IpEndpoint::new(IpAddress::Ipv4(*a.ip()), a.port())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ip_checksum_matches_the_textbook_example() {
        let h = [0x45, 0, 0, 0x73, 0, 0, 0x40, 0, 0x40, 0x11, 0, 0, 0xc0, 0xa8, 0, 1, 0xc0, 0xa8, 0, 0xc7];
        assert_eq!(checksum(&h, 0), 0xb861);
    }
    #[test]
    fn dhcp_offers_the_fixed_address() {
        let mut q = vec![0u8; 240];
        q[0] = 1;
        q[4..8].copy_from_slice(&[1, 2, 3, 4]);
        q[236..240].copy_from_slice(&[99, 130, 83, 99]);
        q.extend([53, 1, 1, 255]);
        let r = dhcp_reply(&q).unwrap();
        assert_eq!((&r[4..8], &r[16..20], &r[240..243]), (&[1u8, 2, 3, 4][..], &GUEST.octets()[..], &[53u8, 1, 2][..]));
        assert!(dhcp_reply(&q[..100]).is_none());
        // Cut-off options must not crash it.
        for n in 240..q.len() {
            let _ = dhcp_reply(&q[..n]);
        }
    }
}
