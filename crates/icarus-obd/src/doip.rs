//! DoIP: diagnostics over Ethernet (ISO 13400-2, ICA-191), read-only. BMW's F and G series, newer VW and Audi, and
//! Volvo reach their modules this way: an Ethernet cable on the OBD port's spare pins, a gateway (the "DoIP entity") at
//! an IP address, and UDS requests carried in TCP messages to each module's 16-bit logical address.
//!
//! Written fresh from public descriptions of ISO 13400-2 (docs/REFERENCES.md names them); I have not read the standard's
//! own text, and nothing here has been tried on a vehicle yet. What is taken from them:
//! - every message starts with an 8-byte header: the protocol version, the same byte inverted, a 2-byte payload type and
//!   a 4-byte payload length, all big-endian;
//! - discovery is a vehicle identification request (type 0001, no payload) sent over UDP to port 13400; each entity
//!   answers with a vehicle announcement (0004): the VIN (17 bytes), its logical address (2), its EID and GID (6 each),
//!   "further action required" (1) and, from the 2012 edition, the VIN/GID sync status (1);
//! - diagnostics go over TCP to port 13400: a routing activation request (0005: the tester's logical address, the
//!   activation type, 4 reserved bytes) first, answered (0006) with both addresses and a response code (10: activated);
//! - a diagnostic message (8001) carries the source and target addresses and the UDS bytes; the entity acknowledges it
//!   (8002, code 00) or refuses it (8003, with a code: 03 unknown target address, 06 target unreachable...), and the
//!   module's answer comes back as an 8001 the other way;
//! - the entity may ask whether the tester is still there (alive check request, 0007); the tester answers with its
//!   address (0008);
//! - a header the receiver cannot take is answered with a generic negative acknowledgment (0000) and the socket closed.
//!
//! **Read-only, by construction.** Every request passes `uds::check_read_only` before a byte goes onto the socket, so a
//! write (2E), a routine (31), a session change (10) or a reset (11) is refused here, with nothing sent; under that,
//! `lock::changes_vehicle` and `lock::writes_allowed` hold as on every link. Discovery sends to the address given only:
//! a broadcast goes out only when asked for in so many words (`icarus doip find --broadcast`). Every length a message
//! gives is bounded (`MAX_PAYLOAD`) before anything is allocated for it.

use crate::elm::{Answer, ObdError, Protocol};
use crate::link::{Link, Reach};
use std::collections::BTreeSet;
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::time::{Duration, Instant};

/// The port DoIP uses for discovery (UDP) and diagnostics (TCP).
pub const PORT: u16 = 13400;

/// The tester's logical address unless another is set: the first of the range ISO 13400-2 gives external test
/// equipment (0E00-0FFF).
pub const TESTER: u16 = 0x0E00;

/// The longest payload Icarus takes (64 KiB). A UDS answer is far shorter; a header giving more is refused before
/// anything is allocated for it.
pub const MAX_PAYLOAD: usize = 64 * 1024;

/// The header's length.
pub const HEADER: usize = 8;

/// The protocol version Icarus sends on TCP (ISO 13400-2:2012).
const VERSION: u8 = 0x02;

/// The version a vehicle identification request carries: "any version", so an entity of any edition answers.
const ANY_VERSION: u8 = 0xFF;

/// The payload types Icarus sends or reads.
pub mod kind {
    /// Generic negative acknowledgment: the header could not be taken (1 byte: the reason).
    pub const GENERIC_NACK: u16 = 0x0000;
    /// Vehicle identification request (no payload).
    pub const IDENTIFY: u16 = 0x0001;
    /// Vehicle identification request with an EID (6 bytes).
    pub const IDENTIFY_EID: u16 = 0x0002;
    /// Vehicle identification request with a VIN (17 bytes).
    pub const IDENTIFY_VIN: u16 = 0x0003;
    /// Vehicle announcement, or the answer to an identification request.
    pub const ANNOUNCEMENT: u16 = 0x0004;
    /// Routing activation request.
    pub const ACTIVATE: u16 = 0x0005;
    /// Routing activation response.
    pub const ACTIVATED: u16 = 0x0006;
    /// Alive check request (no payload).
    pub const ALIVE: u16 = 0x0007;
    /// Alive check response (2 bytes: the tester's address).
    pub const ALIVE_ANSWER: u16 = 0x0008;
    /// Diagnostic message: source, target, UDS bytes.
    pub const DIAGNOSTIC: u16 = 0x8001;
    /// Diagnostic message positive acknowledgment.
    pub const DIAG_ACK: u16 = 0x8002;
    /// Diagnostic message negative acknowledgment.
    pub const DIAG_NACK: u16 = 0x8003;
}

/// A message's header, as read and checked (`read_header`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub version: u8,
    pub kind: u16,
    pub len: usize,
}

/// Why a header was refused, with the generic negative acknowledgment's code for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeaderError {
    /// The version and its inverse do not match, or the version is not one Icarus knows (code 00).
    Pattern,
    /// A payload longer than `MAX_PAYLOAD` (code 02, message too large).
    TooLarge(usize),
    /// A length that does not fit the payload type (code 04, invalid payload length).
    Length(u16, usize),
}

impl HeaderError {
    /// The code a generic negative acknowledgment carries for it.
    pub fn code(self) -> u8 {
        match self {
            HeaderError::Pattern => 0x00,
            HeaderError::TooLarge(_) => 0x02,
            HeaderError::Length(..) => 0x04,
        }
    }

    pub fn words(self) -> String {
        match self {
            HeaderError::Pattern => {
                "a DoIP header that does not add up (its version and the inverted copy differ, or a version Icarus \
                 does not know)"
                    .into()
            }
            HeaderError::TooLarge(n) => format!(
                "a DoIP message of {n} bytes, more than the {MAX_PAYLOAD} Icarus takes: refused unread"
            ),
            HeaderError::Length(k, n) => {
                format!("a DoIP message of type {k:04X} with a payload of {n} bytes, which that type cannot have")
            }
        }
    }
}

/// What a generic negative acknowledgment's code means.
pub fn generic_nack(code: u8) -> &'static str {
    match code {
        0x00 => "incorrect pattern format",
        0x01 => "unknown payload type",
        0x02 => "message too large",
        0x03 => "out of memory",
        0x04 => "invalid payload length",
        _ => "a reason ISO 13400-2 does not name",
    }
}

/// What a diagnostic message negative acknowledgment's code means.
pub fn diag_nack(code: u8) -> &'static str {
    match code {
        0x02 => "invalid source address (the tester's address is not the one activated)",
        0x03 => "unknown target address (no module there)",
        0x04 => "diagnostic message too large",
        0x05 => "out of memory",
        0x06 => "target unreachable (the module is asleep or off its bus)",
        0x07 => "unknown network",
        0x08 => "transport protocol error",
        _ => "a reason ISO 13400-2 does not name",
    }
}

