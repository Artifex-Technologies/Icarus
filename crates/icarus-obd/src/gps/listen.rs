//! ICA-242: a GPS source that waits for the phone to connect in (`listen[:PORT]`). Some phone apps that share their GPS
//! as NMEA 0183 over TCP work only as a client: they connect to a host and port. So Icarus listens on this laptop's own
//! address on the iPhone's USB tether, and takes only the phone.
//!
//! - **Binding.** Only to the laptop's address on the iPhone's USB tether: an interface on the `ipheth` driver
//!   (`LISTEN_DRIVERS`; docks and USB Ethernet adapters use the other tether drivers, so they are never listened on), with
//!   the phone as its gateway (`listen_tether_in`), then that interface's own IPv4 address (`iface_v4`). The socket is
//!   also tied to the interface (SO_BINDTODEVICE), so a packet for that address coming in on another interface is not
//!   taken. Never `0.0.0.0`, never another interface's address. With no tether, the source says so and looks again every
//!   `RETRY`; when the address changes, or is gone from the interface, it closes the socket and binds again.
//! - **Accepting.** Only the phone itself: a peer whose address is the tether's gateway (`Here::admits`). An iPhone's
//!   hotspot puts its Wi-Fi and Bluetooth clients on the same network, so the network alone is not enough. Anyone else
//!   is closed at once, unread, and logged once. One phone connection at a time: a new one replaces the old one only once
//!   the old one has gone quiet (`REPLACE_AFTER`).
//! - **Reading.** Only NMEA 0183 lines (`$` or `!`, printable ASCII, at most `MAX_LINE` bytes, the checksum checked when
//!   there is one: exactly two hex digits), from a bounded buffer. Nothing valid for `IDLE`: the connection is dropped
//!   and the source waits again. Nothing is ever sent to the peer.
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

/// The drivers a listening source takes a tether on: the iPhone's USB tether only. The others `phone` takes
/// (`TETHER_DRIVERS`: rndis_host, cdc_ncm, cdc_ether) also drive USB-C docks and USB Ethernet adapters, which would put
/// the listener on a home network.
pub const LISTEN_DRIVERS: [&str; 1] = ["ipheth"];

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

/// Connections waiting to be accepted, at most (one phone is all that is ever taken).
const BACKLOG: i32 = 16;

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

/// This laptop on the USB tether: the interface, its driver, the laptop's own address there, the interface's network
/// (`net`/`prefix`), and the phone's address (the tether's gateway), the only peer taken.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Here {
    pub iface: String,
    pub driver: String,
    pub addr: Ipv4Addr,
    pub net: Ipv4Addr,
    pub prefix: u8,
    pub phone: Ipv4Addr,
}

fn mask(prefix: u8) -> u32 {
    match prefix {
        0 => 0,
        p => !0u32 << (32 - u32::from(p.min(32))),
    }
}

fn v4(ip: IpAddr) -> Option<Ipv4Addr> {
    match ip {
        IpAddr::V4(v) => Some(v),
        IpAddr::V6(v) => v.to_ipv4_mapped(),
    }
}

impl Here {
    /// The laptop at `addr` on a network of `prefix` bits, with the phone at `phone`.
    pub fn new(iface: &str, driver: &str, addr: Ipv4Addr, prefix: u8, phone: Ipv4Addr) -> Here {
        Here {
            iface: iface.into(),
            driver: driver.into(),
            addr,
            net: Ipv4Addr::from(addr.to_bits() & mask(prefix)),
            prefix,
            phone,
        }
    }

    /// Whether `ip` is on the tether's own network.
    pub fn on_net(&self, ip: Ipv4Addr) -> bool {
        let m = mask(self.prefix);
        ip.to_bits() & m == self.net.to_bits() & m
    }

    /// Whether a peer at `ip` is taken: only the phone itself (the tether's gateway), never another address on its
    /// network (an iPhone's hotspot clients share it).
    pub fn admits(&self, ip: IpAddr) -> bool {
        v4(ip) == Some(self.phone)
    }

