//! ICA-242: a GPS source that waits for the phone to connect in (`listen[:PORT]`). Some phone apps that share their GPS
//! as NMEA 0183 over TCP work only as a client: they connect to a host and port. So Icarus listens on this laptop's own
//! address on the USB tether, and nowhere else.
//!
//! - **Binding.** Only to the laptop's address on the tether interface, found the way `phone` finds the tether
//!   (`tether_in`: an interface whose driver is a tether's, with the phone as its gateway), then that interface's own IPv4
//!   address and network (`iface_v4`). Never `0.0.0.0`, never another interface's address. With no tether, the source
//!   says so and looks again every `RETRY`; when the address changes, it binds again.
//! - **Accepting.** Only a peer inside the tether interface's own network (`Here::admits`); any other is closed at once
//!   and logged once. One phone connection at a time: a new one replaces the old one only once the old one has gone
//!   quiet (`REPLACE_AFTER`).
//! - **Reading.** Only NMEA 0183 lines (`$` or `!`, printable ASCII, at most `MAX_LINE` bytes, the checksum checked when
//!   there is one), from a bounded buffer. Nothing valid for `IDLE`: the connection is dropped and the source waits again.
//!   Nothing is ever sent to the peer.
//! - **The firewall** is never touched: letting the phone in is my own step (Heimdall's firewall drops incoming by
//!   default).

use super::{net_driver_in, tether_in, Tether, PHONE_LIMIT, PHONE_PORT};
use std::collections::VecDeque;
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The port the phone connects to when none is named (`listen`): 10110, as for `phone`.
pub const LISTEN_PORT: u16 = PHONE_PORT;

/// The longest line read: NMEA 0183 allows 82 characters; the rest is slack for receivers that run over. A longer line
/// is refused whole, and never kept past this many bytes.
pub const MAX_LINE: usize = 256;

/// How often the tether is looked for again (and its address checked): the GPS source's own time limit.
pub const RETRY: Duration = PHONE_LIMIT;

/// Nothing valid from the phone for this long: the connection is dropped and the source waits again. The same limit.
pub const IDLE: Duration = PHONE_LIMIT;

/// A new connection from the phone replaces the one held once that one has sent nothing valid for this long (a phone
/// sends a set of sentences a second): two missed seconds.
pub const REPLACE_AFTER: Duration = Duration::from_secs(2);

/// Lines read but not yet taken, at most; the oldest go first.
const READY_MAX: usize = 32;

/// Peers refused that are logged, at most (each once).
const REFUSED_LOGGED_MAX: usize = 64;

/// How long one wait lasts before the listener looks for new connections again.
const POLL: Duration = Duration::from_millis(100);

/// The port of a `listen` or `listen:PORT` source (None: not a listening source).
pub fn listen_port(spec: &str) -> Option<Result<u16, String>> {
    let spec = spec.trim();
    if spec == "listen" {
        return Some(Ok(LISTEN_PORT));
    }
    let p = spec.strip_prefix("listen:")?;
    Some(
        p.parse::<u16>()
            .ok()
            .filter(|p| *p > 0)
            .ok_or_else(|| format!("listen:{p}: the port is a number from 1 to 65535")),
    )
}

/// This laptop on the USB tether: the interface, its driver, the laptop's own address there, and the interface's
/// network (`net`/`prefix`), the only one a peer is taken from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Here {
    pub iface: String,
    pub driver: String,
    pub addr: Ipv4Addr,
    pub net: Ipv4Addr,
    pub prefix: u8,
}

fn mask(prefix: u8) -> u32 {
    match prefix {
        0 => 0,
        p => !0u32 << (32 - u32::from(p.min(32))),
    }
}

impl Here {
    /// The laptop at `addr` on a network of `prefix` bits.
    pub fn new(iface: &str, driver: &str, addr: Ipv4Addr, prefix: u8) -> Here {
        Here {
            iface: iface.into(),
            driver: driver.into(),
            addr,
            net: Ipv4Addr::from(addr.to_bits() & mask(prefix)),
            prefix,
        }
    }

