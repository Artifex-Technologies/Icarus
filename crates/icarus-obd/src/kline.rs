//! Vehicles with no CAN: OBD-II on the K-line (OBD pin 7) as a `Link` (ICA-169), ISO 9141-2 and ISO 14230 (KWP2000),
//! written from the two standards' descriptions.
//!
//! - `Transport`: what a K-line cable does (a fast init, a five-baud init, bytes out with their echo taken off, bytes in
//!   with a wait, time), so `KwpLink` is written once and a simulated line, an FTDI cable (`FtdiKline` over `Serial`) or
//!   another cable can carry it. Tests use `FakeSerial` with `SimEcu` behind it: a virtual clock, so a five-baud init's two
//!   seconds cost nothing, and the bit timing is read off the break events it logged.
//! - `KwpLink`: ISO 9141-2 messages (`68 6A F1` and the data, a checksum byte) and ISO 14230-4's (`C0|len 33 F1`, the data,
//!   a checksum byte), the answer's wait (P2, and P2* after a "response pending", `7F xx 78`), the gap between messages
//!   (P3), a TesterPresent that keeps the session inside P3, and a new init when the session ran out. As on every link, a
//!   request `lock::changes_vehicle` names is refused before it reaches the line when the session or the vehicle is
//!   read-only.
//! - `KnownBus`: a K-line init goes only to a vehicle whose profile or garage record says K-line, never to one known to be
//!   CAN (or J1850), and not to one nothing is known of. On a vehicle whose pin 7 is a CAN-era diagnostic line (Toyota's
//!   is the SIL, tied to occupant-detection and transponder-key modules) a K-line init is not a probe to try.
//!
//! The FTDI cable (`FtdiKline`): 10400 baud 8N1 through the kernel's arbitrary-rate setting (`LinuxSerial`: termios2
//! BOTHER) with the latency timer at 1 ms; a fast init is one 0x00 byte at 360 baud (nine bit times low is 25 ms: the
//! start bit and eight zeros, then the stop bit high), a five-baud init is the break line (TIOCSBRK/TIOCCBRK) held low or
//! released for 200 ms a bit, the address' bits least significant first between a start bit and a stop bit, and the
//! cable's wiring echoes every byte sent, which is read back and taken off (a different byte is another device on the
//! line). Not yet measured on real hardware: the sync byte (0x55) is read at a fixed 10400 baud, so an ISO 9141 module that
//! sends at 9600 (or Subaru's 4800) fails the five-baud init: the sync byte's timing is not measured and no B4800 is set.
//! `LinuxSerial` has not been run against a real cable, so the LOG confirmation waits. Not here: addressing a module on the K-line by its own address (`ModuleAddr` and `Reach` waiting for ICA-108's
//! fence, so `request_to` is refused), and writing to a module over the K-line (nothing of the kind is allowed through).

use crate::elm::{Answer, ObdError, Protocol};
use crate::link::{Link, Reach, StandIn};
use std::collections::VecDeque;
use std::io;
use std::time::{Duration, Instant};

/// OBD-II's functional target address and the tester's own address on the K-line.
const FUNCTIONAL: u8 = 0x33;
const TESTER: u8 = 0xF1;
/// The most data a one-byte-format message holds (ISO 14230's length is six bits; longer ones carry a length byte).
const SHORT: usize = 63;

/// What a vehicle is known to be on, for the question whether a K-line init may go to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KnownBus {
    /// Its profile or record says ISO 9141-2 or KWP2000 on the K-line.
    Kline,
    /// CAN (any ISO 15765 protocol, or DoIP): never sent a K-line init.
    Can,
    /// J1850: its pin 2 and 10, not this one.
    J1850,
    /// Nothing is known.
    Unknown,
}

impl KnownBus {
    /// From the ELM327 protocol number the garage record keeps (`Record::last_protocol`): 3-5 are K-line, 1-2 J1850, 6-10 CAN.
    pub fn from_protocol_number(n: Option<u8>) -> KnownBus {
        match n {
            Some(3..=5) => KnownBus::Kline,
            Some(1 | 2) => KnownBus::J1850,
            Some(6..=10) => KnownBus::Can,
            _ => KnownBus::Unknown,
        }
    }

    /// From what a vehicle's record says.
    pub fn from_record(r: &crate::record::Record) -> KnownBus {
        Self::from_protocol_number(r.last_protocol)
    }

    /// From the bus a profile names ("kline", "iso9141", "kwp2000"; "can", "hs-can", "ms-can"), when it names one.
    pub fn from_profile(bus: &str) -> KnownBus {
        match bus.to_ascii_lowercase().as_str() {
            "kline" | "k-line" | "iso9141" | "iso9141-2" | "kwp2000" | "iso14230" => {
                KnownBus::Kline
            }
            "can" | "hs-can" | "ms-can" | "can-fd" | "doip" => KnownBus::Can,
            "j1850" | "j1850-pwm" | "j1850-vpw" => KnownBus::J1850,
            _ => KnownBus::Unknown,
        }
    }

    /// Both sources together: a CAN or J1850 answer from either one wins over K-line (the record's protocol number can be
    /// stale or come from another vehicle's ELM session, so it is only a hint), then K-line from either, else unknown.
    pub fn resolve(profile: Option<&str>, record: Option<&crate::record::Record>) -> KnownBus {
        let p = profile.map_or(KnownBus::Unknown, KnownBus::from_profile);
        let r = record.map_or(KnownBus::Unknown, KnownBus::from_record);
        for k in [p, r] {
            if matches!(k, KnownBus::Can | KnownBus::J1850) {
                return k;
            }
        }
        if p == KnownBus::Kline || r == KnownBus::Kline {
            KnownBus::Kline
        } else {
            KnownBus::Unknown
        }
    }

    /// Whether a K-line init may be sent: only to a vehicle that is known to be on the K-line.
    pub fn permit_init(self) -> Result<(), String> {
        match self {
            KnownBus::Kline => Ok(()),
            KnownBus::Can => Err("this vehicle is known to be on CAN, so no K-line init is sent to it: OBD pin 7 on a CAN vehicle can be a line to the occupant-detection or transponder-key modules (Toyota's is the SIL), and an init pattern is not for them".into()),
            KnownBus::J1850 => Err("this vehicle is known to be on J1850, which is not the K-line, so no K-line init is sent to it".into()),
            KnownBus::Unknown => Err("nothing says this vehicle is on the K-line (its profile or its garage record must), so no K-line init is sent: pin 7 may carry something else".into()),
        }
    }
}

/// How the session is started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Init {
    /// ISO 14230-4's fast initialization (a wake-up pattern, then StartCommunication).
    Fast,
    /// ISO 9141-2's five-baud initialization (the address 33 at five baud, the keywords).
    FiveBaud,
}

/// The waits of ISO 9141-2 and ISO 14230-3, as Icarus keeps them (the standards' maximums, where a bound is wanted).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timing {
    /// The longest gap between two bytes of one message from the module (P1).
    pub p1: Duration,
    /// How long a module has to begin its answer (P2).
    pub p2: Duration,
    /// How long after a "response pending" (7F xx 78) it may take (P2*).
    pub p2_star: Duration,
    /// The shortest wait between an answer's end and the next request (P3).
    pub p3_min: Duration,
    /// How long the line may be idle before the module ends the session (P3's maximum).
    pub p3_max: Duration,
    /// Idle time after which `keep_alive` sends a TesterPresent.
    pub keepalive: Duration,
    /// The longest wait for the first byte (0x55) after a five-baud address (W1), and for the others (W2-W4, rounded up).
    pub w1: Duration,
    pub w_byte: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            p1: Duration::from_millis(20),
            p2: Duration::from_millis(50),
            p2_star: Duration::from_secs(5),
            p3_min: Duration::from_millis(55),
            p3_max: Duration::from_secs(5),
            keepalive: Duration::from_secs(2),
            w1: Duration::from_millis(300),
            w_byte: Duration::from_millis(100),
        }
    }
}

