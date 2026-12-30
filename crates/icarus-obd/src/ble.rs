//! Bluetooth LE adapters (ICA-187): LE-only ELM327 adapters have no RFCOMM serial channel (`bt:` cannot reach them).
//! HM-10-based ones (service FFE0/FFE1) are expected to work by default; the OBDLink CX, Vgate iCar Pro BLE and Veepeak BLE
//! are unconfirmed targets (their profile is not documented by the makers), tried only behind `#unconfirmed`. They carry the same ELM327 language over a GATT "UART": a characteristic
//! the adapter notifies its answers on and one this computer writes the commands to. `ble:AA:BB:CC:DD:EE:FF` reaches one
//! over an L2CAP socket on the fixed ATT channel (the kernel's `AF_BLUETOOTH`/`BTPROTO_L2CAP`, as RFCOMM uses libc; no
//! D-Bus and no new crate). This module speaks the small part of the Attribute Protocol it needs: MTU exchange, service
//! and characteristic discovery, turning notifications on, writing without response in MTU-sized chunks (20 bytes at the
//! default MTU of 23) and handing the notified bytes on as a byte stream, which the existing Elm parser reads up to its '>'
//! prompt. Reading only: what is sent is the ELM327 language under the same floors as every other adapter.
//!
//! Which services are used (UUIDs written fresh from what the makers and the Bluetooth SIG publish, not copied):
//! - confirmed, used by default: the HM-10 serial service `FFE0` with `FFE1` carrying data both ways (the JNHuaMao HM-10
//!   data sheet documents it; many BLE ELM327 adapters are built on that module).
//! - unconfirmed (no maker documentation or real adapter of mine names them; the lists others published, erdemerciyas/
//!   ESP32-S3-OBD2 and CalmAussie/obd2-reader, are ideas only): `FFF0` (notify `FFF1`, write `FFF2`), `FFE0` with `FFE1`
//!   notifying and `FFE2` written, `18F0`, and the vendor service `E7810A71-73AE-499D-8C15-FAA9AEF0C3F2`. They are tried only
//!   when asked for: `ble:AA:BB:CC:DD:EE:FF#unconfirmed`. Once a real adapter confirms one, it moves to the confirmed list.
//! - never touched: the generic services 1800, 1801, 180A and 180F.

use crate::port::Port;
use std::collections::VecDeque;
use std::io;
use std::time::{Duration, Instant};

/// The MTU asked for. A peripheral answers with its own; the smaller is used (23 when it does not answer at all).
pub const WANTED_MTU: u16 = 247;
/// The ATT MTU every LE link starts with: 20 bytes of data per write after the 3-byte header.
pub const DEFAULT_MTU: u16 = 23;
/// How long a request waits for its response.
const REQUEST_WAIT: Duration = Duration::from_secs(3);
/// The most requests one discovery loop sends, whatever a peripheral answers.
const MAX_DISCOVERY_REQUESTS: usize = 64;
/// The most received bytes kept unread; beyond it the oldest are dropped.
const MAX_RX: usize = 64 * 1024;
/// The most bytes one `send` takes, and how many writes without response go before the channel is drained.
const MAX_SEND: usize = 4096;
const WRITES_BETWEEN_DRAINS: usize = 8;
/// How long one socket write may stay blocked.
const SEND_LIMIT: Duration = Duration::from_secs(5);

/// Appends to a queue that keeps at most `MAX_RX` bytes, dropping the oldest.
fn push_capped(q: &mut VecDeque<u8>, data: &[u8]) {
    q.extend(data);
    let over = q.len().saturating_sub(MAX_RX);
    if over > 0 {
        q.drain(..over);
    }
}

const BASE: u128 = 0x0000_0000_0000_1000_8000_0080_5F9B_34FB;
/// A 16-bit Bluetooth UUID as the full 128-bit one.
pub const fn uuid16(short: u16) -> u128 {
    ((short as u128) << 96) | BASE
}

/// The generic services of every LE device: never used for data.
pub const IGNORED: [u16; 4] = [0x1800, 0x1801, 0x180A, 0x180F];

/// A GATT service an adapter carries its serial data on, and which of its characteristics are used. A characteristic left
/// out (None) is taken by what it can do (notify or indicate; write).
#[derive(Clone, Copy, Debug)]
pub struct Profile {
    pub name: &'static str,
    pub service: u128,
    pub notify: Option<u128>,
    pub write: Option<u128>,
    /// What confirms it (a maker's document or an adapter); None while it is not confirmed.
    pub source: Option<&'static str>,
}

pub const PROFILES: [Profile; 5] = [
    Profile {
        name: "HM-10 serial (FFE0, FFE1)",
        service: uuid16(0xFFE0),
        notify: Some(uuid16(0xFFE1)),
        write: Some(uuid16(0xFFE1)),
        source: Some("JNHuaMao HM-10 data sheet"),
    },
    Profile {
        name: "FFF0 (notify FFF1, write FFF2)",
        service: uuid16(0xFFF0),
        notify: Some(uuid16(0xFFF1)),
        write: Some(uuid16(0xFFF2)),
        source: None,
    },
    Profile {
        name: "FFE0 (notify FFE1, write FFE2)",
        service: uuid16(0xFFE0),
        notify: Some(uuid16(0xFFE1)),
        write: Some(uuid16(0xFFE2)),
        source: None,
    },
    Profile {
        name: "18F0",
        service: uuid16(0x18F0),
        notify: None,
        write: None,
        source: None,
    },
    Profile {
        name: "vendor service E7810A71",
        service: 0xE7810A71_73AE_499D_8C15_FAA9AEF0C3F2,
        notify: None,
        write: None,
        source: None,
    },
];

const OP_ERROR: u8 = 0x01;
const OP_MTU_REQ: u8 = 0x02;
const OP_MTU_RSP: u8 = 0x03;
const OP_FIND_INFO_REQ: u8 = 0x04;
const OP_FIND_INFO_RSP: u8 = 0x05;
const OP_READ_TYPE_REQ: u8 = 0x08;
const OP_READ_TYPE_RSP: u8 = 0x09;
const OP_GROUP_REQ: u8 = 0x10;
const OP_GROUP_RSP: u8 = 0x11;
const OP_WRITE_REQ: u8 = 0x12;
const OP_WRITE_RSP: u8 = 0x13;
const OP_NOTIFY: u8 = 0x1B;
const OP_INDICATE: u8 = 0x1D;
const OP_CONFIRM: u8 = 0x1E;
const OP_WRITE_CMD: u8 = 0x52;
const ERR_NOT_FOUND: u8 = 0x0A;

const PROP_WRITE_NO_RSP: u8 = 0x04;
const PROP_WRITE: u8 = 0x08;
const PROP_NOTIFY: u8 = 0x10;
const PROP_INDICATE: u8 = 0x20;

const UUID_PRIMARY: u16 = 0x2800;
const UUID_CHARACTERISTIC: u16 = 0x2803;
const UUID_CCCD: u16 = 0x2902;