    /// Whether a peer at `ip` is on the tether's own network.
    pub fn admits(&self, ip: IpAddr) -> bool {
        let ip = match ip {
            IpAddr::V4(v) => v,
            IpAddr::V6(v) => match v.to_ipv4_mapped() {
                Some(v) => v,
                None => return false,
            },
        };
        let m = mask(self.prefix);
        ip.to_bits() & m == self.net.to_bits() & m
    }

    /// "172.20.10.0/28".
    pub fn subnet(&self) -> String {
        format!("{}/{}", self.net, self.prefix)
    }
}

/// This laptop on the tether `t` from the interface's IPv4 addresses (`addrs`, address and prefix): the one whose
/// network holds the phone (the gateway). A network wider than /16 is no phone tether's and is refused, so the
/// listener never takes peers from half the internet.
pub fn here_in(t: &Tether, addrs: &[(Ipv4Addr, u8)]) -> Result<Here, String> {
    let gw = IpAddr::V4(t.gateway);
    let h = addrs
        .iter()
        .map(|(a, p)| Here::new(&t.iface, &t.driver, *a, *p))
        .find(|h| h.admits(gw))
        .ok_or_else(|| {
            format!(
                "the tether interface {} has no IPv4 address on the phone's network yet (the phone is at {})",
                t.iface, t.gateway
            )
        })?;
    if h.prefix < 16 || h.prefix > 30 {
        return Err(format!(
            "the tether interface {} is on {}, which is no phone tether's network: not listening there",
            t.iface,
            h.subnet()
        ));
    }
    Ok(h)
}

/// The IPv4 addresses of network interface `iface` and their prefixes, from the system (`getifaddrs`).
pub fn iface_v4(iface: &str) -> Vec<(Ipv4Addr, u8)> {
    let mut out = Vec::new();
    let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills ifap with a list it allocates, freed below with freeifaddrs; each entry is read only while
    // the list lives, and its pointers are checked for null before use.
    unsafe {
        if libc::getifaddrs(&mut ifap) != 0 {
            return out;
        }
        let mut p = ifap;
        while !p.is_null() {
            let ifa = &*p;
            p = ifa.ifa_next;
            if ifa.ifa_addr.is_null() || ifa.ifa_netmask.is_null() || ifa.ifa_name.is_null() {
                continue;
            }
            if i32::from((*ifa.ifa_addr).sa_family) != libc::AF_INET {
                continue;
            }
            if std::ffi::CStr::from_ptr(ifa.ifa_name).to_bytes() != iface.as_bytes() {
                continue;
            }
            let a = &*(ifa.ifa_addr as *const libc::sockaddr_in);
            let m = &*(ifa.ifa_netmask as *const libc::sockaddr_in);
            let addr = Ipv4Addr::from(u32::from_be(a.sin_addr.s_addr));
            let prefix = u32::from_be(m.sin_addr.s_addr).leading_ones() as u8;
            out.push((addr, prefix));
        }
        libc::freeifaddrs(ifap);
    }
    out
}

/// This laptop on the USB tether now, from the routing table, sysfs and the interface's addresses; with no tether, why.
pub fn tether_here() -> Result<Here, String> {
    let route = std::fs::read_to_string("/proc/net/route")
        .map_err(|e| format!("the routing table could not be read ({e})"))?;
    let class_net = Path::new("/sys/class/net");
    let t = tether_in(&route, &|i| net_driver_in(class_net, i))?;
    here_in(&t, &iface_v4(&t.iface))
}

/// Where the listening source is.
#[derive(Clone, Debug, PartialEq)]
pub enum State {
    /// No tether yet, and why; looked for again every `RETRY`.
    NoTether(String),
    /// The tether is there but listening on it failed (the port taken, say), and why.
    NotBound { here: Here, port: u16, why: String },
    /// Listening on the tether, no phone connected.
    Waiting { here: Here, port: u16 },
    /// The phone is connected from `peer`.
    Connected {
        here: Here,
        port: u16,
        peer: SocketAddr,
    },
}