/// What a routing activation response code means. 10 is the only one that lets diagnostics through.
pub fn activation_code(code: u8) -> &'static str {
    match code {
        0x00 => "denied: unknown source address (the gateway does not accept this tester address)",
        0x01 => "denied: every socket is registered and active (another tester is connected)",
        0x02 => "denied: a different source address is already activated on this connection",
        0x03 => "denied: this source address is already active on another connection",
        0x04 => "denied: authentication missing",
        0x05 => "denied: confirmation rejected",
        0x06 => "denied: unsupported activation type",
        0x07 => "denied: a secure (TLS) connection is required",
        0x10 => "activated",
        0x11 => "activated, but the vehicle wants a confirmation first",
        0xE0..=0xFE => "denied for a maker-specific reason",
        _ => "a code ISO 13400-2 reserves",
    }
}

/// One message: the header (`version`, `kind`, the payload's length) and the payload.
pub fn frame(version: u8, kind: u16, payload: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(HEADER + payload.len());
    v.push(version);
    v.push(!version);
    v.extend_from_slice(&kind.to_be_bytes());
    v.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    v.extend_from_slice(payload);
    v
}

/// The header at the start of `b` (8 bytes at least), checked before its payload is read: the version against its
/// inverse (editions 1 to 4, or "any" on an identification request), the length against `MAX_PAYLOAD`, and, for the
/// types Icarus reads, against what that type can hold.
pub fn read_header(b: &[u8; HEADER]) -> Result<Header, HeaderError> {
    let version = b[0];
    if b[1] != !version || !matches!(version, 0x01..=0x04 | ANY_VERSION) {
        return Err(HeaderError::Pattern);
    }
    let kind = u16::from_be_bytes([b[2], b[3]]);
    let len = u32::from_be_bytes([b[4], b[5], b[6], b[7]]) as usize;
    if len > MAX_PAYLOAD {
        return Err(HeaderError::TooLarge(len));
    }
    let fits = match kind {
        kind::GENERIC_NACK => len == 1,
        kind::IDENTIFY | kind::ALIVE => len == 0,
        kind::IDENTIFY_EID => len == 6,
        kind::IDENTIFY_VIN => len == 17,
        kind::ANNOUNCEMENT => len == 32 || len == 33,
        kind::ACTIVATE => len == 7 || len == 11,
        kind::ACTIVATED => len == 9 || len == 13,
        kind::ALIVE_ANSWER => len == 2,
        kind::DIAGNOSTIC => len >= 5,
        kind::DIAG_ACK | kind::DIAG_NACK => len >= 5,
        _ => true,
    };
    if !fits {
        return Err(HeaderError::Length(kind, len));
    }
    Ok(Header { version, kind, len })
}

/// A DoIP entity as it announced itself (`identify`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entity {
    /// The VIN as sent: empty when the entity has none yet (all 00 or FF).
    pub vin: String,
    /// Its logical address: where diagnostic messages to it go.
    pub address: u16,
    /// Its entity ID (often its MAC address) and group ID.
    pub eid: [u8; 6],
    pub gid: [u8; 6],
    /// "Further action required": 00 none, 10 a central security routing activation.
    pub further_action: u8,
    /// Whether the VIN and GID are in sync across the vehicle's entities (00 yes, 10 not yet), when sent.
    pub sync: Option<u8>,
    /// Where the answer came from.
    pub from: Option<SocketAddr>,
}

impl Entity {
    /// A vehicle announcement's payload, read. None when it is not 32 or 33 bytes.
    pub fn parse(p: &[u8]) -> Option<Entity> {
        if p.len() != 32 && p.len() != 33 {
            return None;
        }
        let raw = &p[..17];
        let vin = if raw.iter().all(|b| *b == 0 || *b == 0xFF) {
            String::new()
        } else {
            raw.iter()
                .map(|b| {
                    if b.is_ascii_graphic() {
                        *b as char
                    } else {
                        '?'
                    }
                })
                .collect()
        };
        let mut eid = [0u8; 6];
        let mut gid = [0u8; 6];
        eid.copy_from_slice(&p[19..25]);
        gid.copy_from_slice(&p[25..31]);
        Some(Entity {
            vin,
            address: u16::from_be_bytes([p[17], p[18]]),
            eid,
            gid,
            further_action: p[31],
            sync: p.get(32).copied(),
            from: None,
        })
    }

    /// Its announcement's payload (the simulated entity sends it).
    pub fn payload(&self) -> Vec<u8> {
        let mut v: Vec<u8> = self
            .vin
            .bytes()
            .chain(std::iter::repeat(0))
            .take(17)
            .collect();
        v.extend_from_slice(&self.address.to_be_bytes());
        v.extend_from_slice(&self.eid);
        v.extend_from_slice(&self.gid);
        v.push(self.further_action);
        v.extend(self.sync);
        v
    }

    /// In words, a line each: where it answered from, its address, the VIN, the IDs, and what it asks for.
    pub fn lines(&self) -> Vec<String> {
        let hex = |b: &[u8; 6]| {
            b.iter()
                .map(|x| format!("{x:02X}"))
                .collect::<Vec<_>>()
                .join(":")
        };
        let mut v = vec![format!(
            "DoIP entity {:04X}{}",
            self.address,
            self.from
                .map(|a| format!(" at {}", a.ip()))
                .unwrap_or_default()
        )];
        v.push(format!(
            "  VIN:      {}",
            if self.vin.is_empty() {
                "(not set yet)"
            } else {
                &self.vin
            }
        ));
        v.push(format!("  EID:      {}", hex(&self.eid)));
        v.push(format!("  GID:      {}", hex(&self.gid)));
        v.push(format!(
            "  Further:  {}",
            match self.further_action {
                0x00 => "no further action needed".to_string(),
                0x10 => "a central security routing activation is needed".to_string(),
                n => format!("{n:02X} (maker-specific)"),
            }
        ));
        if let Some(s) = self.sync {
            v.push(format!(
                "  Sync:     {}",
                match s {
                    0x00 => "VIN and GID in sync",
                    0x10 => "VIN and GID not yet in sync",
                    _ => "a value ISO 13400-2 reserves",
                }
            ));
        }
        v
    }
}

/// The address a `--broadcast` discovery goes to: every host on the local network, at the DoIP port.
pub fn broadcast() -> SocketAddr {
    SocketAddr::new(IpAddr::V4(Ipv4Addr::BROADCAST), PORT)
}