    /// "172.20.10.0/28".
    pub fn subnet(&self) -> String {
        format!("{}/{}", self.net, self.prefix)
    }
}

/// The iPhone's USB tether from the routing table's text and each interface's driver: `tether_in`, on an interface whose
/// driver is in `LISTEN_DRIVERS` only (never a dock's or a USB Ethernet adapter's).
pub fn listen_tether_in(
    route: &str,
    driver: &dyn Fn(&str) -> Option<String>,
) -> Result<Tether, String> {
    let ours = |i: &str| driver(i).filter(|d| LISTEN_DRIVERS.contains(&d.as_str()));
    tether_in(route, &ours).map_err(|_| {
        "no iPhone USB tether: no interface on the ipheth driver has a gateway in the routing table (plug the iPhone in \
         with Personal Hotspot on; a dock or a USB Ethernet adapter is never listened on)"
            .to_string()
    })
}

/// This laptop on the tether `t` from the interface's IPv4 addresses (`addrs`, address and prefix): the one whose
/// network holds the phone (the gateway). A network wider than /16 is no phone tether's and is refused.
pub fn here_in(t: &Tether, addrs: &[(Ipv4Addr, u8)]) -> Result<Here, String> {
    let h = addrs
        .iter()
        .map(|(a, p)| Here::new(&t.iface, &t.driver, *a, *p, t.gateway))
        .find(|h| h.on_net(t.gateway) && h.addr != t.gateway)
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

/// This laptop on the iPhone's USB tether now, from the routing table, sysfs and the interface's addresses; with no
/// tether, why.
pub fn tether_here() -> Result<Here, String> {
    let route = std::fs::read_to_string("/proc/net/route")
        .map_err(|e| format!("the routing table could not be read ({e})"))?;
    let class_net = Path::new("/sys/class/net");
    let t = listen_tether_in(&route, &|i| net_driver_in(class_net, i))?;
    here_in(&t, &iface_v4(&t.iface))
}

/// Whether the laptop's address in `h` is still on its interface, from the system.
pub fn still_on_iface(h: &Here) -> bool {
    iface_v4(&h.iface).iter().any(|(a, _)| *a == h.addr)
}

/// A listening socket at `addr:port`, tied to interface `iface` (SO_BINDTODEVICE) so only packets coming in on it are
/// taken. Whether it is tied: an older kernel wants CAP_NET_RAW for that, and without it (EPERM) the socket is bound
/// to the address only. Any other error is an error.
fn bind_on(iface: &str, addr: Ipv4Addr, port: u16) -> std::io::Result<(TcpListener, bool)> {
    use std::os::fd::{FromRawFd, OwnedFd};
    let err = std::io::Error::last_os_error;
    if iface.is_empty() || iface.len() >= libc::IFNAMSIZ || iface.contains(['\0', '/']) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "no such interface name",
        ));
    }
    // SAFETY: socket returns a new descriptor or -1; a new one is owned by `fd` at once, so it is closed on every
    // return below.
    let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0) };
    if fd < 0 {
        return Err(err());
    }
    // SAFETY: fd is a descriptor just made and owned by nothing else.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    let raw = std::os::fd::AsRawFd::as_raw_fd(&fd);
    let one: libc::c_int = 1;
    // SAFETY: each option points at a value that lives through the call, with its true length.
    let r = unsafe {
        libc::setsockopt(
            raw,
            libc::SOL_SOCKET,
            libc::SO_REUSEADDR,
            (&one as *const libc::c_int).cast(),
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        )
    };
    if r != 0 {
        return Err(err());
    }
    // SAFETY: as above; the kernel copies at most the length given (an interface name, checked short above).
    let r = unsafe {
        libc::setsockopt(
            raw,
            libc::SOL_SOCKET,
            libc::SO_BINDTODEVICE,
            iface.as_ptr().cast(),
            iface.len() as libc::socklen_t,
        )
    };
    let tied = if r == 0 {
        true
    } else {
        let e = err();
        if e.raw_os_error() != Some(libc::EPERM) {
            return Err(e);
        }
        false
    };
    let sa = libc::sockaddr_in {
        sin_family: libc::AF_INET as libc::sa_family_t,
        sin_port: port.to_be(),
        sin_addr: libc::in_addr {
            s_addr: addr.to_bits().to_be(),
        },
        sin_zero: [0; 8],
    };
    // SAFETY: sa is a whole sockaddr_in, given with its size.
    let r = unsafe {
        libc::bind(
            raw,
            (&sa as *const libc::sockaddr_in).cast(),
            std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
        )
    };
    if r != 0 {
        return Err(err());
    }
    // SAFETY: raw is a bound stream socket.
    if unsafe { libc::listen(raw, BACKLOG) } != 0 {
        return Err(err());
    }
    let l = TcpListener::from(fd);
    l.set_nonblocking(true)?;
    Ok((l, tied))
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
    /// The state in words: "waiting for the phone (172.20.10.1) to connect to 172.20.10.2:10110 (eth1)", "connected:
    /// ...".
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
                "waiting for the phone ({}) to connect to {}:{port} ({}; no one else is let in)",
                here.phone, here.addr, here.iface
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