impl State {
    /// The state in words: "waiting for the phone to connect to 172.20.10.2:10110 (usb0)", "connected from ...".
    pub fn said(&self) -> String {
        let again = RETRY.as_secs();
        match self {
            State::NoTether(why) => {
                format!("waiting: no USB tether yet ({why}); looking again every {again} s")
            }
            State::NotBound { here, port, why } => format!(
                "waiting: could not listen on {}:{port} ({}): {why}; trying again every {again} s",
                here.addr, here.iface
            ),
            State::Waiting { here, port } => format!(
                "waiting for the phone to connect to {}:{port} ({}, from {} only)",
                here.addr,
                here.iface,
                here.subnet()
            ),
            State::Connected { here, port, peer } => format!(
                "connected: the phone at {} on {}:{port} ({})",
                peer.ip(),
                here.addr,
                here.iface
            ),
        }
    }

    /// The laptop on the tether, when there is one.
    pub fn here(&self) -> Option<&Here> {
        match self {
            State::NoTether(_) => None,
            State::NotBound { here, .. }
            | State::Waiting { here, .. }
            | State::Connected { here, .. } => Some(here),
        }
    }

    pub fn connected(&self) -> bool {
        matches!(self, State::Connected { .. })
    }
}

/// The source in words for a recording or the CLI: "the phone connecting to this laptop (waiting for ...)".
pub fn listen_said(s: &State) -> String {
    format!("the phone connecting to this laptop ({})", s.said())
}

/// Finds this laptop on the tether (`tether_here`; a test gives one of its own).
pub type Lookup = Box<dyn FnMut() -> Result<Here, String> + Send>;

/// The phone's connection: the stream, who it is, the line being read, and the lines read.
struct Conn {
    stream: TcpStream,
    peer: SocketAddr,
    cur: Vec<u8>,
    /// In a line over `MAX_LINE`: skipped to its end.
    skipping: bool,
    /// The last valid line, or the connection's start.
    valid_at: Instant,
    ready: VecDeque<String>,
    /// Lines refused for their length.
    overlong: u64,
}

impl Conn {
    fn new(stream: TcpStream, peer: SocketAddr) -> Conn {
        Conn {
            stream,
            peer,
            cur: Vec::with_capacity(MAX_LINE),
            skipping: false,
            valid_at: Instant::now(),
            ready: VecDeque::with_capacity(READY_MAX),
            overlong: 0,
        }
    }

    fn feed(&mut self, bytes: &[u8]) {
        for &b in bytes {
            if b == b'\n' {
                if self.skipping {
                    self.skipping = false;
                } else if let Some(l) = nmea_line(&self.cur) {
                    self.valid_at = Instant::now();
                    if self.ready.len() >= READY_MAX {
                        self.ready.pop_front();
                    }
                    self.ready.push_back(l);
                }
                self.cur.clear();
            } else if !self.skipping {
                if self.cur.len() >= MAX_LINE {
                    self.cur.clear();
                    self.skipping = true;
                    self.overlong += 1;
                } else {
                    self.cur.push(b);
                }
            }
        }
    }
}

/// One line as NMEA 0183, or None: `$` or `!` first, printable ASCII only, and when it has a checksum (`*hh`), one that
/// adds up.
pub fn nmea_line(raw: &[u8]) -> Option<String> {
    let l = raw.strip_suffix(b"\r").unwrap_or(raw);
    if l.len() > MAX_LINE || !matches!(l.first(), Some(b'$' | b'!')) {
        return None;
    }
    if !l.iter().all(|b| (0x20..0x7f).contains(b)) {
        return None;
    }
    let s = std::str::from_utf8(l).ok()?;
    if let Some((data, sum)) = s[1..].rsplit_once('*') {
        let want = u8::from_str_radix(sum.trim(), 16).ok()?;
        if sum.trim().len() != 2 || data.bytes().fold(0u8, |a, b| a ^ b) != want {
            return None;
        }
    }
    Some(s.to_string())
}