/// Asks for every DoIP entity at `to` (one address, or `broadcast()` with `broadcast` true, never otherwise) and gathers
/// their announcements for up to `wait`. Sent to one address, the first answer ends the wait. The socket sends from
/// this computer's loopback address when `to` is one, so a test never sends past this computer.
pub fn identify(to: SocketAddr, broadcast: bool, wait: Duration) -> io::Result<Vec<Entity>> {
    if to.ip().is_multicast() || (to.ip() == IpAddr::V4(Ipv4Addr::BROADCAST) && !broadcast) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a broadcast goes out only with --broadcast",
        ));
    }
    let from: SocketAddr = match to.ip() {
        IpAddr::V4(a) if a.is_loopback() => (Ipv4Addr::LOCALHOST, 0).into(),
        IpAddr::V4(_) => (Ipv4Addr::UNSPECIFIED, 0).into(),
        IpAddr::V6(a) if a.is_loopback() => (Ipv6Addr::LOCALHOST, 0).into(),
        IpAddr::V6(_) => (Ipv6Addr::UNSPECIFIED, 0).into(),
    };
    let sock = UdpSocket::bind(from)?;
    sock.set_broadcast(broadcast)?;
    sock.send_to(&frame(ANY_VERSION, kind::IDENTIFY, &[]), to)?;
    let deadline = Instant::now() + wait;
    let mut found: Vec<Entity> = Vec::new();
    let mut buf = [0u8; 1500];
    loop {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        sock.set_read_timeout(Some(deadline - now))?;
        let (n, src) = match sock.recv_from(&mut buf) {
            Ok(x) => x,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                break
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if n < HEADER {
            continue;
        }
        let mut head = [0u8; HEADER];
        head.copy_from_slice(&buf[..HEADER]);
        let Ok(h) = read_header(&head) else {
            continue;
        };
        if h.kind != kind::ANNOUNCEMENT || n < HEADER + h.len {
            continue;
        }
        if let Some(mut e) = Entity::parse(&buf[HEADER..HEADER + h.len]) {
            e.from = Some(src);
            if !found
                .iter()
                .any(|f| f.address == e.address && f.eid == e.eid && f.from == e.from)
            {
                found.push(e);
            }
            if !broadcast {
                break;
            }
        }
    }
    Ok(found)
}

/// A DoIP vehicle as written after `doip:`: `HOST[:PORT][#TARGET]`. HOST is a name or an address (an IPv6 one in
/// brackets, `[fd00::1]:13400`), PORT 13400 unless given, TARGET the module's logical address in hex (the entity's own,
/// from its routing activation, unless given).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spec {
    pub host: String,
    pub port: u16,
    pub target: Option<u16>,
}

impl Spec {
    pub fn parse(s: &str) -> Result<Spec, String> {
        let usage = "doip: needs the vehicle's address, e.g. doip:192.0.2.10, doip:192.0.2.10:13400 or doip:192.0.2.10#0010";
        let (rest, target) = match s.split_once('#') {
            None => (s, None),
            Some((r, t)) => {
                let t = t.trim_start_matches("0x");
                if t.is_empty() || t.len() > 4 || !t.chars().all(|c| c.is_ascii_hexdigit()) {
                    return Err(format!(
                        "doip: the target {t:?} is not a logical address in hex (one to four digits, e.g. #0010)"
                    ));
                }
                (
                    r,
                    Some(u16::from_str_radix(t, 16).map_err(|e| e.to_string())?),
                )
            }
        };
        let (host, port) = if let Some(v6) = rest.strip_prefix('[') {
            let (h, after) = v6.split_once(']').ok_or(usage)?;
            match after {
                "" => (h, None),
                p => (h, Some(p.strip_prefix(':').ok_or(usage)?)),
            }
        } else {
            match rest.split_once(':') {
                None => (rest, None),
                Some((h, p)) => (h, Some(p)),
            }
        };
        if host.is_empty()
            || !host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':'))
        {
            return Err(usage.into());
        }
        let port = match port {
            None => PORT,
            Some(p) => p
                .parse::<u16>()
                .ok()
                .filter(|p| *p != 0)
                .ok_or_else(|| format!("doip: bad port {p:?}"))?,
        };
        Ok(Spec {
            host: host.to_string(),
            port,
            target,
        })
    }

    /// The address to connect to, as `ToSocketAddrs` takes it.
    pub fn addr(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }
}

/// A tester logical address as written (hex, `0E00` or `0x0E00`): any but 0000 and FFFF.
pub fn parse_tester(s: &str) -> Result<u16, String> {
    let t = s.trim().trim_start_matches("0x");
    u16::from_str_radix(t, 16)
        .ok()
        .filter(|a| *a != 0 && *a != 0xFFFF && !t.is_empty() && t.len() <= 4)
        .ok_or_else(|| {
            format!("{s:?} is not a tester logical address (hex, e.g. 0E00; ISO 13400-2 gives testers 0E00-0FFF)")
        })
}

/// How long the link waits for each step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timing {
    /// For the TCP connection to be taken.
    pub connect: Duration,
    /// For the routing activation response (ISO 13400-2's A_DoIP_Ctrl, 2 s).
    pub control: Duration,
    /// For a diagnostic message's acknowledgment (A_DoIP_Diagnostic_Message, 2 s).
    pub ack: Duration,
    /// For the module's answer after the acknowledgment.
    pub answer: Duration,
    /// How much longer a module that said "response pending" (7F xx 78) may take each time (ISO 14229's P2*, 5 s).
    pub pending: Duration,
    /// The most "response pending" answers waited through for one request.
    pub most_pending: usize,
}

impl Default for Timing {
    fn default() -> Timing {
        Timing {
            connect: crate::port::TCP_LIMIT,
            control: Duration::from_secs(2),
            ack: Duration::from_secs(2),
            answer: Duration::from_secs(2),
            pending: Duration::from_secs(5),
            most_pending: 20,
        }
    }
}