/// One ATT PDU at a time, both ways: the L2CAP socket (`L2capAtt`), or a scripted peripheral in tests.
pub trait AttChannel {
    fn send(&mut self, pdu: &[u8]) -> io::Result<()>;
    /// The next PDU, waiting up to `timeout`; None when nothing came.
    fn recv(&mut self, timeout: Duration) -> io::Result<Option<Vec<u8>>>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Service {
    uuid: u128,
    start: u16,
    end: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Characteristic {
    uuid: u128,
    props: u8,
    /// The handle of its declaration.
    decl: u16,
    value: u16,
}

fn le16(b: &[u8]) -> u16 {
    u16::from_le_bytes([b[0], b[1]])
}

/// A UUID as it is on the wire (2 or 16 bytes, least significant first).
fn wire_uuid(b: &[u8]) -> Option<u128> {
    match b.len() {
        2 => Some(uuid16(le16(b))),
        16 => Some(u128::from_le_bytes(b.try_into().ok()?)),
        _ => None,
    }
}

fn bad(what: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("the Bluetooth LE adapter sent something unexpected ({what})"),
    )
}

/// A byte stream over an adapter's GATT serial characteristics.
pub struct BlePort<C: AttChannel> {
    ch: C,
    mtu: u16,
    write_handle: u16,
    /// Whether the write characteristic takes writes without response (else each write waits for its response).
    no_response: bool,
    notify_handle: u16,
    rx: VecDeque<u8>,
    /// The profile found, for messages.
    pub profile: &'static str,
}

impl<C: AttChannel> BlePort<C> {
    /// Negotiates the MTU, finds the serial service among `PROFILES` (the confirmed ones, and the unconfirmed too when
    /// `unconfirmed`), and turns its notifications on.
    pub fn open(mut ch: C, unconfirmed: bool) -> io::Result<BlePort<C>> {
        let mut early = VecDeque::new();
        let mtu = exchange_mtu(&mut ch, &mut early).unwrap_or(DEFAULT_MTU);
        let services = discover_services(&mut ch, &mut early)?;
        let usable = |p: &&Profile| p.source.is_some() || unconfirmed;
        for p in PROFILES.iter().filter(usable) {
            let Some(svc) = services.iter().find(|s| s.uuid == p.service) else {
                continue;
            };
            let chars = discover_characteristics(&mut ch, svc, &mut early)?;
            let can_notify = |c: &&Characteristic| c.props & (PROP_NOTIFY | PROP_INDICATE) != 0;
            let can_write = |c: &&Characteristic| c.props & (PROP_WRITE | PROP_WRITE_NO_RSP) != 0;
            let n = chars.iter().find(|c| match p.notify {
                Some(u) => c.uuid == u && can_notify(c),
                None => can_notify(c),
            });
            let w = chars.iter().find(|c| match p.write {
                Some(u) => c.uuid == u && can_write(c),
                None => can_write(c),
            });
            let (Some(n), Some(w)) = (n, w) else {
                continue;
            };
            let value = if n.props & PROP_NOTIFY != 0 { 1u16 } else { 2 };
            let cccd = find_cccd(&mut ch, n, &chars, svc, &mut early)?;
            let mut pdu = vec![OP_WRITE_REQ];
            pdu.extend(cccd.to_le_bytes());
            pdu.extend(value.to_le_bytes());
            request(&mut ch, &pdu, OP_WRITE_RSP, &mut early, Some(n.value))?;
            return Ok(BlePort {
                ch,
                mtu,
                write_handle: w.value,
                no_response: w.props & PROP_WRITE_NO_RSP != 0,
                notify_handle: n.value,
                rx: early,
                profile: p.name,
            });
        }
        let found: Vec<String> = services
            .iter()
            .filter(|s| !IGNORED.iter().any(|g| uuid16(*g) == s.uuid))
            .map(|s| format!("{:04X}", (s.uuid >> 96) as u16))
            .collect();
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!(
                "no serial service Icarus knows on this Bluetooth LE adapter (its services: {}). Only the confirmed one is \
                 used unless asked: ble:ADDRESS#unconfirmed also tries the others (FFF0, FFE0/FFE2, 18F0, a vendor service)",
                if found.is_empty() {
                    "none".into()
                } else {
                    found.join(", ")
                }
            ),
        ))
    }

    /// The most data one write carries.
    pub fn chunk(&self) -> usize {
        (self.mtu as usize).saturating_sub(3).max(20)
    }

    fn take(&mut self, pdu: &[u8]) -> io::Result<()> {
        if let Some(&op @ (OP_NOTIFY | OP_INDICATE)) = pdu.first() {
            if pdu.len() >= 3 && le16(&pdu[1..]) == self.notify_handle {
                push_capped(&mut self.rx, &pdu[3..]);
            }
            if op == OP_INDICATE {
                self.ch.send(&[OP_CONFIRM])?;
            }
        }
        Ok(())
    }
}

impl<C: AttChannel> Port for BlePort<C> {
    fn send(&mut self, data: &[u8]) -> io::Result<()> {
        if data.len() > MAX_SEND {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "too much data for one write to a Bluetooth LE adapter",
            ));
        }
        let mut unanswered = 0;
        for part in data.chunks(self.chunk()) {
            let mut pdu = vec![if self.no_response {
                OP_WRITE_CMD
            } else {
                OP_WRITE_REQ
            }];
            pdu.extend(self.write_handle.to_le_bytes());
            pdu.extend(part);
            if self.no_response {
                self.ch.send(&pdu)?;
                unanswered += 1;
                if unanswered >= WRITES_BETWEEN_DRAINS {
                    // no flow control exists for commands: read what has come before writing more
                    unanswered = 0;
                    while let Some(r) = self.ch.recv(Duration::ZERO)? {
                        self.take(&r)?;
                    }
                }
            } else {
                // notifications that come while the response is awaited are data too
                let mut early = VecDeque::new();
                request(
                    &mut self.ch,
                    &pdu,
                    OP_WRITE_RSP,
                    &mut early,
                    Some(self.notify_handle),
                )?;
                push_capped(&mut self.rx, early.make_contiguous());
            }
        }
        Ok(())
    }

    fn recv(&mut self, buf: &mut [u8], timeout: Duration) -> io::Result<usize> {
        let until = Instant::now() + timeout;
        while self.rx.is_empty() {
            let left = until.saturating_duration_since(Instant::now());
            match self.ch.recv(left)? {
                Some(pdu) => self.take(&pdu)?,
                None => break,
            }
            if Instant::now() >= until {
                break;
            }
        }
        let n = buf.len().min(self.rx.len());
        for b in buf.iter_mut().take(n) {
            *b = self.rx.pop_front().unwrap_or(0);
        }
        Ok(n)
    }
}

/// Sends `pdu` and waits for the response with opcode `rsp`; notified bytes arriving meanwhile go to `early`. An error
/// response is an error (kind NotFound for "attribute not found", which ends a discovery). Only notifications of
/// `notify` (None: no data handle known yet) are data, as in `BlePort::take`; the whole wait ends at one deadline.
fn request(
    ch: &mut dyn AttChannel,
    pdu: &[u8],
    rsp: u8,
    early: &mut VecDeque<u8>,
    notify: Option<u16>,
) -> io::Result<Vec<u8>> {
    ch.send(pdu)?;
    let until = Instant::now() + REQUEST_WAIT;
    loop {
        let left = until.saturating_duration_since(Instant::now());
        let Some(r) = ch.recv(left)? else {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "the Bluetooth LE adapter did not answer a request",
            ));
        };
        match r.first() {
            Some(&op) if op == rsp => return Ok(r),
            Some(&OP_ERROR) if r.len() >= 5 && r[1] == pdu[0] => {
                let kind = if r[4] == ERR_NOT_FOUND {
                    io::ErrorKind::NotFound
                } else {
                    io::ErrorKind::Other
                };
                return Err(io::Error::new(
                    kind,
                    format!(
                        "the Bluetooth LE adapter refused a request (ATT error {:#04x})",
                        r[4]
                    ),
                ));
            }
            Some(&op @ (OP_NOTIFY | OP_INDICATE)) if r.len() >= 3 => {
                if Some(le16(&r[1..])) == notify {
                    push_capped(early, &r[3..]);
                }
                if op == OP_INDICATE {
                    ch.send(&[OP_CONFIRM])?;
                }
            }
            _ => {}
        }
        if Instant::now() >= until {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "the Bluetooth LE adapter did not answer a request",
            ));
        }
    }
}