/// The listening source: waits on the tether for the phone, reads its NMEA lines.
pub struct Listener {
    port: u16,
    lookup: Lookup,
    pub(crate) retry: Duration,
    pub(crate) idle: Duration,
    pub(crate) replace_after: Duration,
    looked: Option<Instant>,
    here: Option<Here>,
    sock: Option<TcpListener>,
    conn: Option<Conn>,
    state: Arc<Mutex<State>>,
    refused_logged: Vec<IpAddr>,
    /// Peers refused (not on the tether's network).
    pub refused: u64,
    /// Lookups made (each `RETRY` at most).
    pub(crate) lookups: u64,
}

impl Listener {
    /// A listener for the phone on `port`, finding the tether with `lookup`. Nothing is bound until it is first read.
    pub fn new(port: u16, lookup: Lookup) -> Listener {
        Listener {
            port,
            lookup,
            retry: RETRY,
            idle: IDLE,
            replace_after: REPLACE_AFTER,
            looked: None,
            here: None,
            sock: None,
            conn: None,
            state: Arc::new(Mutex::new(State::NoTether("not looked for yet".into()))),
            refused_logged: Vec::new(),
            refused: 0,
            lookups: 0,
        }
    }

    /// The state now.
    pub fn state(&self) -> State {
        self.state
            .lock()
            .map(|s| s.clone())
            .unwrap_or_else(|e| e.into_inner().clone())
    }

    /// The state, shared: it follows the listener while another thread reads it.
    pub fn state_handle(&self) -> Arc<Mutex<State>> {
        self.state.clone()
    }

    /// Where it listens now (None: not listening).
    pub fn local_addr(&self) -> Option<SocketAddr> {
        self.sock.as_ref().and_then(|s| s.local_addr().ok())
    }

    fn set(&self, s: State) {
        match self.state.lock() {
            Ok(mut g) => *g = s,
            Err(e) => *e.into_inner() = s,
        }
    }

    fn waiting(&self) {
        if let Some(here) = &self.here {
            self.set(State::Waiting {
                here: here.clone(),
                port: self.bound_port(),
            });
        }
    }

    fn bound_port(&self) -> u16 {
        self.local_addr().map_or(self.port, |a| a.port())
    }

    /// Looks for the tether when it is time, binds or binds again, drops a quiet connection, and takes new ones.
    pub fn tick(&mut self) {
        let now = Instant::now();
        if self
            .looked
            .is_none_or(|t| now.duration_since(t) >= self.retry)
        {
            self.looked = Some(now);
            self.lookups += 1;
            match (self.lookup)() {
                Err(why) => {
                    self.conn = None;
                    self.sock = None;
                    self.here = None;
                    self.set(State::NoTether(why));
                }
                Ok(h) if self.sock.is_none() || self.here.as_ref() != Some(&h) => {
                    // a new tether or a new address: listen there, and only there
                    self.conn = None;
                    self.sock = None;
                    self.here = None;
                    let bound = TcpListener::bind((h.addr, self.port)).and_then(|s| {
                        s.set_nonblocking(true)?;
                        Ok(s)
                    });
                    match bound {
                        Ok(s) => {
                            self.sock = Some(s);
                            self.here = Some(h);
                            self.waiting();
                        }
                        Err(e) => self.set(State::NotBound {
                            here: h,
                            port: self.port,
                            why: e.to_string(),
                        }),
                    }
                }
                Ok(_) => {}
            }
        }
        if self
            .conn
            .as_ref()
            .is_some_and(|c| c.valid_at.elapsed() >= self.idle)
        {
            self.conn = None;
            self.waiting();
        }
        let mut taken = Vec::new();
        if let Some(sock) = &self.sock {
            // a few a time, so a flood cannot keep the reading waiting
            for _ in 0..16 {
                match sock.accept() {
                    Ok(c) => taken.push(c),
                    Err(_) => break,
                }
            }
        }
        for (s, peer) in taken {
            self.take(s, peer);
        }
    }