/// Whether the laptop's address is still on the tether interface (`still_on_iface`; a test gives one of its own).
pub type StillThere = Box<dyn FnMut(&Here) -> bool + Send>;

/// The lines coming in on a connection: the line being read (never past `MAX_LINE`) and the lines read (never more
/// than `READY_MAX`).
struct Lines {
    cur: Vec<u8>,
    /// In a line over `MAX_LINE`: skipped to its end.
    skipping: bool,
    /// The last valid line, or the connection's start.
    valid_at: Instant,
    ready: VecDeque<String>,
    /// Lines refused for their length.
    overlong: u64,
}

impl Lines {
    fn new() -> Lines {
        Lines {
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

/// The phone's connection: the stream, who it is, and its lines.
struct Conn {
    stream: TcpStream,
    peer: SocketAddr,
    lines: Lines,
}

/// One line as NMEA 0183, or None: `$` or `!` first, printable ASCII only, and when it has a checksum, exactly `*` and
/// two hex digits that add up (no sign, no spaces).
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
        if sum.len() != 2 || !sum.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let want = u8::from_str_radix(sum, 16).ok()?;
        if data.bytes().fold(0u8, |a, b| a ^ b) != want {
            return None;
        }
    }
    Some(s.to_string())
}

/// The listening source: waits on the tether for the phone, reads its NMEA lines.
pub struct Listener {
    port: u16,
    lookup: Lookup,
    still_there: StillThere,
    pub(crate) retry: Duration,
    pub(crate) idle: Duration,
    pub(crate) replace_after: Duration,
    looked: Option<Instant>,
    here: Option<Here>,
    sock: Option<TcpListener>,
    /// The socket is tied to the interface (SO_BINDTODEVICE).
    pub(crate) tied: bool,
    untied_said: bool,
    conn: Option<Conn>,
    state: Arc<Mutex<State>>,
    refused_logged: Vec<IpAddr>,
    /// Peers refused (not the phone).
    pub refused: u64,
    /// Lookups made (each `RETRY` at most, or at once after the address left the interface).
    pub(crate) lookups: u64,
    /// Bytes read from any peer, ever.
    pub(crate) bytes_read: u64,
}

impl Listener {
    /// A listener for the phone on `port`, finding the tether with `lookup` and checking, before it takes a
    /// connection, that the address is still on the interface with `still_there`. Nothing is bound until it is first
    /// read.
    pub fn new(port: u16, lookup: Lookup, still_there: StillThere) -> Listener {
        Listener {
            port,
            lookup,
            still_there,
            retry: RETRY,
            idle: IDLE,
            replace_after: REPLACE_AFTER,
            looked: None,
            here: None,
            sock: None,
            tied: false,
            untied_said: false,
            conn: None,
            state: Arc::new(Mutex::new(State::NoTether("not looked for yet".into()))),
            refused_logged: Vec::new(),
            refused: 0,
            lookups: 0,
            bytes_read: 0,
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

    /// Closes the socket and any connection, and looks for the tether again at the next tick.
    fn close(&mut self) {
        self.conn = None;
        self.sock = None;
        self.here = None;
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
                    self.close();
                    self.set(State::NoTether(why));
                }
                Ok(h) if self.sock.is_none() || self.here.as_ref() != Some(&h) => {
                    // a new tether or a new address: the old socket is closed first, then listen there, and only there
                    self.close();
                    match bind_on(&h.iface, h.addr, self.port) {
                        Ok((s, tied)) => {
                            self.tied = tied;
                            if !tied && !self.untied_said {
                                self.untied_said = true;
                                eprintln!(
                                    "icarus: GPS listener: could not tie the socket to {} (the kernel wants CAP_NET_RAW \
                                     for that): listening on {} only, which another interface could also reach",
                                    h.iface, h.addr
                                );
                            }
                            self.sock = Some(s);
                            self.here = Some(h);
                            self.waiting();
                        }
                        Err(e) => {
                            let why = if e.kind() == std::io::ErrorKind::AddrInUse {
                                "a recording (or another Icarus) is already listening for the phone on this port"
                                    .to_string()
                            } else {
                                e.to_string()
                            };
                            self.set(State::NotBound {
                                here: h,
                                port: self.port,
                                why,
                            });
                        }
                    }
                }
                Ok(_) => {}
            }
        }
        if self
            .conn
            .as_ref()
            .is_some_and(|c| c.lines.valid_at.elapsed() >= self.idle)
        {
            self.conn = None;
            self.waiting();
        }
        let mut taken = Vec::new();
        if let Some(sock) = &self.sock {
            // a few a time, so a flood cannot keep the reading waiting
            for _ in 0..BACKLOG {
                match sock.accept() {
                    Ok(c) => taken.push(c),
                    Err(_) => break,
                }
            }
        }
        if taken.is_empty() {
            return;
        }
        // before taking anyone: the address must still be on the tether interface, or the socket is closed (and the
        // connections with it, unread) and the tether looked for again at once
        if let Some(h) = self.here.clone() {
            if !(self.still_there)(&h) {
                drop(taken);
                self.close();
                self.looked = None;
                self.set(State::NoTether(format!(
                    "{} is no longer on {}",
                    h.addr, h.iface
                )));
                return;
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
            drop(s); // closed at once, unread
            self.refused += 1;
            if !self.refused_logged.contains(&peer.ip())
                && self.refused_logged.len() < REFUSED_LOGGED_MAX
            {
                self.refused_logged.push(peer.ip());
                eprintln!(
                    "icarus: GPS listener: refused a connection from {} (only the phone, {}, is let in)",
                    peer.ip(),
                    here.phone
                );
            }
            return;
        }
        let held_alive = self
            .conn
            .as_ref()
            .is_some_and(|c| c.lines.valid_at.elapsed() < self.replace_after);
        if held_alive || s.set_nonblocking(false).is_err() {
            return; // one phone connection at a time: the newcomer is closed
        }
        self.conn = Some(Conn {
            stream: s,
            peer,
            lines: Lines::new(),
        });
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
            if let Some(l) = self.conn.as_mut().and_then(|c| c.lines.ready.pop_front()) {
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
                        Ok(n) => {
                            self.bytes_read += n as u64;
                            c.lines.feed(&b[..n]);
                        }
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
pub(crate) mod tests {
    use super::super::{Fix, SimGps};
    use super::*;
    use std::io::Write;

    /// A loopback "tether" for a test: this computer's 127.0.0.1 standing for the laptop's address on `lo`, with the
    /// phone at `phone` (127.0.0.1 itself for a test's phone to be let in).
    pub(crate) fn loopback_here(phone: Ipv4Addr) -> Here {
        Here {
            iface: "lo".into(),
            driver: "made-up".into(),
            addr: Ipv4Addr::LOCALHOST,
            net: Ipv4Addr::new(127, 0, 0, 0),
            prefix: 8,
            phone,
        }
    }

    /// A listener for a test: the loopback tether, the address always still there.
    pub(crate) fn listener(port: u16, phone: Ipv4Addr) -> Listener {
        Listener::new(
            port,
            Box::new(move || Ok(loopback_here(phone))),
            Box::new(|_| true),
        )
    }

    /// A listener on 127.0.0.1 at a port the system picks, bound already.
    pub(crate) fn bound(phone: Ipv4Addr) -> (Listener, SocketAddr) {
        let mut l = listener(0, phone);
        l.tick();
        let at = l.local_addr().expect("bound");
        assert_eq!(at.ip(), IpAddr::V4(Ipv4Addr::LOCALHOST));
        (l, at)
    }

    /// Reads from the peer's side until the listener closes it: the bytes Icarus sent (none, ever).
    pub(crate) fn sent_to_peer(mut s: TcpStream) -> usize {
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

    pub(crate) fn sim_set() -> String {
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
        let (mut l, at) = bound(Ipv4Addr::LOCALHOST);
        assert!(
            l.state()
                .said()
                .starts_with("waiting for the phone (127.0.0.1) to connect to 127.0.0.1:"),
            "{}",
            l.state().said()
        );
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
        let (l, at) = bound(Ipv4Addr::LOCALHOST);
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

    /// A peer that is not the phone: here the phone is said to be at 127.0.0.2, on the same network as the peer at
    /// 127.0.0.1 (as an iPhone hotspot's other clients are). It is closed at once, counted each time, logged once, and
    /// what it sent is never read: closing a socket with its data unread resets the connection.
    #[test]
    fn a_peer_that_is_not_the_phone_is_refused_unread() {
        let (mut l, at) = bound(Ipv4Addr::new(127, 0, 0, 2));
        for _ in 0..2 {
            let mut s = TcpStream::connect(at).unwrap();
            s.write_all(sim_set().as_bytes()).unwrap();
            // the bytes are in the listener's queue before it looks
            std::thread::sleep(Duration::from_millis(100));
            let end = Instant::now() + Duration::from_secs(30);
            let before = l.refused;
            while l.refused == before {
                assert!(Instant::now() < end, "not refused");
                assert_eq!(l.line(Duration::from_millis(50)), None);
            }
            s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
            let mut b = [0u8; 16];
            let r = s.read(&mut b);
            assert!(
                matches!(&r, Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset),
                "closed with its data unread: {r:?}"
            );
        }
        assert_eq!(l.refused, 2);
        assert_eq!(l.bytes_read, 0, "nothing read from a peer refused");
        assert_eq!(
            l.refused_logged,
            [IpAddr::V4(Ipv4Addr::LOCALHOST)],
            "logged once"
        );
        assert_eq!(l.peer(), None);
        assert!(!l.state().connected());
    }

    /// The descriptors this process has open.
    fn open_fds() -> usize {
        std::fs::read_dir("/proc/self/fd").unwrap().count()
    }

    /// A flood of connections that are not the phone (200, ten at a time) leaves nothing open: each one is closed (its
    /// peer sees the end), and the process holds no more descriptors after than before. Tests run side by side, so a
    /// few descriptors of other tests' may come and go; a leak here would be 200.
    #[test]
    fn a_flood_of_refused_connections_leaves_nothing_open() {
        let (mut l, at) = bound(Ipv4Addr::new(127, 0, 0, 2));
        let before = open_fds();
        let end = Instant::now() + Duration::from_secs(60);
        for _ in 0..20 {
            let peers: Vec<TcpStream> = (0..10).map(|_| TcpStream::connect(at).unwrap()).collect();
            let target = l.refused + 10;
            while l.refused < target {
                assert!(Instant::now() < end, "not refused");
                l.line(Duration::from_millis(20));
            }
            for p in peers {
                assert_eq!(sent_to_peer(p), 0);
            }
        }
        assert_eq!(l.refused, 200);
        let after = open_fds();
        assert!(
            after < before + 20,
            "{before} descriptors before, {after} after"
        );
    }

    /// A line far over `MAX_LINE` (100 KB without an end) is refused and never kept past `MAX_LINE` bytes; a line just
    /// over it is refused too; what comes after is read as usual.
    #[test]
    fn an_overlong_line_is_refused_without_growing_memory() {
        let (mut l, at) = bound(Ipv4Addr::LOCALHOST);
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
                assert!(c.lines.cur.capacity() <= MAX_LINE && c.lines.ready.len() <= READY_MAX);
                if c.lines.overlong == 1 && c.lines.skipping {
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
        assert_eq!(c.lines.overlong, 2, "the flood and the line just over");
        assert!(
            c.lines.cur.capacity() <= MAX_LINE,
            "{}",
            c.lines.cur.capacity()
        );
        drop(l);
        assert_eq!(
            phone.join().unwrap(),
            0,
            "Icarus wrote nothing to the phone"
        );
    }

    /// More lines than `READY_MAX` before any is taken: the oldest go, the newest `READY_MAX` stay, in order.
    #[test]
    fn lines_read_but_not_taken_are_bounded() {
        let mut lines = Lines::new();
        let all: String = (0..READY_MAX + 8)
            .map(|i| {
                format!(
                    "{}\r\n",
                    super::super::sentence(&format!("GPZDA,{i:06}.00,01,01,2026,,"))
                )
            })
            .collect();
        lines.feed(all.as_bytes());
        assert_eq!(lines.ready.len(), READY_MAX);
        assert!(lines.ready.front().unwrap().contains("GPZDA,000008.00"));
        assert!(lines
            .ready
            .back()
            .unwrap()
            .contains(&format!("GPZDA,{:06}.00", READY_MAX + 7)));
        assert!(lines.cur.capacity() <= MAX_LINE);
    }

    /// No tether: the source says it waits, binds nothing, and looks again only on its schedule.
    #[test]
    fn with_no_tether_it_waits_and_binds_nothing() {
        let mut l = Listener::new(
            0,
            Box::new(|| Err("not tethered: no USB tether interface".to_string())),
            Box::new(|_| true),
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
                    Ok(loopback_here(Ipv4Addr::LOCALHOST))
                } else {
                    found = true;
                    Err("not tethered".into())
                }
            }),
            Box::new(|_| true),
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

    /// The tether changing (here the phone's address, since a test has only 127.0.0.1 to bind) means the old socket is
    /// closed before the new bind: binding the same port again succeeds only once the old one is gone.
    #[test]
    fn a_changed_tether_closes_the_old_socket_and_binds_again() {
        // a port the system picked, free again
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let calls = Arc::new(Mutex::new(0u32));
        let c = calls.clone();
        let mut l = Listener::new(
            port,
            Box::new(move || {
                let mut n = c.lock().unwrap();
                *n += 1;
                Ok(loopback_here(if *n == 1 {
                    Ipv4Addr::new(127, 0, 0, 2)
                } else {
                    Ipv4Addr::LOCALHOST
                }))
            }),
            Box::new(|_| true),
        );
        l.retry = Duration::from_millis(100);
        l.tick();
        assert_eq!(l.local_addr().map(|a| a.port()), Some(port));
        assert_eq!(l.state().here().unwrap().phone, Ipv4Addr::new(127, 0, 0, 2));
        let end = Instant::now() + Duration::from_secs(30);
        while *calls.lock().unwrap() < 2 {
            assert!(Instant::now() < end);
            l.line(Duration::from_millis(50));
        }
        let st = l.state();
        assert!(
            matches!(st, State::Waiting { .. }),
            "bound again on the same port: {st:?}"
        );
        assert_eq!(st.here().unwrap().phone, Ipv4Addr::LOCALHOST);
        assert_eq!(l.local_addr().map(|a| a.port()), Some(port));
        // and the phone, now at 127.0.0.1, is let in on it
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.write_all(sim_set().as_bytes()).unwrap();
        while l.peer().is_none() {
            assert!(Instant::now() < end, "not taken after the new bind");
            l.line(Duration::from_millis(50));
        }
    }

    /// The address gone from the interface: a connection waiting is closed unread, the socket closed, and the tether
    /// looked for again at once.
    #[test]
    fn an_address_gone_from_the_interface_closes_the_socket() {
        let gone = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let g = gone.clone();
        let mut l = Listener::new(
            0,
            Box::new(|| Ok(loopback_here(Ipv4Addr::LOCALHOST))),
            Box::new(move |_| !g.load(std::sync::atomic::Ordering::Relaxed)),
        );
        l.tick();
        let at = l.local_addr().unwrap();
        let lookups = l.lookups;
        gone.store(true, std::sync::atomic::Ordering::Relaxed);
        let s = TcpStream::connect(at).unwrap();
        let end = Instant::now() + Duration::from_secs(30);
        while !matches!(l.state(), State::NoTether(_)) {
            assert!(Instant::now() < end, "never closed");
            l.tick();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            l.state().said().contains("127.0.0.1 is no longer on lo"),
            "{}",
            l.state().said()
        );
        assert_eq!(l.peer(), None);
        assert_eq!(sent_to_peer(s), 0);
        // looked for again at once (not after `RETRY`), and bound again: the address is back
        gone.store(false, std::sync::atomic::Ordering::Relaxed);
        l.tick();
        assert_eq!(l.lookups, lookups + 1);
        assert!(l.local_addr().is_some());
    }

    /// The port taken already (a recording listening for the phone): said in words, not as the raw error.
    #[test]
    fn a_port_already_listened_on_is_said_plainly() {
        let other = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut l = listener(other.local_addr().unwrap().port(), Ipv4Addr::LOCALHOST);
        l.tick();
        assert_eq!(l.local_addr(), None);
        let said = l.state().said();
        assert!(
            said.contains(
                "a recording (or another Icarus) is already listening for the phone on this port"
            ),
            "{said}"
        );
    }

    /// The socket is tied to the interface where the kernel allows it (an older one wants CAP_NET_RAW): asked back from
    /// the socket.
    #[test]
    fn the_socket_is_tied_to_the_interface() {
        let (l, _) = bound(Ipv4Addr::LOCALHOST);
        if !l.tied {
            return; // an older kernel without CAP_NET_RAW: bound to the address only, and said so
        }
        let fd = std::os::fd::AsRawFd::as_raw_fd(l.sock.as_ref().unwrap());
        let mut name = [0u8; libc::IFNAMSIZ];
        let mut len = name.len() as libc::socklen_t;
        // SAFETY: name and len live through the call, len giving name's size.
        let r = unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_BINDTODEVICE,
                name.as_mut_ptr().cast(),
                &mut len,
            )
        };
        assert_eq!(r, 0);
        assert_eq!(&name[..2], b"lo");
        assert!(bind_on("../x", Ipv4Addr::LOCALHOST, 0).is_err());
        assert!(bind_on("", Ipv4Addr::LOCALHOST, 0).is_err());
    }

    /// One phone connection at a time: while the one held is sending, a new one is closed; once it goes quiet, a new one
    /// replaces it; a connection that sends nothing valid for `idle` is dropped.
    #[test]
    fn one_phone_connection_at_a_time() {
        let (mut l, at) = bound(Ipv4Addr::LOCALHOST);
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

    /// NMEA lines only: `$` or `!`, printable, a checksum of exactly two hex digits that adds up when there is one.
    #[test]
    fn only_nmea_lines_are_read() {
        let good = super::super::sentence(
            "GPGGA,120000.00,0000.0000,N,00000.0000,E,1,09,0.9,10.0,M,0.0,M,,",
        );
        assert_eq!(
            nmea_line(format!("{good}\r").as_bytes()),
            Some(good.clone())
        );
        // "J" is 0x4A: lowercase hex digits are hex digits too
        assert_eq!(nmea_line(b"$J*4a"), Some("$J*4a".into()));
        assert_eq!(nmea_line(b"$J*4A"), Some("$J*4A".into()));
        assert_eq!(
            nmea_line(b"!AIVDM,1,1,,A,x,0"),
            Some("!AIVDM,1,1,,A,x,0".into())
        );
        assert_eq!(
            nmea_line(good.replace("10.0", "11.0").as_bytes()),
            None,
            "checksum"
        );
        // "$A*" with a checksum of 0x41 ('A'): a sign or a space before a single digit is no checksum
        assert_eq!(nmea_line(b"$A*41"), Some("$A*41".into()));
        for bad in [
            &b"$A*+41"[..],
            b"$A* 41",
            b"$A*+5",
            b"$A* 5",
            b"$A*41 ",
            b"$A*041",
            b"$A*4",
        ] {
            assert_eq!(nmea_line(bad), None, "{}", String::from_utf8_lossy(bad));
        }
        assert_eq!(nmea_line(b"GET / HTTP/1.1"), None);
        assert_eq!(nmea_line(b"$GP\x01GGA"), None);
        assert_eq!(
            nmea_line(format!("${}", "C".repeat(MAX_LINE)).as_bytes()),
            None
        );
    }

    /// This laptop on the tether: the interface address whose network holds the phone; only the phone itself is let in,
    /// never another address on its network (an iPhone hotspot's clients); a network too wide is refused. Made-up
    /// addresses (the iPhone tether's standard subnet, and documentation ranges).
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
            (h.addr, h.subnet().as_str(), h.phone),
            (
                Ipv4Addr::new(172, 20, 10, 2),
                "172.20.10.0/28",
                Ipv4Addr::new(172, 20, 10, 1)
            )
        );
        assert!(h.admits(IpAddr::V4(Ipv4Addr::new(172, 20, 10, 1))));
        assert!(h.admits("::ffff:172.20.10.1".parse().unwrap()));
        for other in [
            [172, 20, 10, 3],
            [172, 20, 10, 14],
            [172, 20, 10, 2],
            [198, 51, 100, 1],
        ] {
            assert!(!h.admits(IpAddr::V4(Ipv4Addr::from(other))), "{other:?}");
        }
        assert!(!h.admits("2001:db8::1".parse().unwrap()));
        assert!(here_in(&t, &[(Ipv4Addr::new(192, 0, 2, 5), 24)])
            .unwrap_err()
            .contains("no IPv4 address on the phone's network"));
        assert!(here_in(&t, &[(Ipv4Addr::new(172, 20, 10, 2), 8)])
            .unwrap_err()
            .contains("no phone tether's network"));
    }

    /// A routing table's text for the made-up routes given as (interface, gateway, metric), default routes all.
    fn route(rows: &[(&str, [u8; 4], u32)]) -> String {
        let mut t = String::from(
            "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n",
        );
        for (iface, gw, metric) in rows {
            t.push_str(&format!(
                "{iface}\t00000000\t{:08X}\t0003\t0\t0\t{metric}\t00000000\t0\t0\t0\n",
                u32::from_ne_bytes(*gw)
            ));
        }
        t
    }

    /// Only the iPhone's USB tether (ipheth) is listened on: a dock or USB Ethernet adapter on cdc_ether (or another
    /// tether driver `phone` takes) never is, even with a better metric.
    #[test]
    fn only_an_iphone_tether_is_listened_on() {
        let drivers = |i: &str| {
            match i {
                "eth1" => Some("ipheth"),
                "enx0" => Some("cdc_ether"),
                "usb0" => Some("rndis_host"),
                "enx1" => Some("cdc_ncm"),
                _ => None,
            }
            .map(str::to_string)
        };
        let dock = ("enx0", [192, 0, 2, 1], 50);
        let iphone = ("eth1", [172, 20, 10, 1], 100);
        let t = listen_tether_in(&route(&[dock, iphone]), &drivers).unwrap();
        assert_eq!((t.iface.as_str(), t.driver.as_str()), ("eth1", "ipheth"));
        for other in [
            dock,
            ("usb0", [192, 0, 2, 9], 100),
            ("enx1", [198, 51, 100, 1], 100),
        ] {
            let e = listen_tether_in(&route(&[other]), &drivers).unwrap_err();
            assert!(e.starts_with("no iPhone USB tether"), "{e}");
            // the outgoing phone source still takes it
            assert!(tether_in(&route(&[other]), &drivers).is_ok());
        }
    }
}