fn exchange_mtu(ch: &mut dyn AttChannel, early: &mut VecDeque<u8>) -> Option<u16> {
    let mut pdu = vec![OP_MTU_REQ];
    pdu.extend(WANTED_MTU.to_le_bytes());
    let r = request(ch, &pdu, OP_MTU_RSP, early, None).ok()?;
    (r.len() >= 3).then(|| le16(&r[1..]).clamp(DEFAULT_MTU, WANTED_MTU))
}

fn discover_services(
    ch: &mut dyn AttChannel,
    early: &mut VecDeque<u8>,
) -> io::Result<Vec<Service>> {
    let mut out = Vec::new();
    let mut start = 1u16;
    for _ in 0..MAX_DISCOVERY_REQUESTS {
        let mut pdu = vec![OP_GROUP_REQ];
        pdu.extend(start.to_le_bytes());
        pdu.extend(0xFFFFu16.to_le_bytes());
        pdu.extend(UUID_PRIMARY.to_le_bytes());
        let r = match request(ch, &pdu, OP_GROUP_RSP, early, None) {
            Ok(r) => r,
            Err(e) if e.kind() == io::ErrorKind::NotFound => break,
            Err(e) => return Err(e),
        };
        let len = *r.get(1).ok_or_else(|| bad("empty service list"))? as usize;
        if len < 6 {
            return Err(bad("service entry length"));
        }
        let mut last = 0;
        for e in r[2..].chunks_exact(len) {
            let uuid = wire_uuid(&e[4..]).ok_or_else(|| bad("service UUID"))?;
            out.push(Service {
                uuid,
                start: le16(e),
                end: le16(&e[2..]),
            });
            last = le16(&e[2..]);
        }
        if last < start || last == 0xFFFF {
            break;
        }
        start = last + 1;
    }
    Ok(out)
}

fn discover_characteristics(
    ch: &mut dyn AttChannel,
    svc: &Service,
    early: &mut VecDeque<u8>,
) -> io::Result<Vec<Characteristic>> {
    let mut out = Vec::new();
    let mut start = svc.start;
    for _ in 0..MAX_DISCOVERY_REQUESTS {
        if start > svc.end {
            break;
        }
        let mut pdu = vec![OP_READ_TYPE_REQ];
        pdu.extend(start.to_le_bytes());
        pdu.extend(svc.end.to_le_bytes());
        pdu.extend(UUID_CHARACTERISTIC.to_le_bytes());
        let r = match request(ch, &pdu, OP_READ_TYPE_RSP, early, None) {
            Ok(r) => r,
            Err(e) if e.kind() == io::ErrorKind::NotFound => break,
            Err(e) => return Err(e),
        };
        let len = *r.get(1).ok_or_else(|| bad("empty characteristic list"))? as usize;
        if len != 7 && len != 21 {
            return Err(bad("characteristic entry length"));
        }
        let mut last = 0;
        for e in r[2..].chunks_exact(len) {
            out.push(Characteristic {
                uuid: wire_uuid(&e[5..]).ok_or_else(|| bad("characteristic UUID"))?,
                props: e[2],
                decl: le16(e),
                value: le16(&e[3..]),
            });
            last = le16(e);
        }
        if last >= svc.end || last < start {
            break;
        }
        start = last + 1;
    }
    Ok(out)
}

/// The handle of `c`'s client characteristic configuration descriptor (the switch for its notifications): found among
/// the descriptors between its value and the next characteristic's declaration (or the service's end).
fn find_cccd(
    ch: &mut dyn AttChannel,
    c: &Characteristic,
    all: &[Characteristic],
    svc: &Service,
    early: &mut VecDeque<u8>,
) -> io::Result<u16> {
    let end = all
        .iter()
        .map(|o| o.decl)
        .filter(|d| *d > c.value)
        .min()
        .map_or(svc.end, |d| d - 1);
    if end <= c.value {
        return Err(no_switch());
    }
    let mut start = c.value.checked_add(1).ok_or_else(no_switch)?;
    for _ in 0..MAX_DISCOVERY_REQUESTS {
        if start > end {
            break;
        }
        let mut pdu = vec![OP_FIND_INFO_REQ];
        pdu.extend(start.to_le_bytes());
        pdu.extend(end.to_le_bytes());
        let r = match request(ch, &pdu, OP_FIND_INFO_RSP, early, None) {
            Ok(r) => r,
            Err(e) if e.kind() == io::ErrorKind::NotFound => break,
            Err(e) => return Err(e),
        };
        let size = match r.get(1) {
            Some(1) => 4,
            Some(2) => 18,
            _ => return Err(bad("descriptor list")),
        };
        let mut last = 0;
        for e in r[2..].chunks_exact(size) {
            if wire_uuid(&e[2..]) == Some(uuid16(UUID_CCCD)) {
                return Ok(le16(e));
            }
            last = le16(e);
        }
        if last >= end || last < start {
            break;
        }
        start = last + 1;
    }
    Err(no_switch())
}

fn no_switch() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "the adapter's serial characteristic cannot notify (no notification switch)",
    )
}

// ---- the real socket -------------------------------------------------------------------------------------------------

#[cfg(unix)]
const AF_BLUETOOTH: libc::c_int = 31;
#[cfg(unix)]
const BTPROTO_L2CAP: libc::c_int = 0;
/// The fixed L2CAP channel of the Attribute Protocol.
#[cfg(unix)]
const CID_ATT: u16 = 4;
#[cfg(unix)]
const BDADDR_LE_PUBLIC: u8 = 1;
#[cfg(unix)]
const BDADDR_LE_RANDOM: u8 = 2;

#[cfg(unix)]
const SOL_BLUETOOTH: libc::c_int = 274;
#[cfg(unix)]
const BT_SECURITY: libc::c_int = 4;
#[cfg(unix)]
const BT_SECURITY_LOW: u8 = 1;

/// The kernel's struct bt_security.
#[cfg(unix)]
#[repr(C)]
struct BtSecurity {
    level: u8,
    key_size: u8,
}