/// Bytes as hex, for messages.
fn hex(b: &[u8]) -> String {
    b.iter()
        .map(|x| format!("{x:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// A vehicle reached over DoIP, as a `Link`: routing activated once at connect, then each request a diagnostic message
/// to one module's logical address. A broadcast (`request`) goes to the target the adapter names, or the entity itself;
/// `request_to` goes to its `tx` taken as a logical address (`rx` is not used: the answer says who sent it).
pub struct DoipLink {
    stream: TcpStream,
    /// What has come in and is not yet a whole message.
    inbox: Vec<u8>,
    tester: u16,
    entity: u16,
    target: u16,
    peer: SocketAddr,
    timing: Timing,
    /// Why the connection is no longer used (a header it could not take, the entity closing it).
    broken: Option<String>,
    /// Notes for `take_dropped`, each once a connection.
    notes: Vec<String>,
    seen: BTreeSet<String>,
    /// How many alive checks the entity asked and were answered.
    alive_answered: usize,
}

impl DoipLink {
    /// Connects to the entity `spec` names and activates routing for `tester`, with the usual waits.
    pub fn connect(spec: &Spec, tester: u16) -> Result<DoipLink, String> {
        DoipLink::connect_with(spec, tester, Timing::default())
    }

    /// `connect`, waiting as `timing` says. A routing activation the entity refuses is said in words, with its code.
    pub fn connect_with(spec: &Spec, tester: u16, timing: Timing) -> Result<DoipLink, String> {
        let addr = spec.addr();
        let addrs: Vec<SocketAddr> = addr
            .to_socket_addrs()
            .map_err(|e| format!("{addr}: {e}"))?
            .collect();
        let mut last = None;
        let mut stream = None;
        for a in &addrs {
            match TcpStream::connect_timeout(a, timing.connect) {
                Ok(s) => {
                    stream = Some(s);
                    break;
                }
                Err(e) => last = Some(e),
            }
        }
        let Some(stream) = stream else {
            return Err(format!(
                "could not reach a DoIP entity at {addr} ({}): is the Ethernet cable in, and this computer on the \
                 vehicle's network (an address in the same range as the gateway's)?",
                last.map(|e| e.to_string())
                    .unwrap_or_else(|| "it names no address".into())
            ));
        };
        stream.set_nodelay(true).map_err(|e| e.to_string())?;
        let peer = stream.peer_addr().map_err(|e| e.to_string())?;
        let mut link = DoipLink {
            stream,
            inbox: Vec::new(),
            tester,
            entity: 0,
            target: 0,
            peer,
            timing,
            broken: None,
            notes: Vec::new(),
            seen: BTreeSet::new(),
            alive_answered: 0,
        };
        link.entity = link.activate().map_err(|e| format!("{addr}: {e}"))?;
        link.target = spec.target.unwrap_or(link.entity);
        Ok(link)
    }

    /// The entity's logical address, from its routing activation response.
    pub fn entity(&self) -> u16 {
        self.entity
    }

    /// Where a broadcast (`request`) goes.
    pub fn target(&self) -> u16 {
        self.target
    }

    /// This tester's logical address.
    pub fn tester(&self) -> u16 {
        self.tester
    }

    /// How many alive checks the entity asked and were answered.
    pub fn alive_answered(&self) -> usize {
        self.alive_answered
    }

    /// Routing activation (default type, 00): the entity's address when it answers 10; its refusal in words else.
    fn activate(&mut self) -> Result<u16, String> {
        let mut p = self.tester.to_be_bytes().to_vec();
        p.extend_from_slice(&[0x00, 0, 0, 0, 0]);
        self.send(kind::ACTIVATE, &p).map_err(|e| e.to_string())?;
        let deadline = Instant::now() + self.timing.control;
        loop {
            let Some((k, p)) = self.next(deadline).map_err(|e| e.to_string())? else {
                return Err(format!(
                    "the DoIP entity did not answer the routing activation in {:.0} s",
                    self.timing.control.as_secs_f64()
                ));
            };
            if k != kind::ACTIVATED {
                continue;
            }
            let entity = u16::from_be_bytes([p[2], p[3]]);
            let code = p[4];
            return match code {
                0x10 => Ok(entity),
                _ => Err(format!(
                    "the DoIP entity {entity:04X} refused routing activation for tester {:04X}: {} (code {code:02X}); \
                     nothing was sent to the vehicle",
                    self.tester,
                    activation_code(code)
                )),
            };
        }
    }

    /// Sends one message.
    fn send(&mut self, kind: u16, payload: &[u8]) -> Result<(), ObdError> {
        if let Some(why) = &self.broken {
            return Err(ObdError::Adapter(why.clone()));
        }
        self.stream.write_all(&frame(VERSION, kind, payload))?;
        Ok(())
    }

    /// Stops using the connection, for `why`: closed, and every later request refused with it.
    fn break_off(&mut self, why: String) -> ObdError {
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
        self.broken = Some(why.clone());
        ObdError::Garbled(why)
    }

    /// The next whole message from the entity by `deadline` (None when none came), as (payload type, payload). Alive
    /// checks are answered here and not handed on; a generic negative acknowledgment ends with its reason; a header that
    /// cannot be taken is refused (a generic negative acknowledgment back, the connection closed) before its payload is
    /// read.
    fn next(&mut self, deadline: Instant) -> Result<Option<(u16, Vec<u8>)>, ObdError> {
        if let Some(why) = &self.broken {
            return Err(ObdError::Adapter(why.clone()));
        }
        loop {
            if self.inbox.len() >= HEADER {
                let mut head = [0u8; HEADER];
                head.copy_from_slice(&self.inbox[..HEADER]);
                let h = match read_header(&head) {
                    Ok(h) => h,
                    Err(e) => {
                        let _ =
                            self.stream
                                .write_all(&frame(VERSION, kind::GENERIC_NACK, &[e.code()]));
                        return Err(self.break_off(format!(
                            "the DoIP entity sent {}; Icarus closed the connection",
                            e.words()
                        )));
                    }
                };
                if self.inbox.len() >= HEADER + h.len {
                    let p = self.inbox[HEADER..HEADER + h.len].to_vec();
                    self.inbox.drain(..HEADER + h.len);
                    match h.kind {
                        kind::ALIVE => {
                            let me = self.tester.to_be_bytes();
                            self.send(kind::ALIVE_ANSWER, &me)?;
                            self.alive_answered += 1;
                            continue;
                        }
                        kind::GENERIC_NACK => {
                            return Err(self.break_off(format!(
                                "the DoIP entity refused a message from Icarus: {} (code {:02X})",
                                generic_nack(p[0]),
                                p[0]
                            )))
                        }
                        k => return Ok(Some((k, p))),
                    }
                }
            }
            let now = Instant::now();
            if now >= deadline {
                return Ok(None);
            }
            self.stream.set_read_timeout(Some(deadline - now))?;
            let mut chunk = [0u8; 4096];
            match self.stream.read(&mut chunk) {
                Ok(0) => {
                    return Err(self.break_off(
                        "the DoIP entity closed the connection (the ignition went off, or another tester took it)"
                            .into(),
                    ))
                }
                Ok(n) => self.inbox.extend_from_slice(&chunk[..n]),
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                    return Ok(None)
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(ObdError::Io(e)),
            }
        }
    }

    /// Notes `why` once a connection, for `take_dropped`.
    fn note(&mut self, why: String) {
        if self.seen.insert(why.clone()) {
            self.notes.push(why);
        }
    }

    /// The checks every request passes before anything is sent: a connection still in use, a read
    /// (`uds::check_read_only`: DoIP is read-only for now), and, under that, the floor every link holds
    /// (`lock::changes_vehicle`, `lock::writes_allowed`).
    fn guard(&mut self, data: &[u8]) -> Result<(), ObdError> {
        if let Some(why) = &self.broken {
            return Err(ObdError::Adapter(why.clone()));
        }
        crate::uds::check_read_only(data)?;
        if crate::lock::changes_vehicle(data) {
            crate::lock::writes_allowed(self).map_err(ObdError::ReadOnly)?;
        }
        if data.len() > MAX_PAYLOAD - 4 {
            return Err(ObdError::Adapter(format!(
                "a request of {} bytes is more than a DoIP message Icarus sends",
                data.len()
            )));
        }
        Ok(())
    }

    /// One request to the module at `target`: sent after `guard`, its acknowledgment waited for, then its answer,
    /// "response pending" waited through. An answer to another service (a late one, to an earlier request) is passed
    /// over. A module that is not there (unknown target, unreachable) is no answer, noted once.
    fn diag(&mut self, target: u16, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        self.guard(data)?;
        let mut p = self.tester.to_be_bytes().to_vec();
        p.extend_from_slice(&target.to_be_bytes());
        p.extend_from_slice(data);
        self.send(kind::DIAGNOSTIC, &p)?;
        let from_module = |p: &[u8], me: u16| {
            u16::from_be_bytes([p[0], p[1]]) == target && u16::from_be_bytes([p[2], p[3]]) == me
        };
        let answers_this = |d: &[u8]| match d {
            [0x7F, sid, ..] => *sid == data[0],
            [sid, ..] => *sid == data[0].wrapping_add(0x40),
            [] => false,
        };
        // the acknowledgment (or, from an entity that sends none, the answer itself)
        let mut early: Option<Vec<u8>> = None;
        let deadline = Instant::now() + self.timing.ack;
        loop {
            let Some((k, p)) = self.next(deadline)? else {
                return Err(ObdError::Adapter(format!(
                    "the DoIP entity did not acknowledge {} to {target:04X} in {:.0} s",
                    hex(data),
                    self.timing.ack.as_secs_f64()
                )));
            };
            match k {
                kind::DIAG_ACK if from_module(&p, self.tester) => break,
                kind::DIAG_NACK if from_module(&p, self.tester) => {
                    let code = p[4];
                    let why = format!(
                        "the DoIP entity did not pass {} on to {target:04X}: {} (code {code:02X})",
                        hex(data),
                        diag_nack(code)
                    );
                    return match code {
                        0x03 | 0x06 => {
                            self.note(format!("{target:04X}: {}", diag_nack(code)));
                            Err(ObdError::NoData)
                        }
                        _ => Err(ObdError::Adapter(why)),
                    };
                }
                kind::DIAGNOSTIC if from_module(&p, self.tester) && answers_this(&p[4..]) => {
                    early = Some(p[4..].to_vec());
                    break;
                }
                _ => {}
            }
        }
        let mut pending = 0;
        let mut deadline = Instant::now() + self.timing.answer;
        loop {
            let msg = match early.take() {
                Some(m) => m,
                None => {
                    let Some((k, p)) = self.next(deadline)? else {
                        return Err(ObdError::NoData);
                    };
                    if k != kind::DIAGNOSTIC || !from_module(&p, self.tester) {
                        continue;
                    }
                    p[4..].to_vec()
                }
            };
            if !answers_this(&msg) {
                continue;
            }
            if msg.len() >= 3 && msg[0] == 0x7F && msg[2] == 0x78 {
                pending += 1;
                if pending > self.timing.most_pending {
                    return Err(ObdError::Adapter(format!(
                        "{target:04X} said \"response pending\" {pending} times to {} and never answered",
                        hex(data)
                    )));
                }
                deadline = Instant::now() + self.timing.pending;
                continue;
            }
            return Ok(vec![Answer {
                from: format!("{target:04X}"),
                data: msg,
            }]);
        }
    }
}

impl Link for DoipLink {
    /// To the target the adapter names (`#TARGET`), or the entity itself.
    fn request(&mut self, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        let t = self.target;
        self.diag(t, data)
    }

    /// To the module at logical address `tx`.
    fn request_to(&mut self, tx: u32, _rx: u32, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        let Ok(t) = u16::try_from(tx) else {
            return Err(ObdError::Adapter(format!(
                "{tx:X} is not a DoIP logical address (16 bits, e.g. 0010)"
            )));
        };
        self.diag(t, data)
    }

    fn protocol(&self) -> Protocol {
        Protocol::DoIp
    }

    fn adapter(&self) -> String {
        format!(
            "DoIP entity {:04X} at {} (tester {:04X})",
            self.entity, self.peer, self.tester
        )
    }

    /// DoIP carries no reading of the battery.
    fn voltage(&mut self) -> Option<f64> {
        None
    }

    /// Any 16-bit logical address: counted as both widths so `ModuleAddr::unreachable` lets one through.
    fn reach(&self) -> Reach {
        Reach {
            can11: true,
            can29: true,
            ms_can: false,
        }
    }

    fn take_dropped(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notes)
    }

    fn doip_target(&self) -> Option<u16> {
        Some(self.target)
    }
}

/// A simulated DoIP entity on this computer's loopback address, for the tests: it answers vehicle identification on
/// UDP and routing activation and diagnostic messages on TCP, both at ports the system picks (the same number when it
/// can have it). Its module answers `22 F190` with a made-up VIN, `19 02` with one stored code and `3E 00`, and refuses
/// everything else. Every diagnostic message that reaches it is kept (`Entity::log`), so a test can say what was sent.
pub mod sim {
    use super::{frame, kind, read_header, HEADER, VERSION};
    use std::io::{self, Read, Write};
    use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread::JoinHandle;
    use std::time::Duration;

    /// The simulated entity's VIN: made up (the I makes it no real VIN).
    pub const VIN: &str = "WBAICARUSDOIP0001";

    /// Its stored code: P0171 (system too lean, bank 1), failure type 00, status 09 (failing now, confirmed).
    pub const CODE: [u8; 4] = [0x01, 0x71, 0x00, 0x09];

    /// How the simulated entity behaves.
    #[derive(Clone, Debug)]
    pub struct Setup {
        pub vin: String,
        /// Its logical address (BMW's gateway sits at 0010).
        pub address: u16,
        pub eid: [u8; 6],
        pub gid: [u8; 6],
        /// The routing activation response code it gives (10: activated).
        pub activation: u8,
        /// How many "response pending" (7F xx 78) it sends before each answer.
        pub pending: usize,
        /// An alive check sent before each answer (and the tester's response waited for).
        pub alive_check: bool,
        /// Sent in place of each answer: raw bytes (a malformed or oversized header).
        pub raw_answer: Option<Vec<u8>>,
    }

    impl Default for Setup {
        fn default() -> Setup {
            Setup {
                vin: VIN.into(),
                address: 0x0010,
                // documentation-style IDs, locally administered: no real device's
                eid: [0x02, 0x00, 0x5E, 0x00, 0x53, 0x01],
                gid: [0x02, 0x00, 0x5E, 0x00, 0x53, 0x00],
                activation: 0x10,
                pending: 0,
                alive_check: false,
                raw_answer: None,
            }
        }
    }

    /// What reached the simulated entity.
    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    pub struct Log {
        pub identifications: usize,
        /// Each routing activation's tester address.
        pub activations: Vec<u16>,
        /// Each diagnostic message: (target, UDS bytes).
        pub requests: Vec<(u16, Vec<u8>)>,
        /// Each alive check response's tester address.
        pub alive_answers: Vec<u16>,
    }

    /// The simulated entity, running until dropped.
    pub struct Entity {
        udp: SocketAddr,
        tcp: SocketAddr,
        stop: Arc<AtomicBool>,
        log: Arc<Mutex<Log>>,
        threads: Vec<JoinHandle<()>>,
    }

    impl Entity {
        /// Starts it on 127.0.0.1.
        pub fn start(setup: Setup) -> io::Result<Entity> {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
            let tcp = listener.local_addr()?;
            let udp_sock = UdpSocket::bind((Ipv4Addr::LOCALHOST, tcp.port()))
                .or_else(|_| UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)))?;
            let udp = udp_sock.local_addr()?;
            let stop = Arc::new(AtomicBool::new(false));
            let log = Arc::new(Mutex::new(Log::default()));
            let mut threads = Vec::new();
            {
                let (stop, log, setup) = (stop.clone(), log.clone(), setup.clone());
                udp_sock.set_read_timeout(Some(Duration::from_millis(20)))?;
                threads.push(std::thread::spawn(move || {
                    serve_udp(udp_sock, &setup, &stop, &log)
                }));
            }
            {
                let (stop, log) = (stop.clone(), log.clone());
                listener.set_nonblocking(true)?;
                threads.push(std::thread::spawn(move || {
                    while !stop.load(Ordering::SeqCst) {
                        match listener.accept() {
                            Ok((s, _)) => {
                                let _ = serve_tcp(s, &setup, &stop, &log);
                            }
                            Err(_) => std::thread::sleep(Duration::from_millis(5)),
                        }
                    }
                }));
            }
            Ok(Entity {
                udp,
                tcp,
                stop,
                log,
                threads,
            })
        }

        /// Where it answers identification requests.
        pub fn udp(&self) -> SocketAddr {
            self.udp
        }

        /// Where it takes connections.
        pub fn tcp(&self) -> SocketAddr {
            self.tcp
        }

        /// What reached it so far.
        pub fn log(&self) -> Log {
            self.log.lock().map(|l| l.clone()).unwrap_or_default()
        }
    }

    impl Drop for Entity {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            for t in self.threads.drain(..) {
                let _ = t.join();
            }
        }
    }

    fn serve_udp(sock: UdpSocket, setup: &Setup, stop: &AtomicBool, log: &Mutex<Log>) {
        let me = super::Entity {
            vin: setup.vin.clone(),
            address: setup.address,
            eid: setup.eid,
            gid: setup.gid,
            further_action: 0,
            sync: Some(0),
            from: None,
        };
        let mut buf = [0u8; 1500];
        while !stop.load(Ordering::SeqCst) {
            let Ok((n, from)) = sock.recv_from(&mut buf) else {
                continue;
            };
            if n < HEADER {
                continue;
            }
            let mut head = [0u8; HEADER];
            head.copy_from_slice(&buf[..HEADER]);
            if read_header(&head).is_ok_and(|h| h.kind == kind::IDENTIFY) {
                if let Ok(mut l) = log.lock() {
                    l.identifications += 1;
                }
                let _ = sock.send_to(&frame(VERSION, kind::ANNOUNCEMENT, &me.payload()), from);
            }
        }
    }

    /// The next whole message on `s` (None when it closed or the entity is stopping).
    fn next(s: &mut TcpStream, inbox: &mut Vec<u8>, stop: &AtomicBool) -> Option<(u16, Vec<u8>)> {
        loop {
            if inbox.len() >= HEADER {
                let mut head = [0u8; HEADER];
                head.copy_from_slice(&inbox[..HEADER]);
                let h = read_header(&head).ok()?;
                if inbox.len() >= HEADER + h.len {
                    let p = inbox[HEADER..HEADER + h.len].to_vec();
                    inbox.drain(..HEADER + h.len);
                    return Some((h.kind, p));
                }
            }
            if stop.load(Ordering::SeqCst) {
                return None;
            }
            let mut chunk = [0u8; 4096];
            match s.read(&mut chunk) {
                Ok(0) => return None,
                Ok(n) => inbox.extend_from_slice(&chunk[..n]),
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) => {}
                Err(_) => return None,
            }
        }
    }

    /// The module's answer to `req`.
    fn answer(req: &[u8]) -> Vec<u8> {
        match req {
            [0x22, 0xF1, 0x90] => [&[0x62, 0xF1, 0x90][..], VIN.as_bytes()].concat(),
            [0x19, 0x02, _] => [&[0x59, 0x02, 0xFF][..], &CODE[..]].concat(),
            [0x3E, 0x00] => vec![0x7E, 0x00],
            [0x22, ..] => vec![0x7F, 0x22, 0x31],
            [sid, ..] => vec![0x7F, *sid, 0x11],
            [] => vec![0x7F, 0x00, 0x13],
        }
    }

    fn serve_tcp(
        mut s: TcpStream,
        setup: &Setup,
        stop: &AtomicBool,
        log: &Mutex<Log>,
    ) -> io::Result<()> {
        s.set_nonblocking(false)?;
        s.set_read_timeout(Some(Duration::from_millis(20)))?;
        let mut inbox = Vec::new();
        let mut tester: Option<u16> = None;
        while let Some((k, p)) = next(&mut s, &mut inbox, stop) {
            match k {
                kind::ACTIVATE => {
                    let t = u16::from_be_bytes([p[0], p[1]]);
                    if let Ok(mut l) = log.lock() {
                        l.activations.push(t);
                    }
                    let mut r = t.to_be_bytes().to_vec();
                    r.extend_from_slice(&setup.address.to_be_bytes());
                    r.extend_from_slice(&[setup.activation, 0, 0, 0, 0]);
                    s.write_all(&frame(VERSION, kind::ACTIVATED, &r))?;
                    if setup.activation != 0x10 {
                        return Ok(());
                    }
                    tester = Some(t);
                }
                kind::ALIVE_ANSWER => {
                    if let Ok(mut l) = log.lock() {
                        l.alive_answers.push(u16::from_be_bytes([p[0], p[1]]));
                    }
                }
                kind::DIAGNOSTIC => {
                    let (src, target) = (
                        u16::from_be_bytes([p[0], p[1]]),
                        u16::from_be_bytes([p[2], p[3]]),
                    );
                    let req = p[4..].to_vec();
                    if let Ok(mut l) = log.lock() {
                        l.requests.push((target, req.clone()));
                    }
                    let back = |code: u8| {
                        let mut r = target.to_be_bytes().to_vec();
                        r.extend_from_slice(&src.to_be_bytes());
                        r.push(code);
                        r
                    };
                    if tester != Some(src) {
                        s.write_all(&frame(VERSION, kind::DIAG_NACK, &back(0x02)))?;
                        continue;
                    }
                    if target != setup.address {
                        s.write_all(&frame(VERSION, kind::DIAG_NACK, &back(0x03)))?;
                        continue;
                    }
                    s.write_all(&frame(VERSION, kind::DIAG_ACK, &back(0x00)))?;
                    if let Some(raw) = &setup.raw_answer {
                        s.write_all(raw)?;
                        continue;
                    }
                    if setup.alive_check {
                        s.write_all(&frame(VERSION, kind::ALIVE, &[]))?;
                    }
                    let message = |uds: &[u8]| {
                        let mut r = target.to_be_bytes().to_vec();
                        r.extend_from_slice(&src.to_be_bytes());
                        r.extend_from_slice(uds);
                        frame(VERSION, kind::DIAGNOSTIC, &r)
                    };
                    for _ in 0..setup.pending {
                        s.write_all(&message(&[0x7F, req.first().copied().unwrap_or(0), 0x78]))?;
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    s.write_all(&message(&answer(&req)))?;
                }
                _ => {}
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::sim::{self, Setup};
    use super::*;

    /// Short waits, so a test that expects silence does not sit out the real ones.
    fn quick() -> Timing {
        Timing {
            connect: Duration::from_secs(2),
            control: Duration::from_millis(500),
            ack: Duration::from_millis(500),
            answer: Duration::from_millis(500),
            pending: Duration::from_millis(500),
            most_pending: 5,
        }
    }

    fn spec_of(e: &sim::Entity) -> Spec {
        Spec::parse(&format!("127.0.0.1:{}", e.tcp().port())).unwrap()
    }

    #[test]
    fn headers_are_checked_before_their_payload_is_read() {
        let ok = frame(0x02, kind::DIAGNOSTIC, &[0x0E, 0x00, 0x00, 0x10, 0x22]);
        let head: [u8; HEADER] = ok[..HEADER].try_into().unwrap();
        assert_eq!(
            read_header(&head),
            Ok(Header {
                version: 2,
                kind: kind::DIAGNOSTIC,
                len: 5
            })
        );
        // the inverse does not match
        assert_eq!(
            read_header(&[0x02, 0xFC, 0x80, 0x01, 0, 0, 0, 5]),
            Err(HeaderError::Pattern)
        );
        // a version no edition has
        assert_eq!(
            read_header(&[0x09, 0xF6, 0x80, 0x01, 0, 0, 0, 5]),
            Err(HeaderError::Pattern)
        );
        // past 64 KiB: refused by its length alone
        assert_eq!(
            read_header(&[0x02, 0xFD, 0x80, 0x01, 0x7F, 0xFF, 0xFF, 0xFF]),
            Err(HeaderError::TooLarge(0x7FFF_FFFF))
        );
        assert_eq!(
            read_header(&[0x02, 0xFD, 0x80, 0x01, 0x00, 0x01, 0x00, 0x01]).map(|h| h.len),
            Err(HeaderError::TooLarge(MAX_PAYLOAD + 1))
        );
        // a length the type cannot have: an alive check response is two bytes
        assert_eq!(
            read_header(&[0x02, 0xFD, 0x00, 0x08, 0, 0, 0, 7]),
            Err(HeaderError::Length(kind::ALIVE_ANSWER, 7))
        );
        assert_eq!(HeaderError::TooLarge(1).code(), 0x02);
    }

    #[test]
    fn adapter_specs() {
        assert_eq!(
            Spec::parse("192.0.2.10").unwrap(),
            Spec {
                host: "192.0.2.10".into(),
                port: PORT,
                target: None
            }
        );
        let s = Spec::parse("192.0.2.10:13401#12").unwrap();
        assert_eq!((s.port, s.target), (13401, Some(0x0012)));
        assert_eq!(s.addr(), "192.0.2.10:13401");
        let v6 = Spec::parse("[2001:db8::1]:13400#0x0010").unwrap();
        assert_eq!(v6.host, "2001:db8::1");
        assert_eq!(v6.addr(), "[2001:db8::1]:13400");
        for bad in [
            "",
            ":13400",
            "192.0.2.10:0",
            "192.0.2.10:x",
            "192.0.2.10#",
            "192.0.2.10#12345",
            "a b",
            "[::1",
        ] {
            assert!(Spec::parse(bad).is_err(), "{bad:?}");
        }
        assert_eq!(parse_tester("0E00"), Ok(0x0E00));
        assert_eq!(parse_tester("0x0F12"), Ok(0x0F12));
        assert!(
            parse_tester("0000").is_err()
                && parse_tester("FFFF").is_err()
                && parse_tester("12345").is_err()
        );
    }

    #[test]
    fn announcements_read_and_written() {
        let e = super::Entity {
            vin: sim::VIN.into(),
            address: 0x0010,
            eid: [1, 2, 3, 4, 5, 6],
            gid: [6, 5, 4, 3, 2, 1],
            further_action: 0,
            sync: Some(0),
            from: None,
        };
        let p = e.payload();
        assert_eq!(p.len(), 33);
        assert_eq!(super::Entity::parse(&p), Some(e.clone()));
        // the 2010 edition has no sync byte; a VIN not set yet is all FF
        let mut old = p[..32].to_vec();
        old[..17].fill(0xFF);
        let o = super::Entity::parse(&old).unwrap();
        assert_eq!((o.vin.as_str(), o.sync), ("", None));
        assert!(o.lines().iter().any(|l| l.contains("(not set yet)")));
        assert!(super::Entity::parse(&p[..20]).is_none());
    }

    /// Discovery to one address, routing activation, then the VIN (22 F190) and the codes (19 02) through the link.
    #[test]
    fn discovery_activation_and_reads() {
        let e = sim::Entity::start(Setup::default()).unwrap();
        let found = identify(e.udp(), false, Duration::from_secs(2)).unwrap();
        assert_eq!(found.len(), 1);
        let f = &found[0];
        assert_eq!((f.vin.as_str(), f.address), (sim::VIN, 0x0010));
        assert_eq!(f.eid, Setup::default().eid);
        assert_eq!(f.gid, Setup::default().gid);
        assert_eq!(
            f.from.map(|a| a.ip()),
            Some(IpAddr::V4(Ipv4Addr::LOCALHOST))
        );

        let mut link = DoipLink::connect_with(&spec_of(&e), TESTER, quick()).unwrap();
        assert_eq!(
            (link.entity(), link.target(), link.tester()),
            (0x0010, 0x0010, 0x0E00)
        );
        assert_eq!(e.log().activations, vec![0x0E00]);
        assert_eq!(link.protocol(), Protocol::DoIp);
        assert!(link.adapter().contains("DoIP entity 0010"));

        let a = link.request(&[0x22, 0xF1, 0x90]).unwrap();
        assert_eq!(a[0].from, "0010");
        assert_eq!(&a[0].data[3..], sim::VIN.as_bytes());
        // the VIN as every command reads it
        assert_eq!(
            crate::j1979::vin(&mut link).unwrap().as_deref(),
            Some(sim::VIN)
        );
        // a module's codes, as obd module and obd codes read them
        let codes = crate::uds::module_dtcs(&mut link, 0x10, 0x18)
            .unwrap()
            .unwrap();
        assert_eq!(codes.codes.len(), 1);
        assert_eq!(codes.codes[0].code, "P0171");
        assert!(crate::uds::present(&mut link, 0x10, 0x18).unwrap());
        // a module that is not there is no answer, said once
        assert!(matches!(
            link.request_to(0x40, 0, &[0x22, 0xF1, 0x90]),
            Err(ObdError::NoData)
        ));
        assert!(matches!(
            link.request_to(0x40, 0, &[0x22, 0xF1, 0x90]),
            Err(ObdError::NoData)
        ));
        let notes = link.take_dropped();
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].contains("unknown target address"));
        assert!(link.request_to(0x1_0000, 0, &[0x3E, 0x00]).is_err());
    }

    /// A tester address set by hand, and a target named in the adapter.
    #[test]
    fn tester_and_target_as_given() {
        let e = sim::Entity::start(Setup::default()).unwrap();
        let mut s = spec_of(&e);
        s.target = Some(0x0010);
        let mut link = DoipLink::connect_with(&s, 0x0F01, quick()).unwrap();
        assert_eq!(e.log().activations, vec![0x0F01]);
        link.request(&[0x3E, 0x00]).unwrap();
        assert_eq!(e.log().requests, vec![(0x0010, vec![0x3E, 0x00])]);
    }

    /// A write is refused by the link itself, before a byte of it reaches the socket; so are a routine, a session
    /// change and a reset.
    #[test]
    fn a_write_never_reaches_the_socket() {
        let e = sim::Entity::start(Setup::default()).unwrap();
        let mut link = DoipLink::connect_with(&spec_of(&e), TESTER, quick()).unwrap();
        for req in [
            &[0x2E, 0xF1, 0x90, 0x41][..],
            &[0x31, 0x01, 0xFF, 0x00],
            &[0x10, 0x03],
            &[0x11, 0x01],
            &[0x14, 0xFF, 0xFF, 0xFF],
            &[0x27, 0x01],
        ] {
            let r = link.request(req);
            assert!(
                matches!(r, Err(ObdError::Adapter(ref m)) if m.contains("read-only")),
                "{req:02X?}: {r:?}"
            );
            let r = link.request_to(0x10, 0x18, req);
            assert!(r.is_err(), "{req:02X?}");
        }
        // a read after them still goes, and is the only thing the entity ever got
        link.request(&[0x22, 0xF1, 0x90]).unwrap();
        assert_eq!(e.log().requests, vec![(0x0010, vec![0x22, 0xF1, 0x90])]);
    }

    /// Under the read-only list, the session floor holds as on every link (`lock::writes_allowed`).
    #[test]
    fn the_session_floor_holds_too() {
        crate::lock::hold_session_read_only();
        let e = sim::Entity::start(Setup::default()).unwrap();
        let mut link = DoipLink::connect_with(&spec_of(&e), TESTER, quick()).unwrap();
        assert!(link.request(&[0x2E, 0xF1, 0x90, 0x41]).is_err());
        assert!(link.request(&[0x22, 0xF1, 0x90]).is_ok());
        assert_eq!(e.log().requests.len(), 1);
    }

    /// A refused routing activation is said plainly, with its code, and nothing is sent after it.
    #[test]
    fn a_refused_activation_is_said_plainly() {
        let e = sim::Entity::start(Setup {
            activation: 0x00,
            ..Setup::default()
        })
        .unwrap();
        let err = DoipLink::connect_with(&spec_of(&e), TESTER, quick())
            .err()
            .unwrap();
        assert!(err.contains("refused routing activation"), "{err}");
        assert!(err.contains("unknown source address"), "{err}");
        assert!(err.contains("code 00"), "{err}");
        assert!(err.contains("nothing was sent"), "{err}");
        assert!(e.log().requests.is_empty());

        let e = sim::Entity::start(Setup {
            activation: 0x01,
            ..Setup::default()
        })
        .unwrap();
        let err = DoipLink::connect_with(&spec_of(&e), TESTER, quick())
            .err()
            .unwrap();
        assert!(err.contains("another tester is connected"), "{err}");
    }

    /// An oversized or malformed header from the entity is refused before its payload is read: the connection is
    /// closed, and every later request refused with why.
    #[test]
    fn a_bad_header_is_refused() {
        for (raw, words) in [
            // claims 2 GiB
            (
                vec![0x02, 0xFD, 0x80, 0x01, 0x7F, 0xFF, 0xFF, 0xFF],
                "more than the 65536",
            ),
            // version and inverse disagree
            (
                vec![0x02, 0x02, 0x80, 0x01, 0, 0, 0, 5, 0, 0x10, 0x0E, 0, 0x62],
                "does not add up",
            ),
            // a diagnostic message too short to hold its addresses
            (
                vec![0x02, 0xFD, 0x80, 0x01, 0, 0, 0, 2, 0, 0x10],
                "cannot have",
            ),
        ] {
            let e = sim::Entity::start(Setup {
                raw_answer: Some(raw),
                ..Setup::default()
            })
            .unwrap();
            let mut link = DoipLink::connect_with(&spec_of(&e), TESTER, quick()).unwrap();
            let r = link.request(&[0x22, 0xF1, 0x90]);
            assert!(
                matches!(r, Err(ObdError::Garbled(ref m)) if m.contains(words)),
                "{r:?}"
            );
            let again = link.request(&[0x22, 0xF1, 0x90]);
            assert!(
                matches!(again, Err(ObdError::Adapter(ref m)) if m.contains(words)),
                "{again:?}"
            );
            assert_eq!(e.log().requests.len(), 1, "nothing more sent after it");
        }
    }

    /// "Response pending" is waited through: one request, the answer after the pending ones.
    #[test]
    fn response_pending_is_waited_through() {
        let e = sim::Entity::start(Setup {
            pending: 3,
            ..Setup::default()
        })
        .unwrap();
        let mut link = DoipLink::connect_with(&spec_of(&e), TESTER, quick()).unwrap();
        let a = link.request(&[0x22, 0xF1, 0x90]).unwrap();
        assert_eq!(a.len(), 1);
        assert_eq!(&a[0].data[..3], &[0x62, 0xF1, 0x90]);
        assert_eq!(e.log().requests.len(), 1, "asked once, not again");

        // more pending answers than the link waits through: said, not hung on
        let e = sim::Entity::start(Setup {
            pending: 7,
            ..Setup::default()
        })
        .unwrap();
        let mut link = DoipLink::connect_with(&spec_of(&e), TESTER, quick()).unwrap();
        let r = link.request(&[0x22, 0xF1, 0x90]);
        assert!(
            matches!(r, Err(ObdError::Adapter(ref m)) if m.contains("response pending")),
            "{r:?}"
        );
    }

    /// The entity's alive check is answered with the tester's address, and the answer still comes.
    #[test]
    fn alive_checks_are_answered() {
        let e = sim::Entity::start(Setup {
            alive_check: true,
            ..Setup::default()
        })
        .unwrap();
        let mut link = DoipLink::connect_with(&spec_of(&e), 0x0E80, quick()).unwrap();
        link.request(&[0x22, 0xF1, 0x90]).unwrap();
        link.request(&[0x3E, 0x00]).unwrap();
        assert_eq!(link.alive_answered(), 2);
        // the entity has them by the time its next request is answered
        link.request(&[0x3E, 0x00]).unwrap();
        assert!(e.log().alive_answers.iter().all(|a| *a == 0x0E80));
        assert!(e.log().alive_answers.len() >= 2);
    }

    /// Nothing is broadcast unless asked for in so many words.
    #[test]
    fn no_broadcast_unless_asked() {
        let r = identify(broadcast(), false, Duration::from_millis(10));
        assert!(r.is_err());
    }

    /// Silence: a link to an entity that is gone says so instead of hanging.
    #[test]
    fn an_entity_that_went_away() {
        let e = sim::Entity::start(Setup::default()).unwrap();
        let spec = spec_of(&e);
        let mut link = DoipLink::connect_with(&spec, TESTER, quick()).unwrap();
        drop(e);
        let r = link.request(&[0x22, 0xF1, 0x90]);
        assert!(r.is_err(), "{r:?}");
    }
}