/// What a K-line cable does. Everything above it is `KwpLink`'s.
pub trait Transport {
    /// Fast init's wake-up pattern (TiniL 25 ms low, the rest of Twup 50 ms high), leaving the line at 10400 baud. The
    /// StartCommunication message follows through `send`.
    fn fast_init(&mut self) -> io::Result<()>;
    /// Five-baud init's address, bit by bit at five baud, leaving the line at 10400 baud ready to read the sync byte.
    fn five_baud_init(&mut self, addr: u8) -> io::Result<()>;
    /// Bytes out one at a time (P4 between them), each one's echo taken off the line: an error when the echo is not the
    /// byte (another device is talking) or does not come.
    fn send(&mut self, bytes: &[u8]) -> io::Result<()>;
    /// The next byte from the line, waiting up to `timeout`; None when none came.
    fn recv(&mut self, timeout: Duration) -> io::Result<Option<u8>>;
    /// Waits `d` (the simulated line moves its own clock instead).
    fn pause(&mut self, d: Duration);
    /// Time since a fixed start on this transport's clock.
    fn now(&self) -> Duration;
    /// What the cable is called.
    fn name(&self) -> String;
    /// Whether the cable is a cable all the way (`Link::wired`).
    fn wired(&self) -> bool {
        false
    }
    /// What stands where a vehicle would be, on a simulated line.
    fn stand_in(&self) -> Option<StandIn> {
        None
    }
}

/// A transport held elsewhere (a test keeps its simulated cable to look at after the link is gone).
impl<T: Transport + ?Sized> Transport for &mut T {
    fn fast_init(&mut self) -> io::Result<()> {
        (**self).fast_init()
    }
    fn five_baud_init(&mut self, addr: u8) -> io::Result<()> {
        (**self).five_baud_init(addr)
    }
    fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        (**self).send(bytes)
    }
    fn recv(&mut self, timeout: Duration) -> io::Result<Option<u8>> {
        (**self).recv(timeout)
    }
    fn pause(&mut self, d: Duration) {
        (**self).pause(d)
    }
    fn now(&self) -> Duration {
        (**self).now()
    }
    fn name(&self) -> String {
        (**self).name()
    }
    fn wired(&self) -> bool {
        (**self).wired()
    }
    fn stand_in(&self) -> Option<StandIn> {
        (**self).stand_in()
    }
}

/// Which header a session speaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Iso9141,
    Kwp,
}

fn checksum(b: &[u8]) -> u8 {
    b.iter().fold(0u8, |s, x| s.wrapping_add(*x))
}

/// The K-line as a `Link`: OBD-II's services to every module on the line (the functional address 33).
pub struct KwpLink<T: Transport> {
    t: T,
    timing: Timing,
    init: Init,
    mode: Mode,
    protocol: Protocol,
    /// A session is up (initialized, and not run out as far as this link knows).
    up: bool,
    /// When the line last carried traffic.
    last: Duration,
    /// The module that answered StartCommunication (its address), or the last to answer.
    ecu: u8,
    /// How many times the session was started (the first init, and each after it ran out).
    inits: usize,
    sent: VecDeque<(Instant, u32, Vec<u8>)>,
}

impl<T: Transport> KwpLink<T> {
    /// Starts a session on the K-line with `init`, to a vehicle `bus` says is on the K-line (`KnownBus::permit_init`): the
    /// line is not touched otherwise, so a CAN vehicle gets no init pattern. OBD-II's first request (`01 00`) must be
    /// answered.
    pub fn connect(t: T, bus: KnownBus, init: Init) -> Result<Self, ObdError> {
        Self::with_timing(t, bus, init, Timing::default())
    }

    pub fn with_timing(t: T, bus: KnownBus, init: Init, timing: Timing) -> Result<Self, ObdError> {
        bus.permit_init().map_err(ObdError::Adapter)?;
        let mut l = KwpLink {
            t,
            timing,
            init,
            mode: Mode::Kwp,
            protocol: match init {
                Init::Fast => Protocol::KwpFast,
                Init::FiveBaud => Protocol::Kwp5Baud,
            },
            up: false,
            last: Duration::ZERO,
            ecu: 0,
            inits: 0,
            sent: VecDeque::new(),
        };
        l.start()?;
        match l.exchange(&[0x01, 0x00]) {
            Ok(a) if !a.is_empty() => Ok(l),
            Ok(_) | Err(ObdError::NoData) => Err(ObdError::NoConnection(format!(
                "nothing answered OBD-II on the K-line over {} after the init (is the ignition on, and is this vehicle on the K-line?)",
                l.t.name()
            ))),
            Err(e) => Err(e),
        }
    }

    /// The transport underneath, for a test that looks at what went out.
    #[cfg(test)]
    pub(crate) fn transport(&mut self) -> &mut T {
        &mut self.t
    }

    /// How many times the session was started.
    pub fn inits(&self) -> usize {
        self.inits
    }

    /// The backstop under every write path, as on the other links.
    fn read_only_check(&mut self, data: &[u8]) -> Result<(), ObdError> {
        if crate::lock::changes_vehicle(data) {
            crate::lock::writes_allowed(self).map_err(ObdError::ReadOnly)?;
        }
        Ok(())
    }

    /// One message as the session's header has it.
    fn frame(&self, data: &[u8]) -> Result<Vec<u8>, ObdError> {
        let mut b = match self.mode {
            Mode::Iso9141 => vec![0x68, 0x6A, TESTER],
            Mode::Kwp if data.len() <= SHORT => vec![0xC0 | data.len() as u8, FUNCTIONAL, TESTER],
            Mode::Kwp if data.len() <= 0xFF => vec![0xC0, FUNCTIONAL, TESTER, data.len() as u8],
            Mode::Kwp => {
                return Err(ObdError::Adapter(format!(
                    "a request of {} bytes is longer than ISO 14230 carries",
                    data.len()
                )))
            }
        };
        b.extend_from_slice(data);
        b.push(checksum(&b));
        Ok(b)
    }

    /// The next whole message from the line: (the sender's address, the data), None when none began in `first`.
    fn read_message(&mut self, first: Duration) -> Result<Option<(u8, Vec<u8>)>, ObdError> {
        let Some(b0) = self.t.recv(first)? else {
            return Ok(None);
        };
        let mut buf = vec![b0];
        let p1 = self.timing.p1;
        match self.mode {
            // no length in an ISO 9141-2 message: it ends where the module stops sending for longer than P1
            Mode::Iso9141 => {
                while buf.len() < MAX_ISO9141 {
                    match self.t.recv(p1)? {
                        Some(b) => buf.push(b),
                        None => break,
                    }
                }
            }
            Mode::Kwp => {
                // the length is in the format byte (or the byte after the addresses when that says 0)
                while total_len(&buf).is_none_or(|w| buf.len() < w) {
                    match self.t.recv(p1)? {
                        Some(b) => buf.push(b),
                        None => break,
                    }
                }
            }
        }
        self.last = self.t.now();
        let garbled =
            |why: &str| ObdError::Garbled(format!("a K-line message that does not add up: {why}"));
        if buf.len() < 3 || checksum(&buf[..buf.len() - 1]) != buf[buf.len() - 1] {
            return Err(garbled("its checksum, or a byte missing"));
        }
        match self.mode {
            Mode::Iso9141 => {
                if buf.len() < 5 || buf[0] != 0x48 || buf[1] != 0x6B {
                    return Err(garbled("its header"));
                }
                Ok(Some((buf[2], buf[3..buf.len() - 1].to_vec())))
            }
            Mode::Kwp => {
                let h = header_len(buf[0]) + usize::from(buf[0] & 0x3F == 0);
                let src = if buf[0] & 0xC0 != 0 { buf[2] } else { 0 };
                if buf.len() < h + 2 {
                    return Err(garbled("its length"));
                }
                Ok(Some((src, buf[h..buf.len() - 1].to_vec())))
            }
        }
    }