    fn take(&mut self, s: TcpStream, peer: SocketAddr) {
        let Some(here) = self.here.clone() else {
            return;
        };
        if !here.admits(peer.ip()) {
            drop(s);
            self.refused += 1;
            if !self.refused_logged.contains(&peer.ip())
                && self.refused_logged.len() < REFUSED_LOGGED_MAX
            {
                self.refused_logged.push(peer.ip());
                eprintln!(
                    "icarus: GPS listener: refused a connection from {} (not on the tether's network {})",
                    peer.ip(),
                    here.subnet()
                );
            }
            return;
        }
        let held_alive = self
            .conn
            .as_ref()
            .is_some_and(|c| c.valid_at.elapsed() < self.replace_after);
        if held_alive || s.set_nonblocking(false).is_err() {
            return; // one phone connection at a time: the newcomer is closed
        }
        self.conn = Some(Conn::new(s, peer));
        self.set(State::Connected {
            here,
            port: self.bound_port(),
            peer,
        });
    }

    /// The next NMEA line from the phone, waiting up to `timeout` (and looking for the tether and the phone meanwhile).
    pub fn line(&mut self, timeout: Duration) -> Option<String> {
        let until = Instant::now() + timeout;
        loop {
            self.tick();
            if let Some(l) = self.conn.as_mut().and_then(|c| c.ready.pop_front()) {
                return Some(l);
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            let step = left.min(POLL).max(Duration::from_millis(1));
            match self.conn.as_mut() {
                None => std::thread::sleep(step),
                Some(c) => {
                    let mut b = [0u8; 512];
                    let r = c
                        .stream
                        .set_read_timeout(Some(step))
                        .and_then(|_| c.stream.read(&mut b));
                    match r {
                        Ok(0) => {
                            self.conn = None; // the phone closed it
                            self.waiting();
                        }
                        Ok(n) => c.feed(&b[..n]),
                        Err(e)
                            if matches!(
                                e.kind(),
                                std::io::ErrorKind::WouldBlock
                                    | std::io::ErrorKind::TimedOut
                                    | std::io::ErrorKind::Interrupted
                            ) => {}
                        Err(_) => {
                            self.conn = None;
                            self.waiting();
                        }
                    }
                }
            }
        }
    }

    /// The connected phone's address (None: none connected).
    pub fn peer(&self) -> Option<SocketAddr> {
        self.conn.as_ref().map(|c| c.peer)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Fix, SimGps};
    use super::*;
    use std::io::Write;

    /// A loopback "tether" for a test: this computer's 127.0.0.1 standing for the laptop's address, on `net`.
    fn loopback(net: Ipv4Addr, prefix: u8) -> Lookup {
        Box::new(move || {
            Ok(Here {
                iface: "lo".into(),
                driver: "made-up".into(),
                addr: Ipv4Addr::LOCALHOST,
                net,
                prefix,
            })
        })
    }

    /// A listener on 127.0.0.1 at a port the system picks, bound already, with the loopback's own network.
    fn bound(net: Ipv4Addr, prefix: u8) -> (Listener, SocketAddr) {
        let mut l = Listener::new(0, loopback(net, prefix));
        l.tick();
        let at = l.local_addr().expect("bound");
        assert_eq!(at.ip(), IpAddr::V4(Ipv4Addr::LOCALHOST));
        (l, at)
    }

    /// Reads from the peer's side until the listener closes it: the bytes Icarus sent (none, ever).
    fn sent_to_peer(mut s: TcpStream) -> usize {
        s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        let mut all = 0;
        let mut b = [0u8; 64];
        loop {
            match s.read(&mut b) {
                Ok(0) | Err(_) => return all,
                Ok(n) => all += n,
            }
        }
    }

    fn sim_set() -> String {
        SimGps::new()
            .cycle
            .iter()
            .map(|l| format!("{l}\r\n"))
            .collect()
    }

    #[test]
    fn listen_sources_are_parsed() {
        assert_eq!(listen_port("listen"), Some(Ok(10110)));
        assert_eq!(listen_port(" listen:10111 "), Some(Ok(10111)));
        assert!(listen_port("listen:0").unwrap().is_err());
        assert!(listen_port("listen:x").unwrap().is_err());
        assert!(listen_port("listen:70000").unwrap().is_err());
        assert_eq!(listen_port("phone"), None);
        assert_eq!(listen_port("listener"), None);
        // a bad port is refused before anything is looked up or bound
        let e = super::super::Source::open("listen:x").err().unwrap();
        assert_eq!(e, "listen:x: the port is a number from 1 to 65535");
    }

    /// The made-up phone connects in and sends made-up sentences at 0° 0°: a fix with elevation, the state says where
    /// from, and nothing is written to the phone.
    #[test]
    fn the_phone_connecting_in_gives_a_fix_with_elevation() {
        let (mut l, at) = bound(Ipv4Addr::new(127, 0, 0, 0), 8);
        assert!(l
            .state()
            .said()
            .starts_with("waiting for the phone to connect to 127.0.0.1:"));
        let phone = std::thread::spawn(move || {
            let mut s = TcpStream::connect(at).unwrap();
            s.write_all(sim_set().as_bytes()).unwrap();
            sent_to_peer(s)
        });
        let mut fx = Fix::default();
        let end = Instant::now() + Duration::from_secs(30);
        while !(fx.valid && fx.altitude_m.is_some()) {
            assert!(Instant::now() < end, "no fix");
            if let Some(line) = l.line(Duration::from_millis(500)) {
                fx.feed(&line).unwrap();
            }
        }
        assert_eq!(
            (fx.lat, fx.lon, fx.altitude_m),
            (Some(0.0), Some(0.0), Some(10.0))
        );
        let st = l.state();
        assert!(st.connected(), "{st:?}");
        assert!(
            st.said()
                .starts_with("connected: the phone at 127.0.0.1 on 127.0.0.1:"),
            "{}",
            st.said()
        );
        assert!(listen_said(&st).starts_with("the phone connecting to this laptop (connected"));
        drop(l);
        assert_eq!(
            phone.join().unwrap(),
            0,
            "Icarus wrote nothing to the phone"
        );
    }

    /// The same through `Source`, as a recording opens it (with the lookup given).
    #[test]
    fn a_listener_reads_through_a_source() {
        let (l, at) = bound(Ipv4Addr::new(127, 0, 0, 0), 8);
        let mut src = super::super::Source::Listen(Box::new(l));
        let phone = std::thread::spawn(move || {
            let mut s = TcpStream::connect(at).unwrap();
            s.write_all(sim_set().as_bytes()).unwrap();
            sent_to_peer(s)
        });
        let mut fx = Fix::default();
        let end = Instant::now() + Duration::from_secs(30);
        while !fx.valid {
            assert!(Instant::now() < end, "no fix");
            if let Some(line) = src.line(Duration::from_millis(500)).unwrap() {
                let _ = fx.feed(&line);
            }
        }
        assert!(src.status().unwrap().contains("connected"));
        drop(src);
        assert_eq!(phone.join().unwrap(), 0);
    }

    /// A peer outside the tether's network (here 127.0.0.1, with the tether said to be 192.0.2.0/28) is closed at once,
    /// counted each time, logged once, and never read.
    #[test]
    fn a_peer_outside_the_tether_network_is_refused() {
        let (mut l, at) = bound(Ipv4Addr::new(192, 0, 2, 0), 28);
        for _ in 0..2 {
            let mut s = TcpStream::connect(at).unwrap();
            let _ = s.write_all(sim_set().as_bytes());
            let end = Instant::now() + Duration::from_secs(30);
            let before = l.refused;
            while l.refused == before {
                assert!(Instant::now() < end, "not refused");
                assert_eq!(l.line(Duration::from_millis(50)), None);
            }
            assert_eq!(sent_to_peer(s), 0, "closed, nothing sent");
        }
        assert_eq!(l.refused, 2);
        assert_eq!(
            l.refused_logged,
            [IpAddr::V4(Ipv4Addr::LOCALHOST)],
            "logged once"
        );
        assert_eq!(l.peer(), None);
        assert!(!l.state().connected());
    }

    /// A line far over `MAX_LINE` (100 KB without an end) is refused and never kept past `MAX_LINE` bytes; a line just
    /// over it is refused too; what comes after is read as usual.
    #[test]
    fn an_overlong_line_is_refused_without_growing_memory() {
        let (mut l, at) = bound(Ipv4Addr::new(127, 0, 0, 0), 8);
        let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
        let phone = std::thread::spawn(move || {
            let mut s = TcpStream::connect(at).unwrap();
            let mut flood = vec![b'$'];
            flood.extend(std::iter::repeat_n(b'Q', 100_000));
            s.write_all(&flood).unwrap();
            go_rx.recv().unwrap();
            let just_over = format!("${}\r\n", "X".repeat(MAX_LINE));
            s.write_all(format!("\r\n{just_over}{}", sim_set()).as_bytes())
                .unwrap();
            sent_to_peer(s)
        });
        // the flood comes in whole before the rest
        let end = Instant::now() + Duration::from_secs(30);
        loop {
            assert!(Instant::now() < end, "the flood never came");
            assert_eq!(l.line(Duration::from_millis(50)), None);
            if let Some(c) = &l.conn {
                assert!(c.cur.capacity() <= MAX_LINE && c.ready.len() <= READY_MAX);
                if c.overlong == 1 && c.skipping {
                    break;
                }
            }
        }
        go_tx.send(()).unwrap();
        let mut fx = Fix::default();
        while !fx.valid {
            assert!(Instant::now() < end, "no fix after the flood");
            if let Some(line) = l.line(Duration::from_millis(200)) {
                assert!(line.len() <= MAX_LINE && !line.contains("QQ") && !line.contains("XX"));
                fx.feed(&line).unwrap();
            }
        }
        let c = l.conn.as_ref().unwrap();
        assert_eq!(c.overlong, 2, "the flood and the line just over");
        assert!(c.cur.capacity() <= MAX_LINE, "{}", c.cur.capacity());
        drop(l);
        assert_eq!(
            phone.join().unwrap(),
            0,
            "Icarus wrote nothing to the phone"
        );
    }

    /// No tether: the source says it waits, binds nothing, and looks again only on its schedule.
    #[test]
    fn with_no_tether_it_waits_and_binds_nothing() {
        let mut l = Listener::new(
            0,
            Box::new(|| Err("not tethered: no USB tether interface".to_string())),
        );
        assert_eq!(l.line(Duration::from_millis(300)), None);
        assert_eq!(l.local_addr(), None, "nothing bound");
        assert_eq!(l.lookups, 1, "looked once in {} s", RETRY.as_secs());
        let st = l.state();
        assert_eq!(st.here(), None);
        assert!(
            st.said()
                .starts_with("waiting: no USB tether yet (not tethered: no USB tether interface); looking again every 5 s"),
            "{}",
            st.said()
        );
        // on a short schedule, the tether appearing is found
        let mut found = false;
        let mut l = Listener::new(
            0,
            Box::new(move || {
                if found {
                    loopback(Ipv4Addr::new(127, 0, 0, 0), 8)()
                } else {
                    found = true;
                    Err("not tethered".into())
                }
            }),
        );
        l.retry = Duration::from_millis(100);
        assert_eq!(l.line(Duration::from_millis(50)), None);
        assert_eq!(l.local_addr(), None);
        let end = Instant::now() + Duration::from_secs(30);
        while l.local_addr().is_none() {
            assert!(Instant::now() < end, "never bound");
            l.line(Duration::from_millis(50));
        }
        assert!(matches!(l.state(), State::Waiting { .. }));
    }

    /// One phone connection at a time: while the one held is sending, a new one is closed; once it goes quiet, a new one
    /// replaces it; a connection that sends nothing valid for `idle` is dropped.
    #[test]
    fn one_phone_connection_at_a_time() {
        let (mut l, at) = bound(Ipv4Addr::new(127, 0, 0, 0), 8);
        l.replace_after = Duration::from_millis(400);
        l.idle = Duration::from_secs(2);
        let mut first = TcpStream::connect(at).unwrap();
        first
            .write_all(
                format!("{}\r\n", super::super::sentence("GPGSA,A,1,,,,,,,,,,,,,,,")).as_bytes(),
            )
            .unwrap();
        let end = Instant::now() + Duration::from_secs(30);
        while l.line(Duration::from_millis(50)).is_none() {
            assert!(Instant::now() < end);
        }
        let first_peer = l.peer().unwrap();
        // a second while the first is fresh: closed
        let second = TcpStream::connect(at).unwrap();
        l.line(Duration::from_millis(100));
        assert_eq!(l.peer(), Some(first_peer));
        assert_eq!(sent_to_peer(second), 0);
        // the first goes quiet; a third replaces it
        std::thread::sleep(Duration::from_millis(500));
        let third = TcpStream::connect(at).unwrap();
        let third_at = third.local_addr().unwrap();
        while l.peer() != Some(third_at) {
            assert!(Instant::now() < end, "not replaced");
            l.line(Duration::from_millis(50));
        }
        assert_eq!(sent_to_peer(first), 0, "the old one closed, nothing sent");
        // the third sends nothing: dropped after idle, and the source waits again
        while l.peer().is_some() {
            assert!(Instant::now() < end, "never dropped");
            l.line(Duration::from_millis(100));
        }
        assert!(matches!(l.state(), State::Waiting { .. }));
        assert_eq!(sent_to_peer(third), 0);
    }

    /// NMEA lines only: `$` or `!`, printable, a checksum that adds up when there is one.
    #[test]
    fn only_nmea_lines_are_read() {
        let good = super::super::sentence(
            "GPGGA,120000.00,0000.0000,N,00000.0000,E,1,09,0.9,10.0,M,0.0,M,,",
        );
        assert_eq!(
            nmea_line(format!("{good}\r").as_bytes()),
            Some(good.clone())
        );
        assert_eq!(
            nmea_line(b"!AIVDM,1,1,,A,x,0"),
            Some("!AIVDM,1,1,,A,x,0".into())
        );
        assert_eq!(
            nmea_line(good.replace("10.0", "11.0").as_bytes()),
            None,
            "checksum"
        );
        assert_eq!(nmea_line(b"GET / HTTP/1.1"), None);
        assert_eq!(nmea_line(b"$GP\x01GGA"), None);
        assert_eq!(
            nmea_line(format!("${}", "C".repeat(MAX_LINE)).as_bytes()),
            None
        );
    }

    /// This laptop on the tether: the interface address whose network holds the phone; a network too wide is refused.
    /// Made-up addresses (the iPhone tether's standard subnet, and documentation ranges).
    #[test]
    fn this_laptop_on_the_tether() {
        let t = Tether {
            iface: "eth1".into(),
            driver: "ipheth".into(),
            gateway: Ipv4Addr::new(172, 20, 10, 1),
        };
        let h = here_in(
            &t,
            &[
                (Ipv4Addr::new(192, 0, 2, 5), 24),
                (Ipv4Addr::new(172, 20, 10, 2), 28),
            ],
        )
        .unwrap();
        assert_eq!(
            (h.addr, h.subnet().as_str()),
            (Ipv4Addr::new(172, 20, 10, 2), "172.20.10.0/28")
        );
        assert!(h.admits(IpAddr::V4(Ipv4Addr::new(172, 20, 10, 1))));
        assert!(h.admits(IpAddr::V4(Ipv4Addr::new(172, 20, 10, 14))));
        assert!(!h.admits(IpAddr::V4(Ipv4Addr::new(172, 20, 10, 17))));
        assert!(!h.admits(IpAddr::V4(Ipv4Addr::new(198, 51, 100, 1))));
        assert!(!h.admits("2001:db8::1".parse().unwrap()));
        assert!(here_in(&t, &[(Ipv4Addr::new(192, 0, 2, 5), 24)])
            .unwrap_err()
            .contains("no IPv4 address on the phone's network"));
        assert!(here_in(&t, &[(Ipv4Addr::new(172, 20, 10, 2), 8)])
            .unwrap_err()
            .contains("no phone tether's network"));
    }
}