/// Why a Bluetooth LE connection failed, in words (not RFCOMM's: LE adapters are not paired the RFCOMM way).
#[cfg(unix)]
pub fn ble_refusal(e: io::Error) -> io::Error {
    match e.raw_os_error() {
        Some(libc::EBUSY) | Some(libc::ECONNREFUSED) => io::Error::new(
            io::ErrorKind::ResourceBusy,
            format!(
                "the Bluetooth LE adapter refused the connection ({e}): it is busy with another connection, another \
                 program's or a phone app's (an LE adapter takes one at a time), so close that one first"
            ),
        ),
        Some(libc::EACCES) | Some(libc::EPERM) | Some(libc::ENOKEY) | Some(libc::EBADE) => {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "the Bluetooth LE adapter wants a bonded (encrypted) link ({e}); Icarus connects without bonding, so \
                     bond it once with your system's Bluetooth settings, or an adapter that needs no bonding"
                ),
            )
        }
        _ => io::Error::new(
            e.kind(),
            format!(
                "Bluetooth LE connect failed ({e}); is the adapter plugged into the car, powered, in range and not \
                 connected to a phone app?"
            ),
        ),
    }
}

#[cfg(unix)]
#[repr(C)]
struct SockaddrL2 {
    family: libc::sa_family_t,
    psm: u16,
    /// Least significant byte first, as in RFCOMM's.
    bdaddr: [u8; 6],
    cid: u16,
    bdaddr_type: u8,
}

/// The ATT channel of a connected LE device: a SEQPACKET socket, one PDU per read.
#[cfg(unix)]
pub struct L2capAtt {
    fd: std::os::fd::OwnedFd,
}

#[cfg(unix)]
impl L2capAtt {
    /// Connects to the LE device at `addr`, trying a public then a random address type (the kernel has to be told which
    /// the adapter advertises). The first try is short (about 3 s) so the second still fits in `limit` in all.
    pub fn connect(addr: [u8; 6], limit: Duration) -> io::Result<L2capAtt> {
        let first = limit.min(Duration::from_secs(3));
        let mut last = io::Error::other("no connection tried");
        for (kind, wait) in [
            (BDADDR_LE_PUBLIC, first),
            (BDADDR_LE_RANDOM, limit.saturating_sub(first).max(first)),
        ] {
            match Self::connect_as(addr, kind, wait) {
                Ok(c) => return Ok(c),
                Err(e) => last = e,
            }
        }
        Err(ble_refusal(last))
    }

    fn connect_as(addr: [u8; 6], kind: u8, limit: Duration) -> io::Result<L2capAtt> {
        use std::os::fd::{AsRawFd, FromRawFd};
        let fd = unsafe {
            libc::socket(
                AF_BLUETOOTH,
                libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
                BTPROTO_L2CAP,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let fd = unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) };
        // the security level: low (no pairing asked for); a bonded-only adapter then fails with a clear message
        let sec = BtSecurity {
            level: BT_SECURITY_LOW,
            key_size: 0,
        };
        unsafe {
            libc::setsockopt(
                fd.as_raw_fd(),
                SOL_BLUETOOTH,
                BT_SECURITY,
                (&sec as *const BtSecurity).cast(),
                std::mem::size_of::<BtSecurity>() as libc::socklen_t,
            )
        };
        let mut bd = addr;
        bd.reverse();
        let sa = SockaddrL2 {
            family: AF_BLUETOOTH as libc::sa_family_t,
            psm: 0,
            bdaddr: bd,
            cid: CID_ATT.to_le(),
            bdaddr_type: kind,
        };
        let r = unsafe {
            libc::connect(
                fd.as_raw_fd(),
                (&sa as *const SockaddrL2).cast(),
                std::mem::size_of::<SockaddrL2>() as libc::socklen_t,
            )
        };
        if r != 0 {
            let e = io::Error::last_os_error();
            if e.raw_os_error() != Some(libc::EINPROGRESS) {
                return Err(e);
            }
            let mut p = libc::pollfd {
                fd: fd.as_raw_fd(),
                events: libc::POLLOUT,
                revents: 0,
            };
            let ms = limit.as_millis().min(i32::MAX as u128) as i32;
            let n = unsafe { libc::poll(&mut p, 1, ms) };
            if n == 0 {
                return Err(io::Error::from_raw_os_error(libc::ETIMEDOUT));
            }
            if n < 0 {
                return Err(io::Error::last_os_error());
            }
            let mut err: libc::c_int = 0;
            let mut len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
            unsafe {
                libc::getsockopt(
                    fd.as_raw_fd(),
                    libc::SOL_SOCKET,
                    libc::SO_ERROR,
                    (&mut err as *mut libc::c_int).cast(),
                    &mut len,
                )
            };
            if err != 0 {
                return Err(io::Error::from_raw_os_error(err));
            }
        }
        Ok(L2capAtt { fd })
    }
}

#[cfg(unix)]
impl AttChannel for L2capAtt {
    fn send(&mut self, pdu: &[u8]) -> io::Result<()> {
        use std::os::fd::AsRawFd;
        let until = Instant::now() + SEND_LIMIT;
        loop {
            let n = unsafe { libc::write(self.fd.as_raw_fd(), pdu.as_ptr().cast(), pdu.len()) };
            if n >= 0 {
                return Ok(());
            }
            let e = io::Error::last_os_error();
            match e.kind() {
                io::ErrorKind::Interrupted => continue,
                io::ErrorKind::WouldBlock => {
                    if Instant::now() >= until {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "the Bluetooth LE adapter did not take a write in time",
                        ));
                    }
                    let mut p = libc::pollfd {
                        fd: self.fd.as_raw_fd(),
                        events: libc::POLLOUT,
                        revents: 0,
                    };
                    unsafe { libc::poll(&mut p, 1, 1000) };
                }
                _ => return Err(e),
            }
        }
    }

    fn recv(&mut self, timeout: Duration) -> io::Result<Option<Vec<u8>>> {
        use std::os::fd::AsRawFd;
        let mut p = libc::pollfd {
            fd: self.fd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let ms = timeout.as_millis().clamp(1, i32::MAX as u128) as i32;
        let n = unsafe { libc::poll(&mut p, 1, ms) };
        if n < 0 {
            let e = io::Error::last_os_error();
            return if e.kind() == io::ErrorKind::Interrupted {
                Ok(None)
            } else {
                Err(e)
            };
        }
        if n == 0 {
            return Ok(None);
        }
        let mut buf = [0u8; 517];
        let r = unsafe { libc::read(self.fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
        match r {
            0 => Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "the Bluetooth LE adapter closed the connection",
            )),
            r if r < 0 => {
                let e = io::Error::last_os_error();
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) {
                    Ok(None)
                } else {
                    Err(e)
                }
            }
            r => Ok(Some(buf[..r as usize].to_vec())),
        }
    }
}

/// Opens the LE adapter at `addr` as a byte stream.
#[cfg(unix)]
pub fn open(addr: [u8; 6], unconfirmed: bool) -> io::Result<BlePort<L2capAtt>> {
    let ch = L2capAtt::connect(addr, Duration::from_secs(10))?;
    BlePort::open(ch, unconfirmed)
}