    /// Starts a session: the init, and for a fast init the StartCommunication exchange. Counts it.
    fn start(&mut self) -> Result<(), ObdError> {
        self.up = false;
        self.inits += 1;
        match self.init {
            Init::Fast => {
                self.t.fast_init()?;
                self.mode = Mode::Kwp;
                self.protocol = Protocol::KwpFast;
                let req = self.frame(&[0x81])?;
                self.t.send(&req)?;
                match self.read_message(self.timing.w1)? {
                    Some((src, d)) if d.first() == Some(&0xC1) => self.ecu = src,
                    Some((_, d)) => {
                        return Err(ObdError::NoConnection(format!(
                            "the module refused StartCommunication ({})",
                            d.iter()
                                .map(|b| format!("{b:02X}"))
                                .collect::<Vec<_>>()
                                .join(" ")
                        )))
                    }
                    None => {
                        return Err(ObdError::NoConnection(
                            "nothing answered the K-line's fast init (StartCommunication)".into(),
                        ))
                    }
                }
            }
            Init::FiveBaud => {
                self.t.five_baud_init(FUNCTIONAL)?;
                let none = |what: &str| {
                    ObdError::NoConnection(format!(
                        "the K-line's five-baud init got no {what} from the module"
                    ))
                };
                if self.t.recv(self.timing.w1)? != Some(0x55) {
                    return Err(none("sync byte (0x55)"));
                }
                let kb1 = self
                    .t
                    .recv(self.timing.w_byte)?
                    .ok_or_else(|| none("first keyword"))?;
                let kb2 = self
                    .t
                    .recv(self.timing.w_byte)?
                    .ok_or_else(|| none("second keyword"))?;
                self.t.send(&[!kb2])?;
                if self.t.recv(self.timing.w_byte)? != Some(!FUNCTIONAL) {
                    return Err(none("inverted address"));
                }
                // keyword 08 (and 94) is ISO 9141-2's; any other is ISO 14230's, whose messages have its own headers
                (self.mode, self.protocol) = if kb1 == 0x08 || kb1 == 0x94 {
                    (Mode::Iso9141, Protocol::Iso9141)
                } else {
                    (Mode::Kwp, Protocol::Kwp5Baud)
                };
            }
        }
        self.last = self.t.now();
        self.up = true;
        Ok(())
    }

    /// A session to send into: started, and not run out (P3's maximum idle). One that ran out is started again.
    fn session(&mut self) -> Result<(), ObdError> {
        if !self.up || self.t.now().saturating_sub(self.last) >= self.timing.p3_max {
            self.start()?;
        }
        Ok(())
    }

    /// Keeps the session inside P3: when the line has been idle for the keep-alive time (and not past P3's maximum, when a
    /// new init is the only way back), a TesterPresent (ISO 14230; ISO 9141-2 has none, so OBD-II's own `01 00`).
    pub fn keep_alive(&mut self) -> Result<(), ObdError> {
        let idle = self.t.now().saturating_sub(self.last);
        if !self.up || idle < self.timing.keepalive || idle >= self.timing.p3_max {
            return Ok(());
        }
        let req: &[u8] = match self.mode {
            Mode::Kwp => &[0x3E, 0x01],
            Mode::Iso9141 => &[0x01, 0x00],
        };
        self.exchange(req).map(|_| ())
    }

    /// One request to every module and what comes back: each message's data with its sender, until nothing more begins within
    /// P2 (a "response pending" waited out for P2*).
    fn exchange(&mut self, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        let idle = self.t.now().saturating_sub(self.last);
        if idle < self.timing.p3_min {
            self.t.pause(self.timing.p3_min - idle);
        }
        let msg = self.frame(data)?;
        self.t.send(&msg)?;
        self.last = self.t.now();
        if self.sent.len() >= 256 {
            self.sent.pop_front();
        }
        self.sent
            .push_back((Instant::now(), FUNCTIONAL as u32, data.to_vec()));
        let (mut answers, mut pending, mut waits) = (Vec::new(), false, 0);
        let (mut reads, mut garbled) = (0, None);
        while reads < MAX_ANSWERS + 20 && answers.len() < MAX_ANSWERS {
            reads += 1;
            let wait = if pending {
                self.timing.p2_star
            } else {
                self.timing.p2
            };
            let (src, d) = match self.read_message(wait) {
                Ok(Some(m)) => m,
                Ok(None) => break,
                // one garbled message does not take the good ones already read with it
                Err(e @ ObdError::Garbled(_)) => {
                    garbled = Some(e);
                    continue;
                }
                Err(e) => return Err(e),
            };
            self.ecu = src;
            if d.len() >= 3 && d[0] == 0x7F && d[1] == data[0] && d[2] == 0x78 && waits < 20 {
                (pending, waits) = (true, waits + 1);
                continue;
            }
            pending = false;
            answers.push(Answer {
                from: format!("{src:02X}"),
                data: d,
            });
        }
        if answers.is_empty() {
            return Err(garbled.unwrap_or(ObdError::NoData));
        }
        Ok(answers)
    }
}

/// The longest ISO 9141-2 message read (a header, up to 255 data bytes would be more than any answer; a line that never goes
/// quiet is cut here).
const MAX_ISO9141: usize = 260;
/// The most messages one request reads back (a module streaming answers does not hold the call).
const MAX_ANSWERS: usize = 16;

/// How many bytes an ISO 14230 header takes before the data, by its format byte: the format byte, the target and source
/// addresses when the format says they are there (its top two bits not both 0).
fn header_len(fmt: u8) -> usize {
    if fmt & 0xC0 != 0 {
        3
    } else {
        1
    }
}

/// The whole length of an ISO 14230 message, once enough of it is in to tell (the format byte, and the length byte when the
/// format's own length is 0).
fn total_len(b: &[u8]) -> Option<usize> {
    let h = header_len(*b.first()?);
    let n = (b[0] & 0x3F) as usize;
    if n == 0 {
        Some(h + 1 + *b.get(h)? as usize + 1)
    } else {
        Some(h + n + 1)
    }
}

impl<T: Transport> Link for KwpLink<T> {
    fn request(&mut self, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        self.read_only_check(data)?;
        if data.is_empty() {
            return Err(ObdError::Adapter("an empty request".into()));
        }
        self.session()?;
        self.exchange(data)
    }

    /// Modules on the K-line have addresses of their own, not CAN IDs; asking one by it waits for ICA-108's fence to take
    /// them (`ModuleAddr`, `Reach`), so for now none is.
    fn request_to(&mut self, _tx: u32, _rx: u32, _data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        Err(ObdError::Adapter(
            "a module on the K-line is asked by its K-line address, which Icarus does not take yet: only OBD-II's requests to every module go out on this link".into(),
        ))
    }

    fn protocol(&self) -> Protocol {
        self.protocol
    }

    fn adapter(&self) -> String {
        format!("K-line over {}", self.t.name())
    }

    fn voltage(&mut self) -> Option<f64> {
        None
    }

    fn wired(&self) -> bool {
        self.t.wired()
    }

    fn stand_in(&self) -> Option<StandIn> {
        self.t.stand_in()
    }

    /// Reaches no CAN module: the K-line's modules are not CAN IDs (`Reach::of(Iso9141)` is the same).
    fn reach(&self) -> Reach {
        Reach::default()
    }

    fn take_sent(&mut self) -> Vec<(Instant, u32, Vec<u8>)> {
        self.sent.drain(..).collect()
    }
}

/// A serial line as an FTDI K-line cable needs it: the few things `FtdiKline` asks of the port.
pub trait Serial {
    /// The line's rate, 8N1 (an arbitrary one: 10400, 360).
    fn set_baud(&mut self, baud: u32) -> io::Result<()>;
    /// Bytes out, returning when they have left.
    fn write(&mut self, bytes: &[u8]) -> io::Result<()>;
    /// The next byte, waiting up to `timeout`.
    fn read_byte(&mut self, timeout: Duration) -> io::Result<Option<u8>>;
    /// Holds the transmit line low (a break: TIOCSBRK) or lets it go high (TIOCCBRK).
    fn set_break(&mut self, low: bool) -> io::Result<()>;
    /// Throws away what has come in (the echo of a break or a wake-up byte).
    fn flush_input(&mut self) -> io::Result<()>;
    /// Waits `d`.
    fn hold(&mut self, d: Duration);
    fn now(&self) -> Duration;
    /// The adapter's latency timer to 1 ms, as far as the system lets (best effort).
    fn low_latency(&mut self) -> io::Result<()>;
    fn name(&self) -> String;
    fn wired(&self) -> bool {
        false
    }
    fn stand_in(&self) -> Option<StandIn> {
        None
    }
}

/// How long one five-baud bit lasts.
pub const FIVE_BAUD_BIT: Duration = Duration::from_millis(200);
/// Twup, the whole wake-up pattern of a fast init, and TiniL, its low part.
const TWUP: Duration = Duration::from_millis(50);
/// The idle time before a five-baud address (W5).
const IDLE_BEFORE_ADDRESS: Duration = Duration::from_millis(300);
/// P4, between the tester's bytes.
const P4: Duration = Duration::from_millis(5);
/// How long a byte's echo may take to come back.
const ECHO_WAIT: Duration = Duration::from_millis(20);
const K_BAUD: u32 = 10400;
const WAKE_BAUD: u32 = 360;

/// A K-line cable on a serial port: an FTDI USB adapter with the K-line transceiver, or the OpenPort 1.3's.
pub struct FtdiKline<S: Serial> {
    s: S,
}

impl<S: Serial> FtdiKline<S> {
    /// Takes the port: 10400 baud and the low-latency timer (a failure to set that is not one: the system may not allow it).
    pub fn new(mut s: S) -> io::Result<Self> {
        let _ = s.low_latency();
        s.set_baud(K_BAUD)?;
        Ok(FtdiKline { s })
    }

    pub fn serial(&mut self) -> &mut S {
        &mut self.s
    }
}

impl<S: Serial> Transport for FtdiKline<S> {
    fn fast_init(&mut self) -> io::Result<()> {
        self.s.hold(IDLE_BEFORE_ADDRESS);
        // one 0x00 byte at 360 baud: its start bit and eight zero bits are nine bit times, 25 ms, low; the stop bit is high
        self.s.set_baud(WAKE_BAUD)?;
        self.s.write(&[0x00])?;
        let sent = Duration::from_micros(10_000_000 / u64::from(WAKE_BAUD));
        self.s.flush_input()?;
        self.s.set_baud(K_BAUD)?;
        self.s.hold(TWUP.saturating_sub(sent));
        Ok(())
    }

    fn five_baud_init(&mut self, addr: u8) -> io::Result<()> {
        self.s.set_baud(K_BAUD)?;
        self.s.hold(IDLE_BEFORE_ADDRESS);
        // start bit (0), the eight bits least significant first, stop bit (1): low is a break, high the break let go
        let bits = std::iter::once(false)
            .chain((0..8).map(|i| addr >> i & 1 == 1))
            .chain(std::iter::once(true));
        let mut low = false;
        for bit in bits {
            if bit == low {
                // the line changes only when the level does
                self.s.set_break(!bit)?;
                low = !bit;
            }
            self.s.hold(FIVE_BAUD_BIT);
        }
        self.s.flush_input()
    }

    fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        for (i, b) in bytes.iter().enumerate() {
            if i > 0 {
                self.s.hold(P4);
            }
            self.s.write(&[*b])?;
            // the cable hears its own byte on the one wire: it is read back and taken off
            match self.s.read_byte(ECHO_WAIT)? {
                Some(e) if e == *b => {}
                Some(e) => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("the K-line echoed {e:02X} for {b:02X}: another device is sending on the line"),
                    ))
                }
                None => {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "the K-line gave no echo of a byte sent (is the cable plugged into the vehicle?)",
                    ))
                }
            }
        }
        Ok(())
    }

    fn recv(&mut self, timeout: Duration) -> io::Result<Option<u8>> {
        self.s.read_byte(timeout)
    }

    fn pause(&mut self, d: Duration) {
        self.s.hold(d);
    }

    fn now(&self) -> Duration {
        self.s.now()
    }

    fn name(&self) -> String {
        self.s.name()
    }

    fn wired(&self) -> bool {
        self.s.wired()
    }

    fn stand_in(&self) -> Option<StandIn> {
        self.s.stand_in()
    }
}

/// The speed bits of a termios c_cflag (linux's CBAUD).
#[cfg(unix)]
const CBAUD: libc::tcflag_t = 0o010017;

/// A serial port of this computer for `FtdiKline`, on a file descriptor the caller opened (and locked: `port::open_serial`'s
/// care applies): termios2's arbitrary baud rate (BOTHER), TIOCSBRK for the break, tcdrain for a write's end, the USB
/// serial driver's latency timer through sysfs. Nothing in the tests opens one.
#[cfg(unix)]
pub struct LinuxSerial {
    fd: std::os::fd::OwnedFd,
    name: String,
    start: Instant,
}