/// Bluetooth LE is not opened on Windows yet (ICA-165).
#[cfg(not(unix))]
pub fn open(_addr: [u8; 6], _unconfirmed: bool) -> io::Result<crate::port::FdPort> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "a Bluetooth LE adapter cannot be opened on Windows yet: only a Wi-Fi adapter (tcp:ADDRESS:PORT), the simulated \
         vehicle and a replay work here so far",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::SimCar;
    use std::sync::{Arc, Mutex};

    /// A scripted LE peripheral: a GATT table, ATT answers, and an ELM327 (the simulated car) behind the write handle whose
    /// answers go out as notifications of at most MTU-3 bytes.
    struct Peripheral {
        /// A generic access service first (which must be ignored), then the serial one.
        services: Vec<(u128, u16, u16)>,
        /// (uuid, props, value handle); the declaration is one before.
        chars: Vec<(u128, u8, u16)>,
        mtu: u16,
        write_handle: u16,
        notify_handle: u16,
        cccd: u16,
        cccd_on: bool,
        car: SimCar,
        out: VecDeque<Vec<u8>>,
        log: Arc<Mutex<Vec<Vec<u8>>>>,
    }

    fn is16(u: u128) -> bool {
        u & ((1u128 << 96) - 1) == BASE
    }

    /// A UUID as on the wire: 2 bytes for a short one, else 16, least significant first.
    fn uuid_bytes(u: u128) -> Vec<u8> {
        if is16(u) {
            ((u >> 96) as u16).to_le_bytes().to_vec()
        } else {
            u.to_le_bytes().to_vec()
        }
    }

    fn err(op: u8, code: u8) -> Vec<u8> {
        vec![OP_ERROR, op, 0, 0, code]
    }

    impl Peripheral {
        /// A service with a notifying characteristic `a` (short UUID, props, value handle), whose descriptor switch
        /// follows it, and optionally a second one `b` to write.
        fn new(mtu: u16, service: u16, a: (u16, u8, u16), b: Option<(u16, u8, u16)>) -> Self {
            let mut chars = vec![(uuid16(a.0), a.1, a.2)];
            if let Some(b) = b {
                chars.push((uuid16(b.0), b.1, b.2));
            }
            let last = chars.iter().map(|c| c.2).max().unwrap();
            Peripheral {
                services: vec![(uuid16(0x1800), 1, 3), (uuid16(service), 4, last + 1)],
                write_handle: b.map(|b| b.2).unwrap_or(a.2),
                notify_handle: a.2,
                cccd: a.2 + 1,
                chars,
                mtu,
                cccd_on: false,
                car: SimCar::new(),
                out: VecDeque::new(),
                log: Arc::default(),
            }
        }

        fn handle(&mut self, p: &[u8]) {
            self.log.lock().unwrap().push(p.to_vec());
            let op = p[0];
            match op {
                OP_MTU_REQ => {
                    let mut r = vec![OP_MTU_RSP];
                    r.extend(self.mtu.to_le_bytes());
                    self.out.push_back(r);
                }
                OP_GROUP_REQ => {
                    let start = le16(&p[1..]);
                    // one service per response, to make the client page
                    let next = self.services.iter().find(|s| s.1 >= start);
                    self.out.push_back(match next {
                        Some((u, s, e)) => {
                            let mut r = vec![OP_GROUP_RSP, if is16(*u) { 6 } else { 20 }];
                            r.extend(s.to_le_bytes());
                            r.extend(e.to_le_bytes());
                            r.extend(uuid_bytes(*u));
                            r
                        }
                        None => err(op, ERR_NOT_FOUND),
                    });
                }
                OP_READ_TYPE_REQ => {
                    let (s, e) = (le16(&p[1..]), le16(&p[3..]));
                    let want16 = self.chars.first().is_none_or(|c| is16(c.0));
                    let mut r = vec![OP_READ_TYPE_RSP, if want16 { 7 } else { 21 }];
                    for (u, props, v) in self
                        .chars
                        .iter()
                        .filter(|c| c.2 > s && c.2 <= e && is16(c.0) == want16)
                    {
                        r.extend((v - 1).to_le_bytes());
                        r.push(*props);
                        r.extend(v.to_le_bytes());
                        r.extend(uuid_bytes(*u));
                    }
                    self.out.push_back(if r.len() > 2 {
                        r
                    } else {
                        err(op, ERR_NOT_FOUND)
                    });
                }
                OP_FIND_INFO_REQ => {
                    let mut r = vec![OP_FIND_INFO_RSP, 1];
                    if le16(&p[1..]) == self.cccd {
                        r.extend(self.cccd.to_le_bytes());
                        r.extend(UUID_CCCD.to_le_bytes());
                    }
                    self.out.push_back(if r.len() > 2 {
                        r
                    } else {
                        err(op, ERR_NOT_FOUND)
                    });
                }
                OP_WRITE_REQ => {
                    if le16(&p[1..]) == self.cccd {
                        self.cccd_on = p[3] != 0;
                    } else {
                        self.write(&p[3..]);
                    }
                    self.out.push_back(vec![OP_WRITE_RSP]);
                }
                OP_WRITE_CMD => {
                    assert!(p.len() <= self.mtu as usize, "a write over the MTU");
                    assert_eq!(le16(&p[1..]), self.write_handle);
                    self.write(&p[3..]);
                }
                _ => {}
            }
        }

        fn write(&mut self, data: &[u8]) {
            assert!(self.cccd_on, "written to before notifications were on");
            self.car.send(data).unwrap();
            let mut buf = [0u8; 512];
            loop {
                let n = self.car.recv(&mut buf, Duration::from_millis(1)).unwrap();
                if n == 0 {
                    break;
                }
                for c in buf[..n].chunks(self.mtu as usize - 3) {
                    let mut pdu = vec![OP_NOTIFY];
                    pdu.extend(self.notify_handle.to_le_bytes());
                    pdu.extend(c);
                    self.out.push_back(pdu);
                }
            }
        }
    }

    impl AttChannel for Peripheral {
        fn send(&mut self, pdu: &[u8]) -> io::Result<()> {
            self.handle(pdu);
            Ok(())
        }
        fn recv(&mut self, _t: Duration) -> io::Result<Option<Vec<u8>>> {
            Ok(self.out.pop_front())
        }
    }

    const NOTIFY_WRITE: u8 = PROP_NOTIFY | PROP_WRITE | PROP_WRITE_NO_RSP;

    #[test]
    fn target_parses() {
        use crate::port::Target;
        let addr = [0, 0x11, 0x22, 0x33, 0x44, 0x5A];
        assert_eq!(
            Target::parse("ble:00:11:22:33:44:5A").unwrap(),
            Target::Ble {
                addr,
                unconfirmed: false
            }
        );
        assert_eq!(
            Target::parse("ble:00:11:22:33:44:5A#unconfirmed").unwrap(),
            Target::Ble {
                addr,
                unconfirmed: true
            }
        );
        for bad in [
            "ble:",
            "ble:00:11",
            "ble:00:11:22:33:44:ZZ",
            "ble:00:11:22:33:44:5A#2",
        ] {
            assert!(Target::parse(bad).is_err(), "{bad}");
        }
    }

    /// The HM-10 profile at the default MTU: MTU exchange, discovery, notifications on, then Elm::connect over it, with
    /// every answer split into 20-byte notifications, gets 0100's answer.
    #[test]
    fn elm_connects_over_a_scripted_att_exchange_at_the_default_mtu() {
        let p = Peripheral::new(23, 0xFFE0, (0xFFE1, NOTIFY_WRITE, 6), None);
        let log = p.log.clone();
        let port = BlePort::open(p, false).unwrap();
        assert_eq!(port.chunk(), 20);
        let mut elm = crate::elm::Elm::connect(Box::new(port)).unwrap();
        let a = elm.request(&[0x01, 0x00]).unwrap();
        assert_eq!(a[0].data[..2], [0x41, 0x00]);
        let ops: Vec<u8> = log.lock().unwrap().iter().map(|p| p[0]).collect();
        assert_eq!(
            &ops[..5],
            [
                OP_MTU_REQ,
                OP_GROUP_REQ,
                OP_GROUP_REQ,
                OP_GROUP_REQ,
                OP_READ_TYPE_REQ
            ]
        );
        assert_eq!(
            ops.iter().filter(|o| **o == OP_WRITE_REQ).count(),
            1,
            "one write request: the notification switch"
        );
        assert!(ops.contains(&OP_WRITE_CMD));
    }

    /// A reply longer than one notification arrives whole, whatever the MTU (23 and a larger one).
    #[test]
    fn a_reply_split_across_notifications_is_reassembled() {
        for mtu in [23u16, 185] {
            let p = Peripheral::new(mtu, 0xFFE0, (0xFFE1, NOTIFY_WRITE, 6), None);
            let mut port = BlePort::open(p, false).unwrap();
            assert_eq!(port.chunk(), mtu as usize - 3);
            port.send(b"ATZ\r").unwrap();
            let mut got = Vec::new();
            let mut buf = [0u8; 7];
            while !got.ends_with(b">") {
                let n = port.recv(&mut buf, Duration::from_millis(10)).unwrap();
                assert!(n > 0, "stalled: {:?}", String::from_utf8_lossy(&got));
                got.extend(&buf[..n]);
            }
            assert!(String::from_utf8_lossy(&got).contains("ELM327"));
        }
    }

    /// A long command is cut to the MTU: 20 bytes at 23.
    #[test]
    fn writes_are_cut_to_the_mtu() {
        let p = Peripheral::new(23, 0xFFE0, (0xFFE1, NOTIFY_WRITE, 6), None);
        let log = p.log.clone();
        let mut port = BlePort::open(p, false).unwrap();
        port.send(&[b'A'; 45]).unwrap();
        let sizes: Vec<usize> = log
            .lock()
            .unwrap()
            .iter()
            .filter(|p| p[0] == OP_WRITE_CMD)
            .map(|p| p.len() - 3)
            .collect();
        assert_eq!(sizes, [20, 20, 5]);
    }

    /// An unconfirmed service (FFF0, notify FFF1, write FFF2) is not used unless asked for, and the refusal says so.
    #[test]
    fn unconfirmed_services_wait_for_the_option() {
        let make = || {
            Peripheral::new(
                23,
                0xFFF0,
                (0xFFF1, PROP_NOTIFY, 6),
                Some((0xFFF2, PROP_WRITE_NO_RSP, 9)),
            )
        };
        let e = BlePort::open(make(), false).err().unwrap();
        assert_eq!(e.kind(), io::ErrorKind::Unsupported);
        assert!(e.to_string().contains("#unconfirmed"), "{e}");
        let mut port = BlePort::open(make(), true).unwrap();
        assert_eq!(port.profile, "FFF0 (notify FFF1, write FFF2)");
        port.send(b"ATZ\r").unwrap();
        let mut buf = [0u8; 64];
        assert!(port.recv(&mut buf, Duration::from_millis(10)).unwrap() > 0);
    }

    #[test]
    fn a_peripheral_that_refuses_the_mtu_request_gets_the_default() {
        struct Refuses(Peripheral);
        impl AttChannel for Refuses {
            fn send(&mut self, pdu: &[u8]) -> io::Result<()> {
                if pdu[0] == OP_MTU_REQ {
                    self.0.out.push_back(err(OP_MTU_REQ, 0x06));
                    Ok(())
                } else {
                    self.0.send(pdu)
                }
            }
            fn recv(&mut self, t: Duration) -> io::Result<Option<Vec<u8>>> {
                self.0.recv(t)
            }
        }
        let p = Peripheral::new(247, 0xFFE0, (0xFFE1, NOTIFY_WRITE, 6), None);
        let port = BlePort::open(Refuses(p), false).unwrap();
        assert_eq!(port.chunk(), 20);
    }

    #[test]
    fn the_generic_services_are_never_data() {
        assert!(PROFILES
            .iter()
            .all(|p| !IGNORED.iter().any(|g| uuid16(*g) == p.service)));
        assert_eq!(uuid16(0xFFE0), 0x0000FFE0_0000_1000_8000_00805F9B34FB);
        #[cfg(unix)]
        assert_eq!(
            std::mem::size_of::<SockaddrL2>(),
            14,
            "the kernel's struct sockaddr_l2"
        );
        // only the HM-10 serial service is confirmed by default
        let confirmed: Vec<_> = PROFILES.iter().filter(|p| p.source.is_some()).collect();
        assert_eq!(confirmed.len(), 1);
        assert_eq!(confirmed[0].service, uuid16(0xFFE0));
    }

    /// Wraps a peripheral; the hook sees each PDU sent first and returns true when it answered it itself.
    struct Hook<F>(Peripheral, F);
    impl<F: FnMut(&[u8], &mut Peripheral) -> bool> AttChannel for Hook<F> {
        fn send(&mut self, pdu: &[u8]) -> io::Result<()> {
            if !(self.1)(pdu, &mut self.0) {
                self.0.send(pdu)?;
            }
            Ok(())
        }
        fn recv(&mut self, t: Duration) -> io::Result<Option<Vec<u8>>> {
            self.0.recv(t)
        }
    }

    fn hm10() -> Peripheral {
        Peripheral::new(23, 0xFFE0, (0xFFE1, NOTIFY_WRITE, 6), None)
    }

    fn count(n: &Arc<Mutex<usize>>) -> usize {
        *n.lock().unwrap()
    }

    /// Indications are confirmed, their data kept; the switch is written 2; a write that needs a response gets one.
    #[test]
    fn indications_are_confirmed_and_writes_with_response_work() {
        struct Indicating(Peripheral);
        impl AttChannel for Indicating {
            fn send(&mut self, pdu: &[u8]) -> io::Result<()> {
                self.0.send(pdu)
            }
            fn recv(&mut self, t: Duration) -> io::Result<Option<Vec<u8>>> {
                Ok(self.0.recv(t)?.map(|mut p| {
                    if p[0] == OP_NOTIFY {
                        p[0] = OP_INDICATE;
                    }
                    p
                }))
            }
        }
        let p = Peripheral::new(23, 0xFFE0, (0xFFE1, PROP_INDICATE | PROP_WRITE, 6), None);
        let log = p.log.clone();
        let mut port = BlePort::open(Indicating(p), false).unwrap();
        {
            let l = log.lock().unwrap();
            let cccd = l.iter().find(|p| p[0] == OP_WRITE_REQ).unwrap();
            assert_eq!(cccd[3], 2, "indications switched on");
        }
        port.send(b"ATZ\r").unwrap();
        let mut got = Vec::new();
        let mut buf = [0u8; 32];
        while !got.ends_with(b">") {
            let n = port.recv(&mut buf, Duration::from_millis(10)).unwrap();
            assert!(n > 0, "stalled");
            got.extend(&buf[..n]);
        }
        assert!(String::from_utf8_lossy(&got).contains("ELM327"));
        let l = log.lock().unwrap();
        let writes = l.iter().filter(|p| p[0] == OP_WRITE_REQ).count();
        assert_eq!(writes, 2, "the switch and one write with response");
        assert!(!l.iter().any(|p| p[0] == OP_WRITE_CMD));
        let confirms = l.iter().filter(|p| **p == [OP_CONFIRM]).count();
        assert!(confirms >= 1, "each indication confirmed ({confirms})");
    }

    /// A refusal that is not "not found" in the middle of discovery is an error, not an empty list.
    #[test]
    fn an_att_error_mid_discovery_fails_the_open() {
        let h = Hook(hm10(), |pdu: &[u8], p: &mut Peripheral| {
            if pdu[0] == OP_READ_TYPE_REQ {
                p.out.push_back(err(OP_READ_TYPE_REQ, 0x0E));
                true
            } else {
                false
            }
        });
        let e = BlePort::open(h, false).err().unwrap();
        assert_eq!(e.kind(), io::ErrorKind::Other);
        assert!(e.to_string().contains("0x0e"), "{e}");
    }

    /// Services ending at 0xFFFF and a service list that repeats itself end the discovery without overflow or looping.
    #[test]
    fn hostile_service_handles_end_discovery() {
        let mut p = hm10();
        p.services[1].2 = 0xFFFF;
        assert!(BlePort::open(p, false).is_ok());
        let n = Arc::new(Mutex::new(0));
        let n2 = n.clone();
        let h = Hook(hm10(), move |pdu: &[u8], p: &mut Peripheral| {
            if pdu[0] != OP_GROUP_REQ {
                return false;
            }
            *n2.lock().unwrap() += 1;
            // always the same entry, handles 1..=1
            p.out
                .push_back(vec![OP_GROUP_RSP, 6, 1, 0, 1, 0, 0x34, 0x12]);
            true
        });
        let e = BlePort::open(h, false).err().unwrap();
        assert_eq!(e.kind(), io::ErrorKind::Unsupported);
        assert_eq!(count(&n), 2);
        // a last handle of 0xFFFF in a response ends it at once
        let n = Arc::new(Mutex::new(0));
        let n2 = n.clone();
        let h = Hook(hm10(), move |pdu: &[u8], p: &mut Peripheral| {
            if pdu[0] != OP_GROUP_REQ {
                return false;
            }
            *n2.lock().unwrap() += 1;
            p.out
                .push_back(vec![OP_GROUP_RSP, 6, 1, 0, 0xFF, 0xFF, 0x34, 0x12]);
            true
        });
        assert!(BlePort::open(h, false).is_err());
        assert_eq!(count(&n), 1);
    }

    /// Endless discovery answers are cut at the request cap.
    #[test]
    fn discovery_is_capped() {
        let n = Arc::new(Mutex::new(0));
        let n2 = n.clone();
        let h = Hook(hm10(), move |pdu: &[u8], p: &mut Peripheral| {
            if pdu[0] != OP_GROUP_REQ {
                return false;
            }
            *n2.lock().unwrap() += 1;
            let s = le16(&pdu[1..]);
            let mut r = vec![OP_GROUP_RSP, 6];
            r.extend(s.to_le_bytes());
            r.extend(s.to_le_bytes());
            r.extend([0x34, 0x12]);
            p.out.push_back(r);
            true
        });
        assert!(BlePort::open(h, false).is_err());
        assert_eq!(count(&n), MAX_DISCOVERY_REQUESTS);

        let n = Arc::new(Mutex::new(0));
        let n2 = n.clone();
        let mut p = hm10();
        p.services[1].2 = 0xFFFE;
        let h = Hook(p, move |pdu: &[u8], p: &mut Peripheral| {
            if pdu[0] != OP_READ_TYPE_REQ {
                return false;
            }
            *n2.lock().unwrap() += 1;
            let s = le16(&pdu[1..]);
            let mut r = vec![OP_READ_TYPE_RSP, 7];
            r.extend(s.to_le_bytes());
            r.push(PROP_NOTIFY);
            r.extend((s + 1).to_le_bytes());
            r.extend([0xE9, 0xFF]);
            p.out.push_back(r);
            true
        });
        assert!(BlePort::open(h, false).is_err());
        assert_eq!(count(&n), MAX_DISCOVERY_REQUESTS);
    }

    /// A characteristic list that points back or at 0xFFFF ends after one request.
    #[test]
    fn hostile_characteristic_handles_end_discovery() {
        for decl in [0xFFFFu16, 3] {
            let n = Arc::new(Mutex::new(0));
            let n2 = n.clone();
            let h = Hook(hm10(), move |pdu: &[u8], p: &mut Peripheral| {
                if pdu[0] != OP_READ_TYPE_REQ {
                    return false;
                }
                *n2.lock().unwrap() += 1;
                let mut r = vec![OP_READ_TYPE_RSP, 7];
                r.extend(decl.to_le_bytes());
                r.push(PROP_NOTIFY);
                r.extend(decl.to_le_bytes());
                r.extend([0xE1, 0xFF]);
                p.out.push_back(r);
                true
            });
            assert!(BlePort::open(h, false).is_err(), "{decl:#x}");
            assert_eq!(count(&n), 1, "{decl:#x}");
        }
    }

    /// A value handle of 0xFFFF has no descriptor after it: refused, not overflowed.
    #[test]
    fn cccd_search_at_the_last_handle_does_not_overflow() {
        let mut p = hm10();
        let svc = Service {
            uuid: uuid16(0xFFE0),
            start: 4,
            end: 0xFFFF,
        };
        let c = Characteristic {
            uuid: uuid16(0xFFE1),
            props: PROP_NOTIFY,
            decl: 0xFFFE,
            value: 0xFFFF,
        };
        let e = find_cccd(&mut p, &c, &[c], &svc, &mut VecDeque::new()).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::Unsupported);
    }

    /// The descriptor list is paged: the switch on the second page is found.
    #[test]
    fn the_notification_switch_is_found_on_a_later_page() {
        let n = Arc::new(Mutex::new(0));
        let n2 = n.clone();
        let h = Hook(hm10(), move |pdu: &[u8], p: &mut Peripheral| {
            if pdu[0] != OP_FIND_INFO_REQ {
                return false;
            }
            *n2.lock().unwrap() += 1;
            let s = le16(&pdu[1..]);
            if s == 7 {
                // a user description descriptor (2901) first
                p.out.push_back(vec![OP_FIND_INFO_RSP, 1, 7, 0, 0x01, 0x29]);
                true
            } else {
                assert_eq!(s, 8);
                p.cccd = 8;
                p.out.push_back(vec![OP_FIND_INFO_RSP, 1, 8, 0, 0x02, 0x29]);
                true
            }
        });
        let h = {
            let mut h = h;
            h.0.services[1].2 = 10;
            h
        };
        assert!(BlePort::open(h, false).is_ok());
        assert_eq!(count(&n), 2);
    }

    /// Lengths that make no sense are refused as unexpected data.
    #[test]
    fn hostile_lengths_are_refused() {
        for (op, rsp) in [
            (OP_GROUP_REQ, vec![OP_GROUP_RSP, 2, 1, 0]),
            (OP_READ_TYPE_REQ, vec![OP_READ_TYPE_RSP, 5, 1, 0, 0, 0]),
            (OP_FIND_INFO_REQ, vec![OP_FIND_INFO_RSP, 3, 1, 0]),
            (OP_GROUP_REQ, vec![OP_GROUP_RSP]),
        ] {
            let h = Hook(hm10(), move |pdu: &[u8], p: &mut Peripheral| {
                if pdu[0] == op {
                    p.out.push_back(rsp.clone());
                    true
                } else {
                    false
                }
            });
            let e = BlePort::open(h, false).err().unwrap();
            assert_eq!(e.kind(), io::ErrorKind::InvalidData, "{op:#x}: {e}");
        }
    }

    /// 128-bit services, listed over several pages, are found: the vendor service E7810A71 (no characteristic named, so
    /// taken by what each can do) and 18F0.
    #[test]
    fn the_vendor_and_18f0_profiles_take_characteristics_by_what_they_can_do() {
        let vendor = 0xE7810A71_73AE_499D_8C15_FAA9AEF0C3F2u128;
        let junk = 0x11111111_2222_3333_4444_555555555555u128;
        let mut p = Peripheral::new(
            23,
            0xFFF0,
            (0xFFF1, PROP_NOTIFY, 8),
            Some((0xFFF2, PROP_WRITE_NO_RSP, 11)),
        );
        p.services = vec![(junk, 1, 3), (junk + 1, 4, 5), (vendor, 6, 12)];
        let n = Arc::new(Mutex::new(0));
        let n2 = n.clone();
        let h = Hook(p, move |pdu: &[u8], p: &mut Peripheral| {
            if pdu[0] != OP_GROUP_REQ {
                return false;
            }
            *n2.lock().unwrap() += 1;
            let entry = |s: u16, e: u16, u: u128| {
                let mut v = s.to_le_bytes().to_vec();
                v.extend(e.to_le_bytes());
                v.extend(u.to_le_bytes());
                v
            };
            let mut r = vec![OP_GROUP_RSP, 20];
            match le16(&pdu[1..]) {
                1 => {
                    r.extend(entry(1, 3, junk));
                    r.extend(entry(4, 5, junk + 1));
                }
                6 => r.extend(entry(6, 12, vendor)),
                _ => r = err(OP_GROUP_REQ, ERR_NOT_FOUND),
            }
            p.out.push_back(r);
            true
        });
        let mut port = BlePort::open(h, true).unwrap();
        assert_eq!(port.profile, "vendor service E7810A71");
        port.send(b"ATZ\r").unwrap();
        let mut buf = [0u8; 64];
        assert!(port.recv(&mut buf, Duration::from_millis(10)).unwrap() > 0);
        assert!(count(&n) >= 2, "paged");
        // without the option it is not used
        let mut p = Peripheral::new(
            23,
            0xFFF0,
            (0xFFF1, PROP_NOTIFY, 8),
            Some((0xFFF2, PROP_WRITE_NO_RSP, 11)),
        );
        p.services[1].0 = vendor;
        assert_eq!(
            BlePort::open(p, false).err().unwrap().kind(),
            io::ErrorKind::Unsupported
        );

        let p = Peripheral::new(
            23,
            0x18F0,
            (0xFFF1, PROP_NOTIFY, 8),
            Some((0xFFF2, PROP_WRITE, 11)),
        );
        let mut port = BlePort::open(p, true).unwrap();
        assert_eq!(port.profile, "18F0");
        port.send(b"ATZ\r").unwrap();
        assert!(port.recv(&mut buf, Duration::from_millis(10)).unwrap() > 0);
    }

    /// A flood of notifications on another handle does not hold `recv` past its timeout and is not data.
    #[test]
    fn a_flood_on_another_handle_cannot_extend_recv() {
        struct Flood(Peripheral, bool);
        impl AttChannel for Flood {
            fn send(&mut self, pdu: &[u8]) -> io::Result<()> {
                self.0.send(pdu)
            }
            fn recv(&mut self, t: Duration) -> io::Result<Option<Vec<u8>>> {
                if self.1 {
                    return Ok(Some(vec![OP_NOTIFY, 0x30, 0, 1, 2, 3]));
                }
                self.0.recv(t)
            }
        }
        let mut port = BlePort::open(Flood(hm10(), false), false).unwrap();
        port.ch.1 = true;
        let t = Instant::now();
        let mut buf = [0u8; 8];
        let n = port.recv(&mut buf, Duration::from_millis(50)).unwrap();
        assert_eq!(n, 0);
        assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    }

    /// While a write's response is awaited, another handle's notification is not data (as in `take`).
    #[test]
    fn a_request_ignores_other_handles_notifications() {
        let mut p = Peripheral::new(
            23,
            0xFFE0,
            (0xFFE1, PROP_NOTIFY, 6),
            Some((0xFFE2, PROP_WRITE, 9)),
        );
        p.services[1].2 = 10;
        let h = Hook(p, |pdu: &[u8], p: &mut Peripheral| {
            if pdu[0] == OP_WRITE_REQ && le16(&pdu[1..]) == 9 {
                p.out.push_back(vec![OP_NOTIFY, 0x30, 0, b'X', b'Y']);
            }
            false
        });
        let mut port = BlePort::open(h, true).unwrap();
        port.send(b"Q").unwrap();
        let mut buf = [0u8; 8];
        assert_eq!(port.recv(&mut buf, Duration::from_millis(5)).unwrap(), 0);
    }

    /// The unread queue is capped (oldest dropped) and a write has a size limit.
    #[test]
    fn the_receive_queue_and_writes_are_bounded() {
        let mut port = BlePort::open(hm10(), false).unwrap();
        let mut pdu = vec![OP_NOTIFY, 6, 0];
        pdu.extend([1u8; 200]);
        for _ in 0..(MAX_RX / 200 + 50) {
            port.take(&pdu).unwrap();
        }
        let mut last = pdu.clone();
        last.truncate(3);
        last.extend([9u8; 5]);
        port.take(&last).unwrap();
        assert_eq!(port.rx.len(), MAX_RX);
        assert_eq!(port.rx.back(), Some(&9));
        let e = port.send(&vec![b'A'; MAX_SEND + 1]).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
    }

    /// The refusal wording is BLE's own: busy, wants bonding, or not there; never RFCOMM or pairing instructions.
    #[cfg(unix)]
    #[test]
    fn ble_refusals_are_worded_for_ble() {
        let busy = ble_refusal(io::Error::from_raw_os_error(libc::ECONNREFUSED));
        assert_eq!(busy.kind(), io::ErrorKind::ResourceBusy);
        let bond = ble_refusal(io::Error::from_raw_os_error(libc::EACCES));
        assert_eq!(bond.kind(), io::ErrorKind::PermissionDenied);
        assert!(bond.to_string().contains("bonded"), "{bond}");
        let gone = ble_refusal(io::Error::from_raw_os_error(libc::ETIMEDOUT));
        assert!(gone.to_string().contains("LE"), "{gone}");
        for e in [busy, bond, gone] {
            let t = e.to_string().to_lowercase();
            assert!(!t.contains("rfcomm") && !t.contains("paired"), "{t}");
        }
    }

    #[test]
    fn push_capped_drops_the_oldest() {
        let mut q = VecDeque::new();
        push_capped(&mut q, &vec![1u8; MAX_RX]);
        push_capped(&mut q, &[2, 3]);
        assert_eq!(q.len(), MAX_RX);
        assert_eq!(q.front(), Some(&1));
        assert_eq!(q.back(), Some(&3));
    }
}