#[cfg(unix)]
impl LinuxSerial {
    /// The port `name` ("ttyUSB0") on `fd`, raw 8N1.
    pub fn new(fd: std::os::fd::OwnedFd, name: &str) -> io::Result<Self> {
        use std::os::fd::AsRawFd;
        let mut t: libc::termios = unsafe { std::mem::zeroed() };
        if unsafe { libc::tcgetattr(fd.as_raw_fd(), &mut t) } != 0 {
            return Err(io::Error::last_os_error());
        }
        unsafe { libc::cfmakeraw(&mut t) };
        t.c_cflag |= libc::CLOCAL | libc::CREAD;
        t.c_cc[libc::VMIN] = 0;
        t.c_cc[libc::VTIME] = 0;
        if unsafe { libc::tcsetattr(fd.as_raw_fd(), libc::TCSANOW, &t) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(LinuxSerial {
            fd,
            name: name.to_string(),
            start: Instant::now(),
        })
    }
}

#[cfg(unix)]
impl Serial for LinuxSerial {
    fn set_baud(&mut self, baud: u32) -> io::Result<()> {
        use std::os::fd::AsRawFd;
        let mut t: libc::termios2 = unsafe { std::mem::zeroed() };
        if unsafe { libc::ioctl(self.fd.as_raw_fd(), libc::TCGETS2, &mut t) } != 0 {
            return Err(io::Error::last_os_error());
        }
        t.c_cflag &= !CBAUD;
        t.c_cflag |= libc::BOTHER as libc::tcflag_t;
        t.c_ispeed = baud;
        t.c_ospeed = baud;
        if unsafe { libc::ioctl(self.fd.as_raw_fd(), libc::TCSETS2, &t) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        use std::os::fd::AsRawFd;
        let mut left = bytes;
        while !left.is_empty() {
            let n = unsafe { libc::write(self.fd.as_raw_fd(), left.as_ptr().cast(), left.len()) };
            if n < 0 {
                let e = io::Error::last_os_error();
                if e.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(e);
            }
            left = &left[n as usize..];
        }
        if unsafe { libc::tcdrain(self.fd.as_raw_fd()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn read_byte(&mut self, timeout: Duration) -> io::Result<Option<u8>> {
        use std::os::fd::AsRawFd;
        let mut p = libc::pollfd {
            fd: self.fd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let r = unsafe { libc::poll(&mut p, 1, timeout.as_millis().min(i32::MAX as u128) as i32) };
        if r < 0 {
            return Err(io::Error::last_os_error());
        }
        if r == 0 {
            return Ok(None);
        }
        let mut b = 0u8;
        let n = unsafe { libc::read(self.fd.as_raw_fd(), (&mut b as *mut u8).cast(), 1) };
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((n == 1).then_some(b))
    }

    fn set_break(&mut self, low: bool) -> io::Result<()> {
        use std::os::fd::AsRawFd;
        let r = unsafe {
            libc::ioctl(
                self.fd.as_raw_fd(),
                if low { libc::TIOCSBRK } else { libc::TIOCCBRK },
            )
        };
        if r != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn flush_input(&mut self) -> io::Result<()> {
        use std::os::fd::AsRawFd;
        if unsafe { libc::tcflush(self.fd.as_raw_fd(), libc::TCIFLUSH) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn hold(&mut self, d: Duration) {
        std::thread::sleep(d);
    }

    fn now(&self) -> Duration {
        self.start.elapsed()
    }

    /// The USB serial driver's latency timer to 1 ms (`/sys/bus/usb-serial/devices/NAME/latency_timer`), which needs the
    /// right to write there (a udev rule gives it); the line works without, a few milliseconds slower.
    fn low_latency(&mut self) -> io::Result<()> {
        if self.name.contains('/') || self.name.contains("..") {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "bad port name"));
        }
        std::fs::write(
            format!("/sys/bus/usb-serial/devices/{}/latency_timer", self.name),
            "1",
        )
    }

    fn name(&self) -> String {
        self.name.clone()
    }

    fn wired(&self) -> bool {
        true
    }
}

/// What a line event of the simulated cable was (for a test to read the timing off).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Baud(u32),
    Write(Vec<u8>),
    /// The transmit line pulled low (true) or let go (false).
    Break(bool),
    Flush,
}

/// A simulated pre-CAN engine computer on the K-line: answers as `SimCar::pre_can` does, framed as the protocol it speaks,
/// with the init of each kind, the waits of the standards, and a session that runs out after P3's maximum without a message.
pub struct SimEcu {
    car: crate::sim::SimCar,
    /// Which language it speaks: ISO 9141-2 (keywords 08 08, no StartCommunication) or ISO 14230.
    pub iso9141: bool,
    /// Its address in answers.
    pub address: u8,
    /// The first answer to the next request is "response pending" (7F xx 78) and the real one comes this long after.
    pub pending: Option<Duration>,
    /// Every whole request that reached it, with the time.
    pub heard: Vec<(Duration, Vec<u8>)>,
    /// How many sessions were started with it.
    pub inits: usize,
    /// A session is open.
    up: bool,
    last: Duration,
    buf: Vec<u8>,
    /// After a five-baud init's keywords: waiting for the inverted second keyword.
    awaiting_kb2: bool,
    awaiting_start: bool,
}

/// The longest idle a session survives, as the simulated module counts it.
const ECU_P3: Duration = Duration::from_secs(5);

impl SimEcu {
    pub fn new(car: crate::sim::SimCar, iso9141: bool) -> SimEcu {
        SimEcu {
            car,
            iso9141,
            address: 0x10,
            pending: None,
            heard: Vec::new(),
            inits: 0,
            up: false,
            last: Duration::ZERO,
            buf: Vec::new(),
            awaiting_kb2: false,
            awaiting_start: false,
        }
    }

    /// A module of this car on the line its protocol number says (3 is ISO 9141-2, 4 and 5 are ISO 14230; a car with no
    /// legacy protocol is taken as ISO 14230).
    pub fn for_car(car: crate::sim::SimCar) -> SimEcu {
        let iso = car.legacy_protocol() == Some(3);
        SimEcu::new(car, iso)
    }

    fn keywords(&self) -> [u8; 2] {
        if self.iso9141 {
            [0x08, 0x08]
        } else {
            [0xEF, 0x8F]
        }
    }

    /// The wake-up pattern of a fast init was seen.
    fn wake(&mut self) -> Vec<(Duration, Vec<u8>)> {
        self.buf.clear();
        self.up = false;
        self.awaiting_start = !self.iso9141;
        vec![]
    }

    /// The address a five-baud init sent, read from the break events (times and levels), sampled in the middle of each bit;
    /// the module answers 0x55 and its keywords.
    fn five_baud(&mut self, breaks: &[(Duration, bool)]) -> Vec<(Duration, Vec<u8>)> {
        let Some(&(t0, true)) = breaks.first() else {
            return vec![];
        };
        let level = |t: Duration| breaks.iter().rev().find(|e| e.0 <= t).is_some_and(|e| e.1);
        let mut addr = 0u8;
        for i in 0..8u32 {
            let mid = t0 + FIVE_BAUD_BIT * (i + 1) + FIVE_BAUD_BIT / 2;
            if !level(mid) {
                addr |= 1 << i;
            }
        }
        self.buf.clear();
        self.up = false;
        if addr != FUNCTIONAL && addr != self.address {
            return vec![];
        }
        let k = self.keywords();
        self.awaiting_kb2 = true;
        vec![
            (Duration::from_millis(60), vec![0x55]),
            (Duration::from_millis(70), vec![k[0]]),
            (Duration::from_millis(75), vec![k[1]]),
        ]
    }

    /// One byte from the tester at `now`; what the module sends back, each with its delay after this byte.
    fn byte(&mut self, b: u8, now: Duration) -> Vec<(Duration, Vec<u8>)> {
        if self.awaiting_kb2 {
            self.awaiting_kb2 = false;
            if b == !self.keywords()[1] {
                self.up = true;
                self.last = now;
                self.inits += 1;
                return vec![(Duration::from_millis(30), vec![!FUNCTIONAL])];
            }
            return vec![];
        }
        self.buf.push(b);
        let want = if self.iso9141 {
            if self.buf.len() < 4 {
                return vec![];
            }
            // the header, the service and what it takes (a PID, a test ID, a PID and a frame number), the checksum
            4 + match self.buf[3] {
                0x01 | 0x06 | 0x09 => 2,
                0x02 => 3,
                _ => 1,
            }
        } else {
            match total_len(&self.buf) {
                Some(n) => n,
                None => return vec![],
            }
        };
        if self.buf.len() < want {
            return vec![];
        }
        let msg = std::mem::take(&mut self.buf);
        if checksum(&msg[..msg.len() - 1]) != msg[msg.len() - 1] {
            return vec![];
        }
        let h = if self.iso9141 {
            3
        } else {
            header_len(msg[0]) + usize::from(msg[0] & 0x3F == 0)
        };
        let data = msg[h..msg.len() - 1].to_vec();
        self.heard.push((now, data.clone()));
        let reply = |this: &Self, d: &[u8]| this.frame(d);
        if self.awaiting_start {
            self.awaiting_start = false;
            if data == [0x81] {
                self.up = true;
                self.last = now;
                self.inits += 1;
                let k = self.keywords();
                return vec![(Duration::from_millis(30), reply(self, &[0xC1, k[0], k[1]]))];
            }
            return vec![];
        }
        if !self.up || now.saturating_sub(self.last) >= ECU_P3 {
            self.up = false; // the session ran out: no answer until an init
            return vec![];
        }
        self.last = now;
        let svc = data[0];
        let payloads = match svc {
            0x3E if !self.iso9141 => vec![vec![0x7E]],
            0x01 | 0x02 | 0x03 | 0x04 | 0x06 | 0x07 | 0x09 | 0x0A => {
                self.car.legacy_payloads(&data)
            }
            _ => vec![vec![0x7F, svc, 0x11]],
        };
        if payloads.is_empty() {
            return vec![];
        }
        let mut out: Vec<(Duration, Vec<u8>)> = payloads
            .iter()
            .enumerate()
            .map(|(i, p)| (Duration::from_millis(30 + 20 * i as u64), reply(self, p)))
            .collect();
        if let Some(after) = self.pending.take() {
            out[0].0 = after;
            out.insert(
                0,
                (Duration::from_millis(30), reply(self, &[0x7F, svc, 0x78])),
            );
        }
        out
    }

    fn frame(&self, d: &[u8]) -> Vec<u8> {
        let mut b = if self.iso9141 {
            vec![0x48, 0x6B, self.address]
        } else if d.len() <= SHORT {
            vec![0x80 | d.len() as u8, TESTER, self.address]
        } else {
            vec![0x80, TESTER, self.address, d.len() as u8]
        };
        b.extend_from_slice(d);
        b.push(checksum(&b));
        b
    }
}

/// The simulated serial line: a virtual clock, the cable's echo, and `SimEcu` on the other end. Nothing real is opened or
/// waited for.
pub struct FakeSerial {
    pub clock: Duration,
    baud: u32,
    rx: VecDeque<(Duration, u8)>,
    /// Everything done to the line, with the time.
    pub events: Vec<(Duration, Event)>,
    /// The level changes since the last flush (what the module reads the address from), and all of them so far.
    breaks: Vec<(Duration, bool)>,
    break_log: Vec<(Duration, bool)>,
    pub ecu: SimEcu,
    /// The cable echoes what it sends (the K-line is one wire).
    pub echo: bool,
    /// The echo of the byte at this index of the bytes written (counting all) comes back wrong.
    pub corrupt_echo_at: Option<usize>,
    written: usize,
    pub latency_set: bool,
}

impl FakeSerial {
    pub fn new(ecu: SimEcu) -> FakeSerial {
        FakeSerial {
            clock: Duration::from_secs(10),
            baud: 0,
            rx: VecDeque::new(),
            events: Vec::new(),
            breaks: Vec::new(),
            break_log: Vec::new(),
            ecu,
            echo: true,
            corrupt_echo_at: None,
            written: 0,
            latency_set: false,
        }
    }

    /// A byte's time on the line: ten bits.
    fn byte_time(&self) -> Duration {
        Duration::from_micros(10_000_000 / u64::from(self.baud.max(1)))
    }

    fn queue(&mut self, from: Duration, replies: Vec<(Duration, Vec<u8>)>) {
        let mut at = from;
        for (delay, bytes) in replies {
            at = at.max(from + delay);
            for b in bytes {
                self.rx.push_back((at, b));
                at += Duration::from_micros(10_000_000 / u64::from(K_BAUD));
            }
        }
    }

    /// The five-baud address as the break events show it: (the time each level change came, what it changed to).
    pub fn break_log(&self) -> &[(Duration, bool)] {
        &self.break_log
    }

    /// How many bytes are waiting unread (an echo left on the line would show).
    pub fn waiting(&self) -> usize {
        self.rx.len()
    }
}

impl Serial for FakeSerial {
    fn set_baud(&mut self, baud: u32) -> io::Result<()> {
        self.baud = baud;
        self.events.push((self.clock, Event::Baud(baud)));
        Ok(())
    }

    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.events.push((self.clock, Event::Write(bytes.to_vec())));
        for b in bytes {
            self.clock += self.byte_time();
            let at = self.clock;
            if self.echo {
                let e = if self.corrupt_echo_at == Some(self.written) {
                    !*b
                } else {
                    *b
                };
                self.rx.push_back((at, e));
            }
            self.written += 1;
            let replies = if self.baud == WAKE_BAUD && *b == 0 {
                self.ecu.wake()
            } else {
                self.ecu.byte(*b, at)
            };
            self.queue(at, replies);
        }
        Ok(())
    }

    fn read_byte(&mut self, timeout: Duration) -> io::Result<Option<u8>> {
        let deadline = self.clock + timeout;
        match self.rx.front() {
            Some(&(at, b)) if at <= deadline => {
                self.rx.pop_front();
                self.clock = self.clock.max(at);
                Ok(Some(b))
            }
            _ => {
                self.clock = deadline;
                Ok(None)
            }
        }
    }

    fn set_break(&mut self, low: bool) -> io::Result<()> {
        self.events.push((self.clock, Event::Break(low)));
        self.breaks.push((self.clock, low));
        Ok(())
    }

    fn flush_input(&mut self) -> io::Result<()> {
        self.events.push((self.clock, Event::Flush));
        self.rx.clear();
        // a five-baud address is complete when the line is flushed after it: the module has read it off the breaks
        if !self.breaks.is_empty() {
            let breaks = std::mem::take(&mut self.breaks);
            let replies = self.ecu.five_baud(&breaks);
            self.queue(self.clock, replies);
            self.break_log.extend(breaks);
        }
        Ok(())
    }

    fn hold(&mut self, d: Duration) {
        self.clock += d;
    }

    fn now(&self) -> Duration {
        self.clock
    }

    fn low_latency(&mut self) -> io::Result<()> {
        self.latency_set = true;
        Ok(())
    }

    fn name(&self) -> String {
        "the simulated K-line cable".into()
    }

    fn stand_in(&self) -> Option<StandIn> {
        Some(StandIn::Sim)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{SimCar, VIN};

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn line(n: u8, iso9141: bool) -> FtdiKline<FakeSerial> {
        let ecu = SimEcu::for_car(SimCar::pre_can(n));
        assert_eq!(
            ecu.iso9141, iso9141,
            "the sim's line follows the car's protocol"
        );
        FtdiKline::new(FakeSerial::new(ecu)).unwrap()
    }

    fn fast() -> KwpLink<FtdiKline<FakeSerial>> {
        KwpLink::connect(line(5, false), KnownBus::Kline, Init::Fast).unwrap()
    }

    fn five_baud() -> KwpLink<FtdiKline<FakeSerial>> {
        KwpLink::connect(line(3, true), KnownBus::Kline, Init::FiveBaud).unwrap()
    }

    fn sim(l: &mut KwpLink<FtdiKline<FakeSerial>>) -> &mut FakeSerial {
        l.transport().serial()
    }

    /// ICA-169: a simulated KWP2000 vehicle on a fast init reads its codes and live data over the fake FTDI line.
    #[test]
    fn a_pre_can_vehicle_is_read_over_a_fast_init() {
        let mut l = fast();
        assert_eq!(l.protocol(), Protocol::KwpFast);
        assert!(sim(&mut l).latency_set, "the latency timer was asked for");
        assert_eq!(l.stand_in(), Some(StandIn::Sim));
        let speed = crate::j1979::read(&mut l, 0x0D).unwrap();
        assert!(!speed.is_empty(), "{speed:?}");
        let rpm = crate::j1979::read(&mut l, 0x0C).unwrap();
        assert!(!rpm.is_empty());
        let codes = crate::j1979::dtcs(&mut l, crate::j1979::DtcKind::Stored).unwrap();
        assert!(
            !codes.is_empty() && codes.iter().all(|c| c.2.iter().all(|s| s.len() == 5)),
            "{codes:?}"
        );
        assert_eq!(crate::j1979::vin(&mut l).unwrap().as_deref(), Some(VIN));
        // the wake-up: one 0x00 at 360 baud, then 10400 again, then StartCommunication with ISO 14230's headers
        let ev = sim(&mut l).events.clone();
        let at = ev.iter().position(|e| e.1 == Event::Baud(360)).unwrap();
        assert_eq!(ev[at + 1].1, Event::Write(vec![0x00]));
        assert_eq!(ev[at + 2].1, Event::Flush);
        assert_eq!(ev[at + 3].1, Event::Baud(10400));
        let heard = &sim(&mut l).ecu.heard;
        assert_eq!(heard[0].1, vec![0x81]);
        assert_eq!(heard[1].1, vec![0x01, 0x00]);
    }

    /// ICA-169: a five-baud init sends the address 33 as a start bit, eight bits least significant first and a stop bit,
    /// 200 ms each, on the break line; the keywords 08 08 make it ISO 9141-2 and its `68 6A F1` messages.
    #[test]
    fn the_five_baud_init_keeps_its_bit_timing() {
        let mut l = five_baud();
        assert_eq!(l.protocol(), Protocol::Iso9141);
        let b = sim(&mut l).break_log().to_vec();
        // 33 = 0011 0011: low (start) 200 ms, bits 0-1 high 400, bits 2-3 low 400, bits 4-5 high 400, bits 6-7 low 400, stop high
        assert_eq!(b.len(), 6, "{b:?}");
        let t0 = b[0].0;
        let want = [
            (0, true),
            (200, false),
            (600, true),
            (1000, false),
            (1400, true),
            (1800, false),
        ];
        for (got, (at, low)) in b.iter().zip(want) {
            assert_eq!((got.0 - t0, got.1), (ms(at), low));
        }
        // the whole address takes two seconds, with the idle time of 300 ms before it
        let ev = sim(&mut l).events.clone();
        let flush = ev.iter().position(|e| e.1 == Event::Flush).unwrap();
        assert_eq!(ev[flush].0 - t0, ms(2000));
        assert!(t0 - ev.iter().find(|e| e.1 == Event::Baud(10400)).unwrap().0 >= ms(300));
        // the messages after it have the ISO 9141-2 header, and the module saw only whole requests
        let heard = sim(&mut l).ecu.heard.clone();
        assert_eq!(heard[0].1, vec![0x01, 0x00]);
        let codes = crate::j1979::dtcs(&mut l, crate::j1979::DtcKind::Stored).unwrap();
        assert!(!codes.is_empty(), "{codes:?}");
        let live = crate::j1979::read(&mut l, 0x0C).unwrap();
        assert!(!live.is_empty());
        let writes: Vec<Vec<u8>> = sim(&mut l)
            .events
            .iter()
            .filter_map(|e| match &e.1 {
                Event::Write(w) => Some(w.clone()),
                _ => None,
            })
            .collect();
        // the first request, a byte at a time: 68 6A F1 01 00 and its checksum
        assert!(writes
            .windows(6)
            .any(|w| w.iter().map(|b| b[0]).collect::<Vec<_>>()
                == [0x68, 0x6A, 0xF1, 0x01, 0x00, 0xC4]));
    }

    /// The cable's echo of every byte sent is read back and taken off: nothing is left on the line to be taken for the
    /// answer, a byte echoed wrong is another device on the line, and one not echoed is a cable not plugged in.
    #[test]
    fn the_echo_is_taken_off() {
        let mut l = fast();
        l.request(&[0x01, 0x0C]).unwrap();
        assert_eq!(sim(&mut l).waiting(), 0, "no echo or answer byte left");
        let writes = sim(&mut l)
            .events
            .iter()
            .filter(|e| matches!(e.1, Event::Write(_)))
            .count();
        assert!(writes > 8, "a byte at a time: {writes}");
        // P4 between the bytes of a request
        let at: Vec<Duration> = sim(&mut l)
            .events
            .iter()
            .filter(|e| matches!(e.1, Event::Write(_)))
            .map(|e| e.0)
            .collect();
        let last = at.len() - 1;
        assert!(at[last] - at[last - 1] >= P4);

        let mut s = FakeSerial::new(SimEcu::new(SimCar::pre_can(5), false));
        s.corrupt_echo_at = Some(2);
        let e = KwpLink::connect(FtdiKline::new(s).unwrap(), KnownBus::Kline, Init::Fast)
            .err()
            .unwrap();
        assert!(e.to_string().contains("another device"), "{e}");
        let mut s = FakeSerial::new(SimEcu::new(SimCar::pre_can(5), false));
        s.echo = false;
        let e = KwpLink::connect(FtdiKline::new(s).unwrap(), KnownBus::Kline, Init::Fast)
            .err()
            .unwrap();
        assert!(e.to_string().contains("no echo"), "{e}");
    }

    /// ICA-169: a request that would change the vehicle is refused, on a vehicle switched to read-only, before it reaches the
    /// line; reads go.
    #[test]
    fn a_read_only_vehicle_gets_nothing_that_changes_it() {
        crate::lock::switch_for_test(&[VIN]);
        let mut l = fast();
        let before = sim(&mut l).events.len();
        let heard = sim(&mut l).ecu.heard.len();
        let e = l.request(&[0x04]).unwrap_err();
        assert!(matches!(e, ObdError::ReadOnly(_)), "{e}");
        // (the check read the VIN to know whose switch to look at; clearing codes went out nowhere)
        let ecu = &sim(&mut l).ecu;
        assert!(
            !ecu.heard[heard..].iter().any(|h| h.1 == [0x04]),
            "{:?}",
            ecu.heard
        );
        assert!(sim(&mut l).events.len() >= before);
        assert!(l.request(&[0x01, 0x0C]).is_ok(), "reads go");
        // KWP2000's writing services are refused too (they are not on the allow-list of reads)
        let heard = sim(&mut l).ecu.heard.len();
        for w in [
            &[0x14u8, 0xFF, 0x00][..],
            &[0x2E, 0x01, 0x02],
            &[0x3B, 0x01, 0x02],
            &[0x31, 0x01],
            &[0x27, 0x01],
            &[0x34, 0x00],
        ] {
            assert!(crate::lock::changes_vehicle(w), "{w:02X?}");
            let e = l.request(w).unwrap_err();
            assert!(matches!(e, ObdError::ReadOnly(_)), "{w:02X?}: {e}");
        }
        // (each check reads the VIN to know whose switch to look at; no write service went out)
        assert!(
            sim(&mut l).ecu.heard[heard..]
                .iter()
                .all(|h| !crate::lock::changes_vehicle(&h.1)),
            "{:?}",
            sim(&mut l).ecu.heard
        );
        crate::lock::switch_for_test(&[]);
        // a session read-only is refused too, VIN or not
        let mut l = fast();
        crate::lock::hold_session_read_only();
        let heard = sim(&mut l).ecu.heard.len();
        let e = l.request(&[0x04]).unwrap_err();
        assert!(matches!(e, ObdError::ReadOnly(_)), "{e}");
        assert!(sim(&mut l).ecu.heard[heard..]
            .iter()
            .all(|h| !crate::lock::changes_vehicle(&h.1)));
    }

    /// The bus a vehicle is on, from its profile and record together: CAN or J1850 from either wins over K-line.
    #[test]
    fn a_known_can_vehicle_is_never_taken_for_k_line() {
        let mut r = crate::record::Record {
            last_protocol: Some(4),
            ..Default::default()
        };
        assert_eq!(KnownBus::resolve(None, Some(&r)), KnownBus::Kline);
        assert_eq!(KnownBus::resolve(Some("kwp2000"), None), KnownBus::Kline);
        assert_eq!(KnownBus::resolve(Some("hs-can"), Some(&r)), KnownBus::Can);
        assert_eq!(KnownBus::resolve(Some("j1850"), Some(&r)), KnownBus::J1850);
        r.last_protocol = Some(7);
        assert_eq!(KnownBus::resolve(Some("kline"), Some(&r)), KnownBus::Can);
        assert_eq!(KnownBus::resolve(None, None), KnownBus::Unknown);
        assert_eq!(KnownBus::resolve(Some("?"), Some(&r)), KnownBus::Can);
    }

    /// Service 06 on the simulated K-line gives every result of a test, and the sim's line follows the car's protocol.
    #[test]
    fn the_sim_gives_every_result_of_a_test() {
        let mut ecu = SimEcu::for_car(SimCar::pre_can(5));
        assert!(!ecu.iso9141);
        assert!(SimEcu::for_car(SimCar::pre_can(3)).iso9141);
        let all = ecu.car.legacy_payloads(&[0x06, 0x01]);
        assert_eq!(all.len(), 2);
        assert_eq!(all[1][2], 0x02);
    }

    /// A transport that plays bytes from a script (and an endless stream when `stream` is set).
    struct Script {
        bytes: VecDeque<u8>,
        stream: bool,
        sent: Vec<u8>,
    }
    impl Transport for Script {
        fn fast_init(&mut self) -> io::Result<()> {
            Ok(())
        }
        fn five_baud_init(&mut self, _: u8) -> io::Result<()> {
            Ok(())
        }
        fn send(&mut self, b: &[u8]) -> io::Result<()> {
            self.sent.extend_from_slice(b);
            Ok(())
        }
        fn recv(&mut self, _: Duration) -> io::Result<Option<u8>> {
            Ok(if self.stream {
                Some(0x41)
            } else {
                self.bytes.pop_front()
            })
        }
        fn pause(&mut self, _: Duration) {}
        fn now(&self) -> Duration {
            Duration::from_secs(100)
        }
        fn name(&self) -> String {
            "script".into()
        }
    }

    fn scripted(mode: Mode, bytes: &[u8], stream: bool) -> KwpLink<Script> {
        KwpLink {
            t: Script {
                bytes: bytes.iter().copied().collect(),
                stream,
                sent: vec![],
            },
            timing: Timing::default(),
            init: Init::Fast,
            mode,
            protocol: Protocol::KwpFast,
            up: true,
            last: Duration::ZERO,
            ecu: 0,
            inits: 1,
            sent: VecDeque::new(),
        }
    }

    fn kwp_msg(src: u8, d: &[u8], good: bool) -> Vec<u8> {
        let mut m = vec![0x80 | d.len() as u8, 0xF1, src];
        m.extend_from_slice(d);
        let c = checksum(&m);
        m.push(if good { c } else { c ^ 0xFF });
        m
    }

    /// A line that streams bytes never ends an ISO 9141 read: it is cut, and a garbled message keeps the good ones.
    #[test]
    fn a_stream_and_a_garbled_message_do_not_hang_or_lose_answers() {
        let mut l = scripted(Mode::Iso9141, &[], true);
        let e = l.read_message(Duration::from_millis(50)).unwrap_err();
        assert!(matches!(e, ObdError::Garbled(_)), "{e}");

        let mut bytes = kwp_msg(0x10, &[0x41, 0x00, 0xBE], false);
        bytes.extend(kwp_msg(0x18, &[0x41, 0x00, 0x80], true));
        let mut l = scripted(Mode::Kwp, &bytes, false);
        let a = l.exchange(&[0x01, 0x00]).unwrap();
        assert_eq!(a.len(), 1, "{a:?}");
        assert_eq!(a[0].from, "18");
        // only garbage: the error says so
        let bytes = kwp_msg(0x10, &[0x41, 0x00], false);
        let mut l = scripted(Mode::Kwp, &bytes, false);
        assert!(matches!(
            l.exchange(&[0x01, 0x00]),
            Err(ObdError::Garbled(_))
        ));
        // a module that never stops answering is read for only so many messages
        let mut bytes = Vec::new();
        for _ in 0..40 {
            bytes.extend(kwp_msg(0x10, &[0x41, 0x00], true));
        }
        let mut l = scripted(Mode::Kwp, &bytes, false);
        assert_eq!(l.exchange(&[0x01, 0x00]).unwrap().len(), MAX_ANSWERS);
    }

    /// ICA-169: a K-line init goes only to a vehicle known to be on the K-line: one recorded or profiled as CAN (or J1850),
    /// or not known at all, is sent nothing, not a wake-up byte or a break.
    #[test]
    fn a_vehicle_that_is_can_gets_no_k_line_init() {
        for known in [KnownBus::Can, KnownBus::J1850, KnownBus::Unknown] {
            for init in [Init::Fast, Init::FiveBaud] {
                let mut k = line(5, false);
                let e = KwpLink::connect(&mut k, known, init).err().unwrap();
                assert!(matches!(e, ObdError::Adapter(_)), "{e}");
                // the line saw nothing at all after it was set up (the rate, once)
                assert_eq!(k.serial().events.len(), 1, "{:?}", k.serial().events);
                assert!(k.serial().break_log().is_empty() && k.serial().ecu.heard.is_empty());
            }
        }
        let e = KwpLink::connect(
            FtdiKline::new(FakeSerial::new(SimEcu::new(SimCar::new(), false))).unwrap(),
            KnownBus::Can,
            Init::Fast,
        )
        .err()
        .unwrap()
        .to_string();
        assert!(e.contains("CAN") && e.contains("pin 7"), "{e}");
        // what says a vehicle is on which
        assert_eq!(KnownBus::from_protocol_number(Some(6)), KnownBus::Can);
        assert_eq!(KnownBus::from_protocol_number(Some(4)), KnownBus::Kline);
        assert_eq!(KnownBus::from_protocol_number(Some(2)), KnownBus::J1850);
        assert_eq!(KnownBus::from_protocol_number(None), KnownBus::Unknown);
        assert_eq!(KnownBus::from_profile("hs-can"), KnownBus::Can);
        assert_eq!(KnownBus::from_profile("KWP2000"), KnownBus::Kline);
        assert_eq!(KnownBus::from_profile("something"), KnownBus::Unknown);
    }

    /// P3: a session kept inside it by a TesterPresent goes on; one left idle past it is started again, once.
    #[test]
    fn the_session_is_kept_inside_p3_and_started_again_when_it_ran_out() {
        let mut l = fast();
        assert_eq!(l.inits(), 1);
        for _ in 0..3 {
            sim(&mut l).clock += Duration::from_millis(3000);
            l.keep_alive().unwrap();
            assert_eq!(l.inits(), 1);
        }
        assert!(
            sim(&mut l)
                .ecu
                .heard
                .iter()
                .filter(|h| h.1 == [0x3E, 0x01])
                .count()
                >= 3
        );
        // not idle long enough: nothing sent
        let n = sim(&mut l).ecu.heard.len();
        l.keep_alive().unwrap();
        assert_eq!(sim(&mut l).ecu.heard.len(), n);
        l.request(&[0x01, 0x0C]).unwrap();
        assert_eq!(sim(&mut l).ecu.inits, 1);
        // left alone for longer than the module waits
        sim(&mut l).clock += Duration::from_secs(6);
        l.request(&[0x01, 0x0C]).unwrap();
        assert_eq!((l.inits(), sim(&mut l).ecu.inits), (2, 2));
    }

    /// P2*: a "response pending" (7F xx 78) is waited out for the answer after it; a request too soon after the last one is
    /// held back to P3's minimum.
    #[test]
    fn response_pending_and_the_gap_between_requests() {
        let mut l = fast();
        sim(&mut l).ecu.pending = Some(Duration::from_millis(1500));
        let a = l.request(&[0x01, 0x0C]).unwrap();
        assert_eq!(a[0].data[0], 0x41, "{a:?}");
        let ev = sim(&mut l).events.clone();
        let writes: Vec<Duration> = ev
            .iter()
            .filter(|e| matches!(&e.1, Event::Write(w) if w == &[0xC2]))
            .map(|e| e.0)
            .collect();
        assert!(!writes.is_empty());
        let heard = sim(&mut l).ecu.heard.clone();
        let gap = heard[heard.len() - 1].0 - heard[heard.len() - 2].0;
        assert!(gap >= Timing::default().p3_min, "{gap:?}");
    }

    /// A module not asked by a CAN ID, and no CAN module reached: the K-line has its own addresses (waiting for ICA-108).
    #[test]
    fn the_k_line_reaches_no_can_module() {
        let mut l = fast();
        assert_eq!(l.reach(), Reach::default());
        assert_eq!(l.reach(), Reach::of(Protocol::Iso9141));
        let before = sim(&mut l).events.len();
        let e = l.request_to(0x7E0, 0x7E8, &[0x01, 0x00]).unwrap_err();
        assert!(e.to_string().contains("K-line address"), "{e}");
        assert_eq!(sim(&mut l).events.len(), before, "nothing went out");
    }
}
