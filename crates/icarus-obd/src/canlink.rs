//! Diagnostics through a Linux CAN interface (SocketCAN: a CANable, or any adapter Linux shows as `can0`), as a `Link`.
//! Icarus speaks ISO 15765-2 (ISO-TP) over raw CAN frames itself (no kernel `can-isotp` module): single frames, first and
//! consecutive frames with their sequence numbers, flow control both ways (block size, gap, "wait"), and ISO 15765's
//! waits. OBD-II's broadcast goes to 7DF (18DB33F1 on 29-bit CAN) and every module's answer is gathered; a request to one
//! module goes to its request ID and only its answer ID is read.
//!
//! The link is written against `Frames`, raw frames in and out, so the tests drive it with the simulated vehicle on an
//! in-memory bus (`SimBus`); `socketcan::CanSocket` is the real one. As on every link to a vehicle, a request that would
//! change a vehicle switched to read-only is refused before any frame is sent (`lock`).
//!
//! A bus in trouble is not sent on (ICA-107). An interface set to another bit rate than the vehicle's puts an error on the
//! bus with every frame it sends, and the modules that see it can set lost-communication codes (U0100 and the like). So
//! before the first frame the link asks the frames for their error reports (`Frames::watch_errors`) and for the
//! interface's own state (`Frames::link_state`). Bus-off and down are refused with nothing sent; so are the warning
//! level and error-passive, unless the counters show only what a frame nobody acknowledged leaves (no receive errors,
//! transmit at 128 or under: the ignition was off, or the plug not seated), in which case the one first request goes.
//! After that, an error report (`Frames::take_trouble`: no acknowledgment, a protocol error, the controller's state
//! getting worse, bus-off) stops the link for good: the connect ends without its second try, a message being sent ends
//! between two frames, and every later request (a hand-back too) is refused with why and what to check. A new
//! connection starts over, so a recording that lost the bus at key-off asks once each time it tries and goes on when
//! something answers; an interface at the wrong rate is left with receive errors or a transmit counter past 128, and is
//! refused from then on. A controller only coming back down (error-passive to the warning level to error-active) is not
//! trouble. Only a SocketCAN socket reports any of this; the Mongoose's frames and the simulated bus report none unless
//! a test makes them.

use crate::bus::Frame;
use crate::elm::{Answer, ObdError, Protocol};
use crate::link::{Link, Reach};
use crate::sim::SimCar;
use icarus_core::moddata::capture::answer_ext;
use std::collections::{BTreeSet, VecDeque};
use std::io;
use std::time::{Duration, Instant};

/// Raw CAN frames in and out: a SocketCAN socket (`socketcan::CanSocket`) or the simulated bus (`SimBus`).
pub trait Frames {
    /// Puts one frame on the bus.
    fn send(&mut self, f: &Frame) -> io::Result<()>;
    /// The next frame from the bus, waiting up to `timeout`; None when none came in that time.
    fn recv(&mut self, timeout: Duration) -> io::Result<Option<Frame>>;
    /// The voltage at the OBD port (the vehicle's battery) measured now, when the frame source can measure it: a raw-CAN
    /// source on a cable that reads pin 16 (the OpenPort does) could. None by default: a SocketCAN interface and the
    /// Mongoose driver measure nothing, and the write paths refuse a link whose battery is not known.
    fn voltage(&mut self) -> Option<f64> {
        None
    }
    /// Whether the interface or port these frames come through, as it was opened, is a cable all the way (`Link::wired`).
    /// Not unless it can tell.
    fn wired(&self) -> bool {
        false
    }
    /// Asks the frame source to report trouble on the bus from now on (ICA-107: a SocketCAN socket's error frames, which
    /// it does not get unasked). The link calls it before its first frame; an error means it cannot, and nothing is sent.
    fn watch_errors(&mut self) -> io::Result<()> {
        Ok(())
    }
    /// The trouble on the bus reported since this was last asked (ICA-107), taken: after it the link sends nothing more.
    /// None by default: a source that reports none.
    fn take_trouble(&mut self) -> Option<BusTrouble> {
        None
    }
    /// What the interface itself says of its state and error counters now (ICA-107; SocketCAN: over rtnetlink). None
    /// when it has none to tell (a vcan, a cable with no such report).
    fn link_state(&mut self) -> Option<crate::socketcan::LinkState> {
        None
    }
    /// The most data bytes a frame on this source may carry (ICA-190): 64 on an interface set up for CAN FD frames, whose
    /// ISO-TP then uses frames longer than eight bytes (`isotpfd`). None: classic frames only.
    fn fd_len(&self) -> Option<usize> {
        None
    }
    /// Notes on frames the source lost before they were read (a cable's inbox that overflowed), taken: the link adds them
    /// to its own `take_dropped`. None by default: a source that loses none, or cannot tell.
    fn take_dropped(&mut self) -> Vec<String> {
        Vec::new()
    }
}

/// The frames of a source held elsewhere (a test keeps its simulated bus to look at after the link is gone).
impl<F: Frames + ?Sized> Frames for &mut F {
    fn send(&mut self, f: &Frame) -> io::Result<()> {
        (**self).send(f)
    }
    fn recv(&mut self, timeout: Duration) -> io::Result<Option<Frame>> {
        (**self).recv(timeout)
    }
    fn voltage(&mut self) -> Option<f64> {
        (**self).voltage()
    }
    fn wired(&self) -> bool {
        (**self).wired()
    }
    fn watch_errors(&mut self) -> io::Result<()> {
        (**self).watch_errors()
    }
    fn take_trouble(&mut self) -> Option<BusTrouble> {
        (**self).take_trouble()
    }
    fn link_state(&mut self) -> Option<crate::socketcan::LinkState> {
        (**self).link_state()
    }
    fn fd_len(&self) -> Option<usize> {
        (**self).fd_len()
    }
    fn take_dropped(&mut self) -> Vec<String> {
        (**self).take_dropped()
    }
}

/// A boxed frame source (`connect::Devices` hands over a SocketCAN socket, or a test's simulated bus, so).
impl<F: Frames + ?Sized> Frames for Box<F> {
    fn send(&mut self, f: &Frame) -> io::Result<()> {
        (**self).send(f)
    }
    fn recv(&mut self, timeout: Duration) -> io::Result<Option<Frame>> {
        (**self).recv(timeout)
    }
    fn voltage(&mut self) -> Option<f64> {
        (**self).voltage()
    }
    fn wired(&self) -> bool {
        (**self).wired()
    }
    fn watch_errors(&mut self) -> io::Result<()> {
        (**self).watch_errors()
    }
    fn take_trouble(&mut self) -> Option<BusTrouble> {
        (**self).take_trouble()
    }
    fn link_state(&mut self) -> Option<crate::socketcan::LinkState> {
        (**self).link_state()
    }
    fn fd_len(&self) -> Option<usize> {
        (**self).fd_len()
    }
    fn take_dropped(&mut self) -> Vec<String> {
        (**self).take_dropped()
    }
}

/// What the interface reports of the bus (ICA-107: SocketCAN's error frames, `socketcan::trouble_in`). Each is a
/// reason to stop sending, but for the controller's state where it is no worse than it was (`level`: a controller
/// coming back down) and `Recovered`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BusTrouble {
    /// Nothing on the bus acknowledged the frame Icarus sent: the ignition off, the plug not seated, or a wrong bit
    /// rate.
    NoAck,
    /// A protocol error on the bus (a bit, stuffing or form error).
    Protocol,
    /// The interface's controller reached the error-warning level (an error counter at 96 or more).
    ErrorWarning,
    /// The controller went error-passive (an error counter at 128 or more).
    ErrorPassive,
    /// The controller took itself off the bus.
    BusOff,
    /// The controller is back to error-active: no trouble, and the level a later report is measured against.
    Recovered,
}

impl BusTrouble {
    /// What the interface reported, in words.
    pub fn words(self) -> &'static str {
        match self {
            BusTrouble::NoAck => {
                "that nothing acknowledged its frame (the ignition is off, the plug is not seated, or the bit rate is \
                 wrong)"
            }
            BusTrouble::Protocol => "a protocol error on the bus (a bit, stuffing or form error)",
            BusTrouble::ErrorWarning => "that its controller reached the error-warning level",
            BusTrouble::ErrorPassive => "that its controller went error-passive",
            BusTrouble::BusOff => "that its controller went bus-off",
            BusTrouble::Recovered => "that its controller is error-active again",
        }
    }

    /// The controller's level a state report names: 0 error-active, 1 the warning level, 2 error-passive. None for
    /// what is no level but an event (and bus-off, which is always trouble).
    fn level(self) -> Option<u8> {
        match self {
            BusTrouble::Recovered => Some(0),
            BusTrouble::ErrorWarning => Some(1),
            BusTrouble::ErrorPassive => Some(2),
            BusTrouble::NoAck | BusTrouble::Protocol | BusTrouble::BusOff => None,
        }
    }

    /// What to do about it, for the interface `name`: an unacknowledged frame is first of all the ignition or the
    /// plug, anything else the bit rate.
    fn advice(self, name: &str) -> String {
        match self {
            BusTrouble::NoAck => format!(
                "A new connection asks again with one request (a recording tries by itself, and goes on once \
                 something answers). With the ignition on and the plug seated, check the rate with `ip -details link \
                 show {name}` (OBD-II vehicles: 500000, a few 250000)"
            ),
            _ => check_the_rate(name),
        }
    }
}

/// What to check when a bus is in trouble (ICA-107), for the interface `name`.
fn check_the_rate(name: &str) -> String {
    format!(
        "An interface set to another bit rate than the vehicle's does this, and sending on can set lost-communication \
         codes (U0100 and the like) in other modules: check the rate with `ip -details link show {name}` (OBD-II \
         vehicles: 500000, a few 250000), set it with the interface down, and connect again"
    )
}

/// The controller's level (`BusTrouble::level`) an interface starts a connection at, from what the kernel says of it.
fn level_of(state: &crate::socketcan::LinkState) -> u8 {
    match state.state {
        Some(crate::socketcan::CanState::ErrorWarning) => 1,
        Some(crate::socketcan::CanState::ErrorPassive) => 2,
        _ => 0,
    }
}

/// ISO-TP's waits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timing {
    /// How long a module has to start answering, and on a broadcast how long after the last answer the link still listens
    /// for another module's (an ELM327's default wait).
    pub answer: Duration,
    /// How much longer a module that said "response pending" (7F xx 78) may take each time (ISO 14229's P2*).
    pub pending: Duration,
    /// The longest gap inside one message: to the next consecutive frame (ISO 15765-2's N_Cr), or to the flow control
    /// after a first frame Icarus sent (N_Bs).
    pub frame: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            answer: Duration::from_millis(200),
            pending: Duration::from_secs(5),
            frame: Duration::from_secs(1),
        }
    }
}

/// What a frame is filled up to eight bytes with (ISO 15765-4 sends every diagnostic frame eight bytes long).
const PAD: u8 = 0x00;
/// The most "wait" flow controls Icarus takes before giving up on a module (ISO 15765-2's N_WFTmax).
const MAX_WAITS: usize = 10;
/// OBD-II's broadcast on 11-bit and on 29-bit CAN.
const FUNCTIONAL11: u32 = 0x7DF;
const FUNCTIONAL29: u32 = 0x18DB_33F1;

/// The other side of a 29-bit normal fixed address: 18DA<a><b> to 18DA<b><a>.
fn swapped(id: u32) -> u32 {
    (id & 0xFFFF_0000) | ((id & 0xFF) << 8) | ((id >> 8) & 0xFF)
}

/// How an answer's sender is written: three digits, or eight for a 29-bit ID (as the ELM327 shows them).
fn sender(id: u32) -> String {
    if id > 0x7FF {
        format!("{id:08X}")
    } else {
        format!("{id:03X}")
    }
}

/// The gap a flow control asks for between consecutive frames (ISO 15765-2's STmin byte).
fn gap(st: u8) -> Duration {
    match st {
        0x00..=0x7F => Duration::from_millis(st as u64),
        0xF1..=0xF9 => Duration::from_micros((st as u64 - 0xF0) * 100),
        _ => Duration::from_millis(0x7F),
    }
}

/// Whole messages, and (sender, why) for each sender whose message did not add up.
type Gathered = (Vec<Answer>, Vec<(String, String)>);

/// A Linux CAN interface (or any `Frames`) as Icarus's link to the vehicle.
pub struct CanLink<F: Frames> {
    bus: F,
    name: String,
    protocol: Protocol,
    /// The address byte in front of each frame to one module (`set_ext`), or None.
    ext: Option<u8>,
    pub timing: Timing,
    /// P2* learned per (request ID, answer ID) module pair from `10 xx` answers: it lengthens that module's waits only,
    /// never below `timing.pending`.
    learned: std::collections::BTreeMap<(u32, u32), Duration>,
    /// `note_session_answer` was called: the caller chose the wait link-wide, so nothing is learned on top of it.
    explicit_wait: bool,
    /// Notes on senders left out of broadcasts, not yet taken (`take_dropped`), each (sender, why) once.
    unseen: Vec<String>,
    seen: BTreeSet<(String, String)>,
    /// The interface's bit rate when known (`with_bitrate`; SocketCAN: `socketcan::bitrate`).
    bitrate: Option<u32>,
    /// What the frames go through, when it is not a SocketCAN interface (`named`: a Mongoose cable).
    label: Option<String>,
    /// Why this link sends nothing more (ICA-107): the bus reported trouble. Never cleared: a new connection is a new
    /// link, and asks the interface's state before its first frame.
    stopped: Option<String>,
    /// The controller's level as last known (`BusTrouble::level`): what the interface said before the first frame,
    /// then each state report. A report of a level no worse than this is the controller coming back down, not trouble.
    level: u8,
    /// The messages sent, not yet taken (`take_sent`, as an ELM327 adapter keeps them): (when, request ID, bytes).
    sent: VecDeque<(Instant, u32, Vec<u8>)>,
    /// The longest frame the bus carries (ICA-190: 64 on an interface set up for CAN FD frames), when longer than a
    /// classic one; messages then go out in frames that long (`isotpfd`), and answers in them are put together.
    fd: Option<usize>,
}

/// How many sent messages a link keeps for `take_sent`.
const SENT_KEEP: usize = 256;

impl<F: Frames> CanLink<F> {
    /// Finds the vehicle on the bus `name` ("can0"): OBD-II's first request (01 00) on 11-bit CAN, then on 29-bit CAN, as
    /// ISO 15765-4 does. The interface's bit rate is whatever it was set up with (`ip link`): the protocol says 500 kbit/s,
    /// the rate of every OBD-II CAN vehicle, until `with_bitrate` tells the real one.
    pub fn connect(bus: F, name: &str) -> Result<Self, ObdError> {
        Self::with_timing(bus, name, Timing::default())
    }

    /// The frame source underneath, for a test that looks at what went out on it.
    #[cfg(test)]
    pub(crate) fn frames_mut(&mut self) -> &mut F {
        &mut self.bus
    }

    /// Reads P2* from a module's positive answer to a session change (`50 xx P2 P2*`, `timing::SessionTimes`) and waits
    /// that long (plus `policy`'s margin, at most its cap) after each "response pending" from now on; an answer without
    /// the record sets the policy's fallback (5 s by default). Returns the wait now in force (ICA-152).
    pub fn note_session_answer(
        &mut self,
        answer: &[u8],
        policy: &crate::timing::Policy,
    ) -> Duration {
        let times = crate::timing::SessionTimes::from_session_answer(answer);
        self.explicit_wait = true;
        self.learned.clear();
        self.timing.pending = policy.pending(times);
        self.timing.pending
    }

    fn request_to_inner(&mut self, tx: u32, rx: u32, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        self.read_only_check(data)?;
        if tx > 0x1FFF_FFFF || rx > 0x1FFF_FFFF || (tx > 0x7FF) != (rx > 0x7FF) || tx == rx {
            return Err(ObdError::Adapter(format!(
                "{tx:X}/{rx:X} are not a request and an answer ID, both 11-bit or both 29-bit"
            )));
        }
        self.drain()?;
        let ext = self.ext;
        self.send_message(tx, Some(rx), ext, data)?;
        let (answers, bad) = self.gather(
            &|id| id == rx,
            Some(&|_| tx),
            ext.zip(answer_ext(tx, ext)),
            true,
        )?;
        if let Some((_, why)) = bad.into_iter().next() {
            return Err(ObdError::Garbled(why));
        }
        if answers.is_empty() {
            return Err(ObdError::NoData);
        }
        Ok(answers)
    }

    /// The client's own call (ICA-152): a positive answer to a session change (`10 xx`, answer `50 xx` with the record) from
    /// the module `tx`/`rx` lengthens that module's wait after "response pending" to its P2*. Never shorter than the link's
    /// own `timing.pending` and at least 5 s, other modules are not touched, and a short answer (no record) learns nothing.
    fn learn_session_wait(&mut self, tx: u32, rx: u32, request: &[u8], answers: &[Answer]) {
        if self.explicit_wait || request.first() != Some(&0x10) {
            return;
        }
        for a in answers.iter().filter(|a| a.data.first() == Some(&0x50)) {
            if let Some(t) = crate::timing::SessionTimes::from_session_answer(&a.data) {
                let w = crate::timing::Policy::default()
                    .pending(Some(t))
                    .max(crate::timing::DEFAULT_PENDING);
                let e = self.learned.entry((tx, rx)).or_insert(w);
                *e = w;
                return;
            }
        }
    }

    /// The wait learned for the module `tx`/`rx` from its session answer, if any.
    #[cfg(test)]
    pub(crate) fn learned_wait(&self, tx: u32, rx: u32) -> Option<Duration> {
        self.learned.get(&(tx, rx)).copied()
    }

    /// `connect` with other waits.
    pub fn with_timing(mut bus: F, name: &str, timing: Timing) -> Result<Self, ObdError> {
        // ICA-107, before the first frame: the bus's error reports asked for, and an interface already in trouble (or
        // down) refused with nothing sent
        bus.watch_errors().map_err(|e| {
            ObdError::Adapter(format!(
                "{name} would not report errors on the bus ({e}), so nothing was sent on it: without them Icarus cannot \
                 tell a wrong bit rate"
            ))
        })?;
        let state = bus.link_state();
        if let Some(state) = state.filter(|s| s.troubled()) {
            // down is not a wrong rate: it only needs bringing up
            if state.state == Some(crate::socketcan::CanState::Stopped) {
                return Err(ObdError::Adapter(format!(
                    "{name} is down (stopped), so nothing was sent on it: bring it up at the vehicle's bit rate (`sudo ip \
                     link set {name} up type can bitrate 500000` for most OBD-II vehicles)"
                )));
            }
            // the warning level or error-passive with only what an unacknowledged frame leaves (the ignition was off,
            // or the plug not seated): the one first request goes, and the first error report ends the connect as
            // any does. Refusing here would lock a healthy bus out for good after one key-off: the counter comes
            // down only with frames that go through
            if !state.no_ack_only() {
                let why = match state.errors {
                    _ if state.state == Some(crate::socketcan::CanState::BusOff) => "",
                    Some(_) => {
                        " Receive errors, or transmit errors past 128, are not what an unanswered frame leaves (the \
                         ignition off stops at 128 transmit errors and no receive errors)."
                    }
                    None => {
                        " The interface gives no error counters to tell an unanswered frame from a wrong bit rate by."
                    }
                };
                return Err(ObdError::Adapter(format!(
                    "{name} is {} before Icarus sent anything, so nothing was sent on it.{why} {} (`sudo ip link set \
                     {name} down`, then up again, clears its state)",
                    state.words(),
                    check_the_rate(name)
                )));
            }
        }
        let level = state.as_ref().map_or(0, level_of);
        let mut link = CanLink {
            bus,
            name: name.to_string(),
            protocol: Protocol::Can11At500,
            ext: None,
            timing,
            learned: std::collections::BTreeMap::new(),
            explicit_wait: false,
            unseen: Vec::new(),
            seen: BTreeSet::new(),
            bitrate: None,
            label: None,
            stopped: None,
            level,
            sent: VecDeque::new(),
            fd: None,
        };
        link.fd = link.bus.fd_len().filter(|n| *n > 8);
        // (trouble reported after the first request ends the connect there: no second try on 29-bit CAN)
        for p in [Protocol::Can11At500, Protocol::Can29At500] {
            link.protocol = p;
            match link.request(&[0x01, 0x00]) {
                Ok(a) if !a.is_empty() => return Ok(link),
                Ok(_) | Err(ObdError::NoData) => {}
                Err(e) => return Err(e),
            }
        }
        Err(ObdError::NoConnection(format!(
            "nothing answered OBD-II on {name}, on 11-bit or 29-bit CAN (is the interface up, at the vehicle's bit rate, \
             usually 500 kbit/s?)"
        )))
    }

    /// What the adapter is called, for a `Frames` that is not a SocketCAN interface ("Drewtech Mongoose 1.2.4.0").
    pub fn named(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// The interface's real bit rate (ICA-68): at 250 kbit/s the protocol is ISO 15765-4's 250 kbit/s one; any rate is named
    /// in the adapter's description. None leaves it as it is.
    pub fn with_bitrate(mut self, rate: Option<u32>) -> Self {
        self.bitrate = rate;
        if rate == Some(250_000) {
            self.protocol = match self.protocol {
                Protocol::Can29At500 => Protocol::Can29At250,
                Protocol::Can11At500 => Protocol::Can11At250,
                p => p,
            };
        }
        self
    }

    /// Frames already waiting on the interface, read and thrown away without waiting (ICA-241): a late answer to a request
    /// that timed out must not be read as the next request's. A report of trouble ends it; `bus_check` takes the report.
    fn drain(&mut self) -> Result<(), ObdError> {
        // (bounded: a busy bus never fills the loop)
        for _ in 0..4096 {
            if self.bus.recv(Duration::ZERO)?.is_none() {
                // None is also the end of a wait at an error frame: a report taken that is no trouble (the controller
                // easing) means more may be queued behind it, so read on; trouble that stops the link is an error here
                if self.bus_check()? {
                    continue;
                }
                break;
            }
        }
        self.bus_check()?;
        Ok(())
    }

    /// The frames underneath (the socket, or the simulated bus), to look at: what a simulated bus was sent. Read only: a
    /// frame put on the bus past `request` and `request_to` would skip the Read-Only switch's check (`lock`), so nothing
    /// outside this module gets the frames to send on.
    ///
    /// ```
    /// use icarus_obd::canlink::{CanLink, Frames, SimBus};
    /// use icarus_obd::sim::SimCar;
    /// let mut l = CanLink::connect(SimBus::new(SimCar::new()), "vcan0").unwrap();
    /// let f = l.frames().sent[0].clone();
    /// assert_eq!(f.id, 0x7DF, "connecting asked every module");
    /// ```
    ///
    /// Sending on the bus through it does not build:
    ///
    /// ```compile_fail,E0596
    /// use icarus_obd::canlink::{CanLink, Frames, SimBus};
    /// use icarus_obd::sim::SimCar;
    /// let mut l = CanLink::connect(SimBus::new(SimCar::new()), "vcan0").unwrap();
    /// let f = l.frames().sent[0].clone();
    /// l.frames().send(&f).unwrap();
    /// ```
    pub fn frames(&self) -> &F {
        &self.bus
    }

    /// The backstop under every write path, as on the ELM327 link: a request that would change the vehicle goes only when
    /// the session is not read-only and the vehicle's Read-Only switch is off.
    fn read_only_check(&mut self, data: &[u8]) -> Result<(), ObdError> {
        if crate::lock::changes_vehicle(data) {
            crate::lock::writes_allowed(self).map_err(ObdError::ReadOnly)?;
        }
        Ok(())
    }

    /// Whether the bus is fit to send on (ICA-107): trouble the frames reported since last asked stops this link for
    /// good, with why and what to do; a link once stopped stays so. A state report no worse than the level the
    /// controller was at (it is coming back down, after trouble that is over) only moves the level: Ok(true), a report
    /// taken that is no trouble, so whoever was listening goes on listening.
    fn bus_check(&mut self) -> Result<bool, ObdError> {
        let mut eased = false;
        if self.stopped.is_none() {
            if let Some(t) = self.bus.take_trouble() {
                if let Some(level) = t.level().filter(|l| *l <= self.level) {
                    self.level = level;
                    eased = true;
                } else {
                    // what the interface says of itself now, when it can (the counters that tripped)
                    let state = self
                        .bus
                        .link_state()
                        .map(|s| s.words())
                        .filter(|w| !w.is_empty())
                        .map(|w| format!(" (the interface is now {w})"))
                        .unwrap_or_default();
                    self.stopped = Some(format!(
                        "{} reported {}{state}, so Icarus stopped sending on it and sends nothing more on this \
                         connection. {}",
                        self.name,
                        t.words(),
                        t.advice(&self.name)
                    ));
                }
            }
        }
        match &self.stopped {
            Some(why) => Err(ObdError::Adapter(why.clone())),
            None => Ok(eased),
        }
    }

    /// One frame on `id`: the address byte first when given, then the ISO-TP bytes, filled to eight. Not onto a bus that
    /// reported trouble (`bus_check`).
    fn out(&mut self, id: u32, ext: Option<u8>, payload: &[u8]) -> Result<(), ObdError> {
        self.bus_check()?;
        // (nothing waits here: whether a report was taken does not matter)
        let mut data: Vec<u8> = ext.into_iter().chain(payload.iter().copied()).collect();
        // a frame of eight bytes or fewer is filled to eight; a longer one (CAN FD) to the next length a frame can have
        data.resize(crate::isotpfd::padded_len(data.len()).unwrap_or(8), PAD);
        self.bus.send(&Frame {
            id,
            ext: id > 0x7FF,
            data,
            at: 0.0,
        })?;
        Ok(())
    }

    /// The ISO-TP bytes of a frame from `from` (its address byte checked and taken off when `ext` is given).
    fn payload(f: &Frame, from: u32, ext: Option<u8>) -> Option<Vec<u8>> {
        if f.id != from {
            return None;
        }
        match ext {
            None => Some(f.data.clone()),
            Some(a) => (f.data.first() == Some(&a)).then(|| f.data[1..].to_vec()),
        }
    }

    /// Sends one message to `to`: a single frame, or (to one module, whose flow control comes from `fc_from`) a first
    /// frame and consecutive frames paced by that flow control.
    fn send_message(
        &mut self,
        to: u32,
        fc_from: Option<u32>,
        ext: Option<u8>,
        data: &[u8],
    ) -> Result<(), ObdError> {
        let dl = self.fd.unwrap_or(8);
        let x = usize::from(ext.is_some());
        if data.is_empty() {
            return Err(ObdError::Adapter("an empty request".into()));
        }
        let sent = (Instant::now(), to, data.to_vec());
        if let Some(f) = crate::isotpfd::single(data, dl, ext.is_some()) {
            self.out(to, ext, &f)?;
            self.keep_sent(sent);
            return Ok(());
        }
        let Some(fc_from) = fc_from else {
            return Err(ObdError::Adapter(format!(
                "a request of {} bytes to every module does not fit one CAN frame, and Icarus sends no longer one to \
                 every module",
                data.len()
            )));
        };
        let Some((ff, first)) = crate::isotpfd::first(data, dl, ext.is_some()) else {
            return Err(ObdError::Adapter(format!(
                "a request of {} bytes is longer than ISO-TP carries on frames of {dl} bytes",
                data.len()
            )));
        };
        self.out(to, ext, &ff)?;
        // (kept once the first frame is out: a failed flow control still put frames on the bus, and ICA-80's comparison
        // with a listening device must see them)
        self.keep_sent(sent);
        let (mut rest, mut seq) = (&data[first..], 1u8);
        while !rest.is_empty() {
            let (block, pause) = self.flow_control(fc_from, answer_ext(to, ext))?;
            let mut n = 0;
            while !rest.is_empty() && (block == 0 || n < block) {
                let (cf, take) = crate::isotpfd::consecutive(seq, rest, dl, x == 1);
                self.out(to, ext, &cf)?;
                (rest, seq, n) = (&rest[take..], (seq + 1) & 0x0F, n + 1);
                if !rest.is_empty() && !pause.is_zero() {
                    std::thread::sleep(pause);
                }
            }
        }
        Ok(())
    }

    fn keep_sent(&mut self, s: (Instant, u32, Vec<u8>)) {
        if self.sent.len() >= SENT_KEEP {
            self.sent.pop_front();
        }
        self.sent.push_back(s);
    }

    /// The module's flow control after a first frame Icarus sent: (block size, gap). "Wait" is waited out, up to
    /// `MAX_WAITS` times; "overflow" and silence are errors.
    fn flow_control(&mut self, from: u32, ext: Option<u8>) -> Result<(usize, Duration), ObdError> {
        let (mut waits, mut deadline) = (0, Instant::now() + self.timing.frame);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let f = if left.is_zero() {
                None
            } else {
                self.bus.recv(left)?
            };
            // trouble on the bus ends the message here: no more of it is sent (ICA-107); a report that is no trouble
            // (the controller coming back down) ended the wait early, so the wait goes on
            let eased = self.bus_check()?;
            let Some(f) = f else {
                if eased {
                    continue;
                }
                return Err(ObdError::Adapter(format!(
                    "{} sent no flow control in time for a long request",
                    sender(from)
                )));
            };
            let Some(d) = Self::payload(&f, from, ext) else {
                continue;
            };
            match d.first() {
                Some(0x30) => {
                    let (bs, st) = (d.get(1).copied(), d.get(2).copied());
                    return Ok((bs.unwrap_or(0) as usize, gap(st.unwrap_or(0))));
                }
                Some(0x31) if waits < MAX_WAITS => {
                    waits += 1;
                    deadline = Instant::now() + self.timing.frame;
                }
                Some(0x31) => {
                    return Err(ObdError::Adapter(format!(
                        "{} kept asking to wait for a long request",
                        sender(from)
                    )))
                }
                Some(0x32) => {
                    return Err(ObdError::Adapter(format!(
                        "{} cannot take a request that long (flow control: overflow)",
                        sender(from)
                    )))
                }
                _ => {} // not a flow control
            }
        }
    }

    /// Gathers the messages from the IDs `from` accepts, frames put back together per sender (flow control sent to
    /// `fc_to(sender)` after each first frame), "response pending" waited out, until the bus has been quiet for
    /// `timing.answer` (inside a message: `timing.frame`), or with `one` until the first whole message. A sender whose
    /// message does not add up (a frame lost or repeated, one missing at the end, lengths classic CAN cannot carry) is
    /// named with why and its messages left out, never kept short or wrong.
    ///
    /// With no `fc_to` (a sweep's probe, whose answer is one frame) a first frame is taken as it is, the start of a longer
    /// message (its bytes after the length, so the scan's guard sees what kind of message it is), with no flow control, so
    /// nothing is sent into another sender's conversation; its consecutive frames are passed over.
    ///
    /// `ext`: the address byte Icarus's frames begin with, and the one the answers do (`answer_ext`).
    fn gather(
        &mut self,
        from: &dyn Fn(u32) -> bool,
        fc_to: Option<&dyn Fn(u32) -> u32>,
        ext: Option<(u8, u8)>,
        one: bool,
    ) -> Result<Gathered, ObdError> {
        struct Open {
            from: u32,
            buf: Vec<u8>,
            len: usize,
            next: u8,
        }
        let room = if ext.is_some() { 7 } else { 8 };
        let (mut done, mut bad, mut open): (Vec<Answer>, Vec<(String, String)>, Vec<Open>) =
            (Vec::new(), Vec::new(), Vec::new());
        let mut deadline = Instant::now() + self.timing.answer;
        loop {
            let wait = deadline.saturating_duration_since(Instant::now());
            if wait.is_zero() {
                break;
            }
            let f = self.bus.recv(wait)?;
            // trouble on the bus ends the listening at once, with no flow control sent (ICA-107); a report that is no
            // trouble ended the wait early, so the listening goes on to its own end
            let eased = self.bus_check()?;
            let Some(f) = f else {
                if eased {
                    continue;
                }
                break;
            };
            if !from(f.id) || bad.iter().any(|b| b.0 == sender(f.id)) {
                continue;
            }
            let id = f.id;
            let Some(d) = Self::payload(&f, id, ext.map(|e| e.1)) else {
                continue;
            };
            let Some(&pci) = d.first() else { continue };
            let mut whole: Option<Vec<u8>> = None;
            let problem = match pci >> 4 {
                1 if fc_to.is_none() => {
                    if d.len() >= room && !done.iter().any(|a| a.from == sender(id)) {
                        let at = if pci & 0x0F == 0 && d[1] == 0 && d.len() > 8 {
                            6
                        } else {
                            2
                        };
                        whole = Some(d[at..].to_vec());
                    }
                    None
                }
                2 if fc_to.is_none() => None,
                0 => {
                    // from 8 bytes on a CAN FD frame: `00 LL`, the length in the second byte (ISO 15765-2:2016)
                    let (n, at) = if pci & 0x0F == 0 && d.len() > 8 {
                        (d.get(1).map_or(0, |b| *b as usize), 2)
                    } else {
                        ((pci & 0x0F) as usize, 1)
                    };
                    if n == 0 || (at == 1 && n >= room) || d.len() < at + n {
                        Some(format!("{} single frame of {n} bytes", sender(id)))
                    } else {
                        open.retain(|o| o.from != id);
                        whole = Some(d[at..at + n].to_vec());
                        None
                    }
                }
                1 => {
                    // a first frame over 4095 bytes on a CAN FD frame: `10 00` and a 32-bit length
                    let (n, at) = if pci & 0x0F == 0 && d.get(1) == Some(&0) && d.len() > 8 {
                        (u32::from_be_bytes([d[2], d[3], d[4], d[5]]) as usize, 6)
                    } else {
                        (
                            d.get(1)
                                .map_or(0, |b| ((pci as usize & 0x0F) << 8) | *b as usize),
                            2,
                        )
                    };
                    if n < room || n > crate::isotpfd::MAX_LEN || d.len() < room {
                        Some(format!("{} first frame of a {n}-byte message", sender(id)))
                    } else if open.iter().any(|o| o.from == id) {
                        Some(format!(
                            "{} started a new message before the last one ended",
                            sender(id)
                        ))
                    } else {
                        open.push(Open {
                            from: id,
                            buf: d[at..d.len().min(at + n)].to_vec(),
                            len: n,
                            next: 1,
                        });
                        if let Some(fc_to) = fc_to {
                            self.out(fc_to(id), ext.map(|e| e.0), &[0x30, 0x00, 0x00])?;
                        }
                        None
                    }
                }
                2 => match open.iter_mut().find(|o| o.from == id) {
                    None => Some(format!(
                        "{} continued a message that never started",
                        sender(id)
                    )),
                    Some(o) if pci & 0x0F != o.next => Some(format!(
                        "{} frame {} came after frame {}: a frame was lost or repeated",
                        sender(id),
                        pci & 0x0F,
                        (o.next + 15) & 0x0F
                    )),
                    Some(o) => {
                        o.next = (o.next + 1) & 0x0F;
                        let take = (o.len - o.buf.len()).min(d.len() - 1);
                        o.buf.extend_from_slice(&d[1..1 + take]);
                        if o.buf.len() >= o.len {
                            whole = Some(std::mem::take(&mut o.buf));
                            open.retain(|o| o.from != id);
                        }
                        None
                    }
                },
                _ => None, // flow control, or not ISO-TP: not an answer
            };
            let now = Instant::now();
            if let Some(why) = problem {
                open.retain(|o| o.from != id);
                done.retain(|a| a.from != sender(id));
                bad.push((sender(id), why));
                if one {
                    break;
                }
            } else if let Some(msg) = whole {
                if msg.len() >= 3 && msg[0] == 0x7F && msg[2] == 0x78 {
                    deadline = now + self.timing.pending;
                    continue;
                }
                done.push(Answer {
                    from: sender(id),
                    data: msg,
                });
                if one {
                    break;
                }
            }
            let quiet = if open.is_empty() {
                self.timing.answer
            } else {
                self.timing.frame
            };
            // a probe listens for its one answer's time only (pending answers aside): other traffic in the range it hears
            // does not keep it listening
            if fc_to.is_some() {
                deadline = deadline.max(now + quiet);
            }
        }
        for o in open {
            done.retain(|a| a.from != sender(o.from));
            bad.push((
                sender(o.from),
                format!(
                    "{} message of {} bytes ended after {}",
                    sender(o.from),
                    o.len,
                    o.buf.len()
                ),
            ));
        }
        Ok((done, bad))
    }

    /// Notes the senders a broadcast of `data` left out, once each a connection.
    fn note(&mut self, data: &[u8], bad: &[(String, String)]) {
        for (from, why) in bad {
            if self.seen.insert((from.clone(), why.clone())) {
                let req: Vec<String> = data.iter().map(|b| format!("{b:02X}")).collect();
                self.unseen.push(format!(
                    "{from}'s answer to {} (asked of every module) was left out: {why}; the other modules' answers \
                     were kept",
                    req.join(" ")
                ));
            }
        }
    }
}

impl<F: Frames> Link for CanLink<F> {
    fn request(&mut self, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        self.read_only_check(data)?;
        self.drain()?;
        let can29 = matches!(self.protocol, Protocol::Can29At500 | Protocol::Can29At250);
        let to = if can29 { FUNCTIONAL29 } else { FUNCTIONAL11 };
        self.send_message(to, None, None, data)?;
        let from = move |id: u32| {
            if can29 {
                id & 0xFFFF_FF00 == 0x18DA_F100
            } else {
                (0x7E8..=0x7EF).contains(&id)
            }
        };
        // flow control for a long answer goes to the sender's own request ID: 7E8's to 7E0, 18DAF110's to 18DA10F1
        let fc_to = |id: u32| if id > 0x7FF { swapped(id) } else { id - 8 };
        let (answers, bad) = self.gather(&from, Some(&fc_to), None, false)?;
        self.note(data, &bad);
        if answers.is_empty() {
            return Err(match bad.into_iter().next() {
                Some((_, why)) => ObdError::Garbled(why),
                None => ObdError::NoData,
            });
        }
        Ok(answers)
    }

    fn request_to(&mut self, tx: u32, rx: u32, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        let saved = self.timing.pending;
        if let Some(l) = self.learned.get(&(tx, rx)) {
            self.timing.pending = saved.max(*l);
        }
        let r = self.request_to_inner(tx, rx, data);
        self.timing.pending = saved;
        if let Ok(answers) = &r {
            self.learn_session_wait(tx, rx, data, answers);
        }
        r
    }

    /// A sweep's probe (ICA-103): tester present to `tx`, and every frame heard from `rx` and from 700-7FF (but `tx`
    /// itself), or on 29-bit CAN from 18DAF1xx, in the answer's time (`timing.answer`, longer after a "response pending"):
    /// raw frames carry every ID, so the module is heard wherever it answers from, and `rx` as `request_to` hears it. A
    /// first frame of a longer message is taken as its start, with no flow control (`gather`). Behind a gateway, or for a
    /// 29-bit ID that is not ISO 15765-4's 18DAxxF1, the probe listens to `rx` alone, as `request_to` does.
    fn probe(&mut self, tx: u32, rx: u32, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        crate::uds::check_probe(data)?;
        let can29 = tx > 0x7FF;
        if self.ext.is_some() || (can29 && !crate::vehicles::is_fixed29_request(tx)) {
            return self.request_to(tx, rx, data);
        }
        self.read_only_check(data)?;
        if tx > 0x1FFF_FFFF || rx > 0x1FFF_FFFF || can29 != (rx > 0x7FF) || tx == rx {
            return Err(ObdError::Adapter(format!(
                "{tx:X}/{rx:X} are not a request and an answer ID, both 11-bit or both 29-bit"
            )));
        }
        self.drain()?;
        self.send_message(tx, None, None, data)?;
        let from = move |id: u32| {
            id != tx
                && (id == rx
                    || if can29 {
                        id & 0xFFFF_FF00 == 0x18DA_F100
                    } else {
                        (0x700..=0x7FF).contains(&id)
                    })
        };
        // a sender whose frames do not add up is not an answer to the probe
        let (answers, _) = self.gather(&from, None, None, false)?;
        Ok(answers)
    }

    fn protocol(&self) -> Protocol {
        self.protocol
    }

    fn adapter(&self) -> String {
        let what = self
            .label
            .clone()
            .unwrap_or_else(|| format!("SocketCAN {}", self.name));
        match self.bitrate {
            Some(r) if r.is_multiple_of(1000) => format!("{what} ({} kbit/s)", r / 1000),
            Some(r) => format!("{what} ({r} bit/s)"),
            None => what,
        }
    }

    /// Whatever the frames underneath measure (`Frames::voltage`): a SocketCAN interface measures nothing, so the write
    /// paths refuse it.
    fn voltage(&mut self) -> Option<f64> {
        self.bus.voltage()
    }

    /// Whatever the frames underneath say of the interface or port they opened (`Frames::wired`).
    fn wired(&self) -> bool {
        self.bus.wired()
    }

    fn set_ext(&mut self, ext: Option<u8>) -> Result<(), ObdError> {
        self.ext = ext;
        Ok(())
    }

    /// Any frame goes out as given: 11-bit and 29-bit IDs both, on the one bus the interface is wired to.
    fn reach(&self) -> Reach {
        Reach {
            can11: true,
            can29: true,
            ms_can: false,
            switch29: false,
        }
    }

    fn take_dropped(&mut self) -> Vec<String> {
        let mut notes = std::mem::take(&mut self.unseen);
        notes.extend(self.bus.take_dropped());
        notes
    }

    fn take_sent(&mut self) -> Vec<(Instant, u32, Vec<u8>)> {
        self.sent.drain(..).collect()
    }
}

/// A long request coming in to the simulated vehicle.
struct Incoming {
    to: u32,
    ext: Option<u8>,
    buf: Vec<u8>,
    len: usize,
    /// The sequence number the next consecutive frame must carry.
    next: u8,
    /// Consecutive frames since the last flow control.
    since: u8,
}

/// The simulated vehicle on a CAN bus, frame by frame: requests come in as ISO-TP frames (a long one paced by the
/// module's flow control), answers go out as ISO-TP frames, a long answer's consecutive frames only after the tester's
/// flow control. Every frame the tester sent is kept in `sent`. For the tests, and the other end of a real `vcan0` in the
/// test that uses one.
pub struct SimBus {
    car: SimCar,
    out: VecDeque<Frame>,
    /// A module's consecutive frames waiting for the tester's flow control: (the ID it comes on, address byte, frames).
    held: Vec<(u32, Option<u8>, VecDeque<Frame>)>,
    /// A long request coming in.
    incoming: Option<Incoming>,
    pub sent: Vec<Frame>,
    /// The block size and gap a module answers a long request's first frame with ((0, 0): all at once, no gap).
    pub flow: (u8, u8),
    /// The "wait" flow controls a module sends before its "go on", to each first frame.
    pub waits: u8,
    /// A module's long answers stop after their first frame (it went quiet in the middle of a message).
    pub stall: bool,
    /// The battery voltage the bus says it measures (`Frames::voltage`): None, as on a SocketCAN interface, unless a test
    /// stands in for a frame source that measures it.
    pub voltage: Option<f64>,
    /// What the interface says of itself (`Frames::link_state`), as a test makes it up from a netlink answer; None, as
    /// for a vcan.
    pub link: Option<crate::socketcan::LinkState>,
    /// A bus the interface is mis-set for (ICA-107), made up by a test: after this many frames went out as usual, no
    /// module hears a frame any more, and each one sent brings this error report instead of an answer.
    pub failing: Option<(usize, BusTrouble)>,
    /// A bus that carries CAN FD frames (ICA-190), as an interface with mtu 72 does: the longest frame in data bytes (64).
    /// The module's messages go out in frames that long, and frames longer than eight bytes from the tester are read.
    pub fd: Option<usize>,
    /// A module that answers a request to this ID with the request itself, its first byte as a positive response (|0x40),
    /// whatever its length (a test's stand-in for a module that sends long messages: the simulated vehicle has none of
    /// 4000 bytes).
    pub echo: Option<u32>,
    trouble: Option<BusTrouble>,
    /// A module with a clock on this bus (`with_timed`, ICA-152).
    timed: Option<crate::simtime::Timed>,
}

impl SimBus {
    /// Puts a module with a clock on the bus (ICA-152): requests to `timed.tx` go to it, not to the simulated car, and
    /// its answers come back from `timed.rx` at scaled real times (each frame's `at` is when it was released, in seconds
    /// from the module's start), a silent module taking the whole of a `recv`'s timeout.
    pub fn with_timed(mut self, timed: crate::simtime::Timed) -> SimBus {
        self.timed = Some(timed);
        self
    }

    /// The module with a clock, to look at.
    pub fn timed(&self) -> Option<&crate::simtime::Timed> {
        self.timed.as_ref()
    }

    /// A report from the interface (ICA-107), as a test makes one up: taken by the link the next time it asks.
    pub fn report(&mut self, t: BusTrouble) {
        self.trouble = Some(t);
    }

    pub fn new(car: SimCar) -> SimBus {
        SimBus {
            car,
            out: VecDeque::new(),
            held: Vec::new(),
            incoming: None,
            sent: Vec::new(),
            flow: (0, 0),
            waits: 0,
            stall: false,
            voltage: None,
            link: None,
            failing: None,
            fd: None,
            echo: None,
            trouble: None,
            timed: None,
        }
    }

    /// A message as the module sends it: ISO-TP frames on `id`, the address byte first when given. On a bus that carries
    /// CAN FD frames (`fd`) in frames up to that long (`isotpfd`).
    fn frames(id: u32, ext: Option<u8>, msg: &[u8], fd: Option<usize>) -> Vec<Frame> {
        let frame = |b: Vec<u8>| {
            let mut data: Vec<u8> = ext.into_iter().chain(b).collect();
            data.resize(crate::isotpfd::padded_len(data.len()).unwrap_or(8), 0xAA);
            Frame {
                id,
                ext: id > 0x7FF,
                data,
                at: 0.0,
            }
        };
        if let Some(dl) = fd.filter(|n| *n > 8) {
            if let Some(f) = crate::isotpfd::single(msg, dl, ext.is_some()) {
                return vec![frame(f)];
            }
            let Some((ff, mut at)) = crate::isotpfd::first(msg, dl, ext.is_some()) else {
                return vec![];
            };
            let mut v = vec![frame(ff)];
            let mut seq = 1u8;
            while at < msg.len() {
                let (cf, n) = crate::isotpfd::consecutive(seq, &msg[at..], dl, ext.is_some());
                v.push(frame(cf));
                (at, seq) = (at + n, (seq + 1) & 0x0F);
            }
            return v;
        }
        let room = if ext.is_some() { 7 } else { 8 };
        if msg.len() < room {
            return vec![frame([&[msg.len() as u8][..], msg].concat())];
        }
        let mut v = vec![frame(
            [
                &[0x10 | (msg.len() >> 8) as u8, msg.len() as u8][..],
                &msg[..room - 2],
            ]
            .concat(),
        )];
        for (i, c) in msg[room - 2..].chunks(room - 1).enumerate() {
            v.push(frame([&[0x20 | ((i + 1) & 0x0F) as u8][..], c].concat()));
        }
        v
    }

    /// The module's answers to a whole request on `to`.
    fn answer(&mut self, to: u32, ext: Option<u8>, req: &[u8]) {
        if let Some(t) = self.timed.as_mut().filter(|t| t.tx == to) {
            t.request(req);
            return;
        }
        let functional = to == self.car.functional() && ext.is_none();
        // other nodes on the bus while a tester present is answered (`SimCar::with_chatter`, `with_chatter_once`): a raw
        // interface hears them all
        if !functional && req.first() == Some(&0x3E) {
            for (from, msg) in self.car.chatter_at(to) {
                self.out.extend(Self::frames(from, None, &msg, self.fd));
            }
        }
        let answers = if self.echo == Some(to) && ext.is_none() {
            let mut m = req.to_vec();
            m[0] |= 0x40;
            vec![(to + 8, None, m)]
        } else {
            self.car.can_answers(to, ext, req)
        };
        for (from, x, msg) in answers {
            let mut frames: VecDeque<Frame> = Self::frames(from, x, &msg, self.fd).into();
            self.out.extend(frames.pop_front());
            if !frames.is_empty() && !self.stall {
                // the tester's flow control comes on the module's request ID
                let fc_on = if !functional {
                    to
                } else if from > 0x7FF {
                    swapped(from)
                } else {
                    from - 8
                };
                self.held.push((fc_on, ext, frames));
            }
        }
    }

    /// The module's flow control to a long request from the tester.
    fn flow_control(&mut self, to: u32, ext: Option<u8>) {
        let from = match self.timed.as_ref().filter(|t| t.tx == to) {
            Some(t) => t.rx,
            None => self.car.answer_id_of(to, ext),
        };
        let ext = answer_ext(to, ext);
        for _ in 0..self.waits {
            self.out.extend(Self::control(from, ext, 0x31, 0, 0));
        }
        let (bs, st) = self.flow;
        self.out.extend(Self::control(from, ext, 0x30, bs, st));
    }

    fn control(id: u32, ext: Option<u8>, kind: u8, bs: u8, st: u8) -> Option<Frame> {
        let mut data: Vec<u8> = ext.into_iter().chain([kind, bs, st]).collect();
        data.resize(8, 0xAA);
        Some(Frame {
            id,
            ext: id > 0x7FF,
            data,
            at: 0.0,
        })
    }
}

/// Plays the simulated vehicle `sim` on a real bus (the second socket on a `vcan0`) until `stop` says so: every frame
/// that comes in is answered on the bus as the simulation answers it.
pub fn serve(bus: &mut impl Frames, sim: &mut SimBus, stop: impl Fn() -> bool) -> io::Result<()> {
    while !stop() {
        if let Some(f) = bus.recv(Duration::from_millis(20))? {
            sim.send(&f)?;
            while let Some(a) = sim.recv(Duration::ZERO)? {
                bus.send(&a)?;
            }
        }
    }
    Ok(())
}

impl Frames for SimBus {
    fn send(&mut self, f: &Frame) -> io::Result<()> {
        self.sent.push(f.clone());
        // a mis-set interface: the frame is an error on the bus, heard by no module, and reported back
        if let Some((_, t)) = self.failing.filter(|(ok, _)| self.sent.len() > *ok) {
            self.trouble = Some(t);
            return Ok(());
        }
        let ext = match self.car.gateway() {
            Some(g) if g == f.id => f.data.first().copied(),
            _ => None,
        };
        let d = &f.data[usize::from(ext.is_some())..];
        let Some(&pci) = d.first() else {
            return Ok(());
        };
        match pci >> 4 {
            0 => {
                // `00 LL` on a frame longer than eight bytes: the single frame of a CAN FD bus
                let (n, at) = if pci & 0x0F == 0 && d.len() > 8 {
                    (d[1] as usize, 2)
                } else {
                    ((pci & 0x0F) as usize, 1)
                };
                if n > 0 && d.len() >= at + n {
                    self.answer(f.id, ext, &d[at..at + n]);
                }
            }
            1 if d.len() >= 2 => {
                let (len, at) = if pci & 0x0F == 0 && d[1] == 0 && d.len() > 8 {
                    (u32::from_be_bytes([d[2], d[3], d[4], d[5]]) as usize, 6)
                } else {
                    (((pci as usize & 0x0F) << 8) | d[1] as usize, 2)
                };
                if len > crate::isotpfd::MAX_LEN {
                    return Ok(());
                }
                self.incoming = Some(Incoming {
                    to: f.id,
                    ext,
                    buf: d[at..].to_vec(),
                    len,
                    next: 1,
                    since: 0,
                });
                self.flow_control(f.id, ext);
            }
            2 => {
                let Some(mut r) = self.incoming.take() else {
                    return Ok(());
                };
                if r.to != f.id || pci & 0x0F != r.next {
                    return Ok(()); // the request is dropped: a frame was lost
                }
                r.buf.extend_from_slice(&d[1..]);
                if r.buf.len() >= r.len {
                    r.buf.truncate(r.len);
                    self.answer(r.to, r.ext, &r.buf);
                } else {
                    (r.next, r.since) = ((r.next + 1) & 0x0F, r.since + 1);
                    if self.flow.0 != 0 && r.since == self.flow.0 {
                        r.since = 0;
                        self.flow_control(r.to, r.ext);
                    }
                    self.incoming = Some(r);
                }
            }
            3 if pci == 0x30 => {
                // the tester's "go on": a held answer's frames (all at once; the tester asks for no blocks)
                if let Some(i) = self.held.iter().position(|h| h.0 == f.id && h.1 == ext) {
                    let (_, _, frames) = self.held.remove(i);
                    self.out.extend(frames);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn recv(&mut self, timeout: Duration) -> io::Result<Option<Frame>> {
        if let Some(f) = self.out.pop_front() {
            return Ok(Some(f));
        }
        let Some(t) = self.timed.as_mut() else {
            return Ok(None);
        };
        let Some((at, msg)) = t.next(timeout) else {
            return Ok(None);
        };
        let mut frames: VecDeque<Frame> = Self::frames(t.rx, None, &msg, None).into();
        for f in frames.iter_mut() {
            f.at = at;
        }
        let first = frames.pop_front();
        self.out.extend(frames);
        Ok(first)
    }

    fn voltage(&mut self) -> Option<f64> {
        self.voltage
    }

    fn take_trouble(&mut self) -> Option<BusTrouble> {
        self.trouble.take()
    }

    fn link_state(&mut self) -> Option<crate::socketcan::LinkState> {
        self.link
    }

    fn fd_len(&self) -> Option<usize> {
        self.fd
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::j1979;
    use crate::sim::VIN;
    use crate::uds;

    fn link(car: SimCar) -> CanLink<SimBus> {
        CanLink::connect(SimBus::new(car), "vcan0").unwrap()
    }

    /// The frames the tester sent since the last call, and forgotten.
    fn sent(l: &mut CanLink<SimBus>) -> Vec<Frame> {
        std::mem::take(&mut l.bus.sent)
    }

    /// ICA-241: a late answer to a request that timed out, still waiting on the interface, is not read as the next
    /// request's: the socket is emptied before each request goes out.
    #[test]
    fn a_late_answer_is_not_read_as_the_next_requests() {
        let mut l = link(SimCar::new());
        // an answer to an earlier "01 0C" (RPM), from the engine, arriving after its request gave up
        l.bus.out.push_back(Frame {
            id: 0x7E8,
            ext: false,
            data: vec![0x04, 0x41, 0x0C, 0x1A, 0xF8, 0, 0, 0],
            at: 0.0,
        });
        let a = l.request(&[0x01, 0x0D]).unwrap();
        assert!(!a.is_empty());
        assert!(
            a.iter().all(|x| x.data.starts_with(&[0x41, 0x0D])),
            "only the speed's answers: {a:?}"
        );
        // and the same to one module, and a probe
        l.bus.out.push_back(Frame {
            id: 0x7E8,
            ext: false,
            data: vec![0x04, 0x41, 0x0C, 0x1A, 0xF8, 0, 0, 0],
            at: 0.0,
        });
        let a = l.request_to(0x7E0, 0x7E8, &[0x01, 0x0D]).unwrap();
        assert!(a.iter().all(|x| x.data.starts_with(&[0x41, 0x0D])), "{a:?}");
    }

    /// A bus for the drain and send tests: a simulated one with gaps (a `None` that is a skipped or error frame, not an
    /// empty queue, as `SocketCan::recv` gives) put among the stale frames, and a way to go silent.
    struct Gappy {
        bus: SimBus,
        hold: VecDeque<Option<Frame>>,
        trouble: Option<BusTrouble>,
        mute: bool,
    }
    impl Frames for Gappy {
        fn send(&mut self, f: &Frame) -> io::Result<()> {
            self.bus.send(f)
        }
        fn recv(&mut self, t: Duration) -> io::Result<Option<Frame>> {
            if let Some(item) = self.hold.pop_front() {
                if item.is_none() {
                    self.trouble = Some(BusTrouble::Recovered);
                }
                return Ok(item);
            }
            if self.mute {
                return Ok(None);
            }
            self.bus.recv(t)
        }
        fn take_trouble(&mut self) -> Option<BusTrouble> {
            self.trouble.take()
        }
    }
    fn gappy() -> CanLink<Gappy> {
        let g = Gappy {
            bus: SimBus::new(SimCar::new()),
            hold: VecDeque::new(),
            trouble: None,
            mute: false,
        };
        CanLink::connect(g, "vcan0").unwrap()
    }

    /// ICA-241: the drain reads past a `None` that is an error frame (a late answer sits behind it), not stopping at it.
    #[test]
    fn the_drain_reads_on_past_an_error_frame() {
        let mut l = gappy();
        let stale = |b: u8| Frame {
            id: 0x7E8,
            ext: false,
            data: vec![0x04, 0x41, 0x0C, b, 0xF8, 0, 0, 0],
            at: 0.0,
        };
        l.bus.hold.extend([
            Some(stale(0x1A)),
            None,
            Some(stale(0x1B)),
            None,
            Some(stale(0x1C)),
        ]);
        let a = l.request(&[0x01, 0x0D]).unwrap();
        assert!(!a.is_empty());
        assert!(
            a.iter().all(|x| x.data.starts_with(&[0x41, 0x0D])),
            "only the speed's answers: {a:?}"
        );
        assert!(l.bus.hold.is_empty(), "everything queued was read");
    }

    /// ICA-241: a long request whose first frame went out but whose flow control never came is still kept for
    /// `take_sent`: frames reached the bus.
    #[test]
    fn a_long_request_with_no_flow_control_is_still_kept_as_sent() {
        let mut l = gappy();
        l.take_sent();
        l.timing.frame = Duration::from_millis(10);
        l.bus.mute = true;
        let long = [&[0x22][..], &[0xF1, 0x90].repeat(8)].concat();
        assert!(l.request_to(0x7E0, 0x7E8, &long).is_err());
        let sent = l.take_sent();
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!((sent[0].1, &sent[0].2), (0x7E0, &long));
    }

    /// ICA-241: what a CAN link sends is kept for `take_sent` in the form an ELM327 adapter's is (when, request ID,
    /// bytes), once per message, a long one too, and taken once.
    #[test]
    fn what_a_can_link_sends_is_kept_for_take_sent() {
        let mut l = link(SimCar::new());
        l.take_sent();
        l.request(&[0x01, 0x0D]).unwrap();
        l.request_to(0x7E0, 0x7E8, &[0x09, 0x02]).unwrap();
        let sent: Vec<(u32, Vec<u8>)> = l.take_sent().into_iter().map(|s| (s.1, s.2)).collect();
        assert_eq!(sent, [(0x7DF, vec![0x01, 0x0D]), (0x7E0, vec![0x09, 0x02])]);
        assert!(l.take_sent().is_empty(), "taken once");
    }

    #[test]
    fn obd_ii_over_raw_frames() {
        let mut l = link(SimCar::new());
        assert_eq!(l.protocol(), Protocol::Can11At500);
        assert_eq!(
            (l.adapter().as_str(), l.voltage()),
            ("SocketCAN vcan0", None)
        );
        sent(&mut l);
        // the VIN comes in three frames: Icarus's flow control goes to the engine's request ID, 7E0
        assert_eq!(j1979::vin(&mut l).unwrap().as_deref(), Some(VIN));
        let frames = sent(&mut l);
        assert_eq!(
            (frames[0].id, &frames[0].data[..3]),
            (0x7DF, &[0x02, 0x09, 0x02][..])
        );
        assert_eq!(frames[0].data.len(), 8, "every frame eight bytes long");
        assert_eq!(
            (frames[1].id, &frames[1].data[..3]),
            (0x7E0, &[0x30, 0x00, 0x00][..])
        );
        assert_eq!(frames.len(), 2);
        let sup = j1979::supported(&mut l).unwrap();
        assert_eq!(sup.len(), 2, "engine and transmission: {sup:?}");
        let rpm = j1979::read(&mut l, 0x0C).unwrap();
        assert!((700.0..900.0).contains(&rpm[0].value));
        assert!(l.take_dropped().is_empty());
    }

    #[test]
    fn modules_one_by_one_pending_answers_and_the_gateway() {
        let mut l = link(SimCar::new());
        let id = uds::module_identity(&mut l, 0x7E0, 0x7E8).unwrap();
        assert!(
            id.contains(&("part number", "89661-ICARUS".to_string())),
            "{id:?}"
        );
        // the cluster says "response pending" first: waited out, then its codes
        let read = uds::module_dtcs(&mut l, 0x7C0, 0x7C8).unwrap().unwrap();
        assert_eq!((read.dialect, read.codes.len()), (uds::Dialect::Uds, 0));
        // the engine's own address (700) lists every code it can set, none failed: no codes, counted (ICA-207)
        let read = uds::module_dtcs(&mut l, 0x700, 0x708).unwrap().unwrap();
        assert_eq!((read.codes.len(), read.not_failed), (0, 6));
        // nothing at 702: no answer, not an error
        assert!(!uds::present(&mut l, 0x702, 0x70A).unwrap());
        // behind the gateway at 750: every frame carries the module's address byte first, the answers too
        sent(&mut l);
        let part = uds::at(&mut l, Some(0x40), |l| {
            uds::module_identity(l, 0x750, 0x758)
        })
        .unwrap();
        assert!(
            part.contains(&("part number", "89221-ICARUS".to_string())),
            "{part:?}"
        );
        let frames = sent(&mut l);
        assert!(
            frames.iter().all(|f| f.id == 0x750 && f.data[0] == 0x40),
            "{frames:?}"
        );
        // and normal addressing afterwards
        assert!(!uds::present(&mut l, 0x750, 0x758).unwrap());
        assert!(uds::present(&mut l, 0x7B0, 0x7B8).unwrap());
    }

    /// ICA-68: the interface's bit rate as the kernel tells it: 250 kbit/s is ISO 15765-4's 250 kbit/s protocol (and a
    /// 29-bit vehicle there still speaks 29-bit), any rate is named in the adapter's description, none leaves both alone.
    #[test]
    fn the_interfaces_bit_rate_is_the_one_shown() {
        let mut l = link(SimCar::honda()).with_bitrate(Some(250_000));
        assert_eq!(l.protocol(), Protocol::Can29At250);
        assert_eq!(l.adapter(), "SocketCAN vcan0 (250 kbit/s)");
        sent(&mut l);
        assert_eq!(
            j1979::vin(&mut l).unwrap().as_deref(),
            Some(crate::sim::HONDA_VIN)
        );
        let frames = sent(&mut l);
        assert!(
            !frames.is_empty() && frames.iter().all(|f| f.ext),
            "still 29-bit: {frames:?}"
        );
        let l = link(SimCar::new()).with_bitrate(Some(250_000));
        assert_eq!(l.protocol(), Protocol::Can11At250);
        let l = link(SimCar::new()).with_bitrate(Some(500_000));
        assert_eq!(
            (l.protocol(), l.adapter().as_str()),
            (Protocol::Can11At500, "SocketCAN vcan0 (500 kbit/s)")
        );
        let l = link(SimCar::new()).with_bitrate(Some(83_333));
        assert_eq!(l.adapter(), "SocketCAN vcan0 (83333 bit/s)");
        let l = link(SimCar::new()).with_bitrate(None);
        assert_eq!(
            (l.protocol(), l.adapter().as_str()),
            (Protocol::Can11At500, "SocketCAN vcan0")
        );
    }

    #[test]
    fn a_29_bit_vehicle_and_its_modules() {
        let mut l = link(SimCar::honda());
        assert_eq!(l.protocol(), Protocol::Can29At500);
        // connecting asked on 11-bit CAN first, then on 29-bit
        let ids: Vec<u32> = sent(&mut l).iter().map(|f| f.id).collect();
        assert_eq!(ids, [0x7DF, 0x18DB_33F1]);
        assert_eq!(
            j1979::vin(&mut l).unwrap().as_deref(),
            Some(crate::sim::HONDA_VIN)
        );
        let frames = sent(&mut l);
        assert!(frames.iter().all(|f| f.ext), "{frames:?}");
        assert!(frames.iter().any(|f| f.id == 0x18DB_33F1));
        assert!(
            frames
                .iter()
                .any(|f| f.id == 0x18DA_10F1 && f.data[0] == 0x30),
            "flow control to the engine"
        );
        // a scan through the guard finds the Honda-like modules by the 29-bit sweep
        let all = crate::vehicles::builtin();
        let mut guard = uds::ScanGuard::default();
        let found: Vec<u32> = uds::sweep_on(&all, None, l.protocol())
            .iter()
            .filter(|m| guard.present(&mut l, m).unwrap())
            .map(|m| m.tx)
            .collect();
        assert_eq!(found, crate::sim::HONDA_MODULES);
        let read = uds::module_dtcs(&mut l, 0x18DA_28F1, 0x18DA_F128)
            .unwrap()
            .unwrap();
        assert_eq!(read.codes[0].code, "C0210");
    }

    /// ICA-103: on raw CAN the sweep's probe hears a module wherever it answers from: one at 710 answering from 77A (not
    /// 718) is found with that answer ID and read there, and the rest of the sweep sends nothing on 77A. The probe sends
    /// tester present only, and no flow control.
    #[test]
    fn the_sweep_finds_a_module_answering_far_from_its_request_id() {
        let mut l = link(SimCar::new().with_module(0x710, 0x77A));
        let all = crate::vehicles::builtin();
        let list = uds::sweep(&all);
        assert!(list.iter().any(|m| m.tx == 0x77A), "77A is in the list");
        sent(&mut l);
        let mut guard = uds::ScanGuard::new(&all);
        let found: Vec<crate::vehicles::ModuleAddr> = list
            .iter()
            .filter_map(|m| guard.find(&mut l, m).unwrap())
            .collect();
        assert_eq!(
            found.iter().map(|m| m.tx).collect::<Vec<_>>(),
            vec![0x700, 0x701, 0x710, 0x780, 0x7B0, 0x7C0, 0x7C4, 0x7E0, 0x7E1]
        );
        let odd = found.iter().find(|m| m.tx == 0x710).unwrap();
        assert_eq!(odd.rx(), 0x77A);
        assert_eq!(guard.answer_of(0x77A), Some(0x710));
        let frames = sent(&mut l);
        let on: BTreeSet<u32> = frames.iter().map(|f| f.id).collect();
        assert!(!on.contains(&0x77A), "a frame went out on 77A");
        assert!(on.contains(&0x779) && on.contains(&0x77B) && on.contains(&0x718));
        assert!(
            frames.iter().all(|f| f.data[1] == 0x3E),
            "tester present only, no flow control: {frames:?}"
        );
        // read at the answer ID it was heard from; at 718, the old guess, nothing answers
        let id = uds::module_identity(&mut l, odd.tx, odd.rx()).unwrap();
        assert!(
            id.contains(&("part number", "ICARUS-ODD-ID".to_string())),
            "{id:?}"
        );
        assert!(!uds::present(&mut l, 0x710, 0x718).unwrap());
    }

    /// ICA-103: another node's long message in the probe's window (7D6's 62 F1 90 and seven bytes more: a first frame and
    /// its consecutive frames, while each tester present is answered) gets no flow control from the probe, so every frame
    /// the sweep sends is a tester present. 7D6 is not taken for a module, the probe hears its message's start, and since
    /// that is an answer the sweep never sends on 7D6.
    #[test]
    fn the_probe_sends_no_flow_control_into_another_conversation() {
        let mut l =
            link(SimCar::new().with_chatter(0x7D6, &[0x62, 0xF1, 0x90, 1, 2, 3, 4, 5, 6, 7]));
        let all = crate::vehicles::builtin();
        let list = uds::sweep(&all);
        assert!(list.iter().any(|m| m.tx == 0x7D6), "7D6 is in the list");
        sent(&mut l);
        let mut guard = uds::ScanGuard::new(&all);
        let found: Vec<u32> = list
            .iter()
            .filter_map(|m| guard.find(&mut l, m).unwrap())
            .map(|m| m.tx)
            .collect();
        assert_eq!(
            found,
            vec![0x700, 0x701, 0x780, 0x7B0, 0x7C0, 0x7C4, 0x7E0, 0x7E1]
        );
        let frames = sent(&mut l);
        assert!(
            !frames.iter().any(|f| f.data[0] & 0xF0 == 0x30),
            "flow control went out: {:?}",
            frames.iter().find(|f| f.data[0] & 0xF0 == 0x30)
        );
        assert!(frames.iter().all(|f| f.data[..2] == [0x02, 0x3E]));
        assert!(guard.never_sends_on(0x7D6));
        assert!(!frames.iter().any(|f| f.id == 0x7D6));
        let heard = l.probe(0x702, 0x70A, &[0x3E, 0x00]).unwrap();
        assert!(
            heard
                .iter()
                .any(|a| a.from == "7D6" && a.data == [0x62, 0xF1, 0x90, 1, 2, 3]),
            "{heard:?}"
        );
        assert!(sent(&mut l).iter().all(|f| f.data[0] & 0xF0 != 0x30));
    }

    /// ICA-103: a probe hears at least what a request to the guessed answer ID alone hears, there too where the wide range
    /// does not reach: a module a profile names at 6F0 with no answer ID, answering at 6F8, is found there, on raw CAN as
    /// through an ELM327 (which probes it at 6F8 alone).
    #[test]
    fn the_probe_hears_a_guess_below_the_wide_range() {
        let m = crate::vehicles::ModuleAddr {
            tx: 0x6F0,
            rx: None,
            name: "a module below 700".into(),
            ext: None,
            bus: None,
            checked: false,
            kind: String::new(),
            source: String::new(),
            same_as: None,
        };
        let car = || SimCar::new().with_module(0x6F0, 0x6F8);
        let mut l = link(car());
        let mut elm = crate::elm::Elm::connect(Box::new(car())).unwrap();
        for link in [&mut l as &mut dyn Link, &mut elm] {
            let found = uds::ScanGuard::new(&[]).find(link, &m).unwrap();
            assert_eq!(found.map(|f| f.rx()), Some(0x6F8), "{}", link.adapter());
        }
    }

    #[test]
    fn long_requests_follow_the_modules_flow_control() {
        // seven identifiers in one read: 15 bytes, a first frame and two consecutive frames
        let req: Vec<u8> = [0x22]
            .into_iter()
            .chain(
                [0xF187u16, 0xF188, 0xF190, 0xF187, 0xF188, 0xF190, 0xF187]
                    .iter()
                    .flat_map(|d| d.to_be_bytes()),
            )
            .collect();
        let mut bus = SimBus::new(SimCar::new());
        // the engine asks to wait twice, then takes one frame per flow control
        (bus.flow, bus.waits) = ((1, 0), 2);
        let mut l = CanLink::connect(bus, "vcan0").unwrap();
        sent(&mut l);
        let a = l.request_to(0x7E0, 0x7E8, &req).unwrap();
        assert_eq!(&a[0].data[..3], &[0x62, 0xF1, 0x87]);
        assert!(String::from_utf8_lossy(&a[0].data).contains(VIN));
        let pcis: Vec<u8> = sent(&mut l)
            .iter()
            .filter(|f| f.id == 0x7E0)
            .map(|f| f.data[0])
            .collect();
        assert_eq!(
            &pcis[..3],
            &[0x10, 0x21, 0x22],
            "first frame, then frames 1 and 2: {pcis:02X?}"
        );
        // a module that cannot take it: overflow is an error, not a wait
        let mut l = CanLink::connect(SimBus::new(SimCar::new()), "vcan0").unwrap();
        l.bus.flow = (0, 0);
        l.bus.waits = 11;
        let e = l.request_to(0x7E0, 0x7E8, &req).unwrap_err().to_string();
        assert!(e.contains("wait"), "{e}");
        // a long request to every module is refused before anything is sent
        sent(&mut l);
        assert!(l
            .request(&[0x01, 0x0C, 0x0D, 0x05, 0x0B, 0x0F, 0x11, 0x04])
            .is_err());
        assert!(sent(&mut l).is_empty());
    }

    #[test]
    fn a_message_cut_short_is_an_error_not_a_short_answer() {
        let mut bus = SimBus::new(SimCar::new());
        bus.stall = true;
        let mut l = CanLink::with_timing(
            bus,
            "vcan0",
            Timing {
                answer: Duration::from_millis(20),
                pending: Duration::from_millis(50),
                frame: Duration::from_millis(20),
            },
        )
        .unwrap();
        // the engine's part number comes in a first frame only
        let e = l
            .request_to(0x7E0, 0x7E8, &[0x22, 0xF1, 0x87])
            .unwrap_err()
            .to_string();
        assert!(e.contains("message of 15 bytes ended after 6"), "{e}");
        // the VIN to every module: no whole answer at all is an error, and the sender is noted
        assert!(l.request(&[0x09, 0x02]).is_err());
        let notes = l.take_dropped();
        assert!(
            notes.len() == 1 && notes[0].starts_with("7E8's answer to 09 02"),
            "{notes:?}"
        );
        // short answers still read
        assert!(uds::present(&mut l, 0x7E0, 0x7E8).unwrap());
    }

    #[test]
    fn the_read_only_backstop_holds_before_any_frame() {
        crate::lock::switch_for_test(&[VIN]);
        let mut l = link(SimCar::engine_off());
        sent(&mut l);
        let e = l.request(&[0x04]).unwrap_err();
        assert!(matches!(e, ObdError::ReadOnly(_)), "{e}");
        let e = l
            .request_to(0x7C0, 0x7C8, &[0x2E, 0xA0, 0x01, 0x00])
            .unwrap_err();
        assert!(matches!(e, ObdError::ReadOnly(_)), "{e}");
        // only the VIN reads that checked the switch went out: no clear, no write
        let frames = sent(&mut l);
        assert!(!frames.iter().any(|f| f.id == 0x7C0), "{frames:?}");
        assert!(
            !frames.iter().any(|f| f.data[..2] == [0x01, 0x04]),
            "{frames:?}"
        );
        assert!(l.request(&[0x01, 0x0C]).is_ok(), "reads go");
        crate::lock::switch_for_test(&[]);
    }

    /// The frame source's own notes of frames it lost (an OpenPort's inbox that overflowed) come out with the link's own
    /// `take_dropped`, once.
    #[test]
    fn a_frame_sources_lost_frames_are_among_the_links_notes() {
        struct Losing(SimBus, bool);
        impl Frames for Losing {
            fn send(&mut self, f: &Frame) -> io::Result<()> {
                self.0.send(f)
            }
            fn recv(&mut self, t: Duration) -> io::Result<Option<Frame>> {
                self.0.recv(t)
            }
            fn take_dropped(&mut self) -> Vec<String> {
                std::mem::take(&mut self.1)
                    .then(|| "3 frames were lost unread".to_string())
                    .into_iter()
                    .collect()
            }
        }
        let mut l = CanLink::connect(Losing(SimBus::new(SimCar::new()), true), "x").unwrap();
        assert_eq!(l.take_dropped(), ["3 frames were lost unread"]);
        assert!(l.take_dropped().is_empty());
    }

    #[test]
    fn nothing_on_the_bus_is_no_vehicle() {
        struct Quiet;
        impl Frames for Quiet {
            fn send(&mut self, _: &Frame) -> io::Result<()> {
                Ok(())
            }
            fn recv(&mut self, _: Duration) -> io::Result<Option<Frame>> {
                Ok(None)
            }
        }
        let e = CanLink::connect(Quiet, "can0").err().unwrap();
        assert!(matches!(e, ObdError::NoConnection(_)), "{e}");
        assert!(e.to_string().contains("can0"));
    }

    /// ICA-107: a bus that reports errors after the first request (what an interface at the wrong bit rate brings: no
    /// acknowledgment, a protocol error, its controller at the warning level, error-passive or bus-off) ends the
    /// connect with that said and what to check, and no further frame: not the second try on 29-bit CAN.
    #[test]
    fn a_bus_reporting_errors_after_the_first_request_ends_the_connect_with_no_further_frame() {
        for t in [
            BusTrouble::NoAck,
            BusTrouble::Protocol,
            BusTrouble::ErrorWarning,
            BusTrouble::ErrorPassive,
            BusTrouble::BusOff,
        ] {
            let mut bus = SimBus::new(SimCar::new());
            bus.failing = Some((0, t));
            let e = CanLink::connect(&mut bus, "can0").err().unwrap();
            let said = e.to_string();
            assert!(matches!(e, ObdError::Adapter(_)), "{t:?}: {said}");
            assert!(said.contains(t.words()), "{t:?}: {said}");
            assert!(
                said.contains("stopped sending") && said.contains("`ip -details link show can0`"),
                "{t:?}: {said}"
            );
            assert_eq!(bus.sent.len(), 1, "{t:?}: only the first request went out");
            assert_eq!(
                (bus.sent[0].id, &bus.sent[0].data[..3]),
                (0x7DF, &[0x02, 0x01, 0x00][..]),
                "{t:?}"
            );
        }
        // a bus that answers nothing and reports nothing is still tried on 29-bit CAN, as before
        struct Quiet(usize);
        impl Frames for Quiet {
            fn send(&mut self, _: &Frame) -> io::Result<()> {
                self.0 += 1;
                Ok(())
            }
            fn recv(&mut self, _: Duration) -> io::Result<Option<Frame>> {
                Ok(None)
            }
        }
        let mut quiet = Quiet(0);
        assert!(matches!(
            CanLink::connect(&mut quiet, "can0").err().unwrap(),
            ObdError::NoConnection(_)
        ));
        assert_eq!(quiet.0, 2, "11-bit, then 29-bit");
    }

    /// One attribute of a netlink answer, padded to four bytes as the kernel writes it.
    fn attr(kind: u16, payload: &[u8]) -> Vec<u8> {
        let mut a = ((4 + payload.len()) as u16).to_ne_bytes().to_vec();
        a.extend_from_slice(&kind.to_ne_bytes());
        a.extend_from_slice(payload);
        while !a.len().is_multiple_of(4) {
            a.push(0);
        }
        a
    }

    /// The kernel's answer to RTM_GETLINK for a `can` link in this state (linux/can/netlink.h's `enum can_state`) with
    /// these error counters, made up as the kernel lays it out; read by `socketcan::link_state_in`.
    fn netlink_state(state: u32, tx: u16, rx: u16) -> crate::socketcan::LinkState {
        let mut timing = 250_000u32.to_ne_bytes().to_vec();
        timing.extend_from_slice(&[0; 28]);
        let data = [
            attr(1, &timing),
            attr(4, &state.to_ne_bytes()),
            attr(8, &[tx.to_ne_bytes(), rx.to_ne_bytes()].concat()),
        ]
        .concat();
        let info = [attr(1, b"can\0"), attr(2 | 0x8000, &data)].concat();
        let attrs = [attr(3, b"can0\0"), attr(18 | 0x8000, &info)].concat();
        let mut m = ((32 + attrs.len()) as u32).to_ne_bytes().to_vec();
        m.extend_from_slice(&16u16.to_ne_bytes());
        m.extend_from_slice(&[0; 10]);
        m.extend_from_slice(&[0; 16]);
        m.extend_from_slice(&attrs);
        crate::socketcan::link_state_in(&m).expect("a can link's state")
    }

    /// ICA-107: an interface the kernel says is error-passive or bus-off (or at the warning level, or down) is refused
    /// before anything is sent, with its state and counters and what to check; a healthy one connects as it always has.
    #[test]
    fn a_link_already_in_trouble_is_refused_before_anything_is_sent() {
        for (state, words) in [(1, "error-warning"), (2, "error-passive"), (3, "bus-off")] {
            let mut bus = SimBus::new(SimCar::new());
            bus.link = Some(netlink_state(state, 136, 2));
            let e = CanLink::connect(&mut bus, "can0")
                .err()
                .unwrap()
                .to_string();
            assert!(
                e.contains(&format!(
                    "can0 is {words}, transmit errors 136, receive errors 2 before Icarus sent anything"
                )),
                "{e}"
            );
            assert!(e.contains("`ip -details link show can0`"), "{e}");
            assert!(bus.sent.is_empty(), "{words}: nothing was sent");
        }
        // an interface that is down is said to be down, not at a wrong rate; nothing is sent on it either
        let mut bus = SimBus::new(SimCar::new());
        bus.link = Some(netlink_state(4, 0, 0));
        let e = CanLink::connect(&mut bus, "can0")
            .err()
            .unwrap()
            .to_string();
        assert!(
            e.contains("can0 is down (stopped)")
                && e.contains("ip link set can0 up type can bitrate"),
            "{e}"
        );
        assert!(bus.sent.is_empty());
        // error-active (and a sleeping controller, which a frame wakes): connected as today, frame for frame
        let mut usual = SimBus::new(SimCar::new());
        let before = {
            let l = CanLink::connect(&mut usual, "can0").unwrap();
            assert_eq!(l.protocol(), Protocol::Can11At500);
            l.frames().sent.clone()
        };
        for state in [0, 5] {
            let mut bus = SimBus::new(SimCar::new());
            bus.link = Some(netlink_state(state, 0, 0));
            let mut l = CanLink::connect(&mut bus, "can0").unwrap();
            assert_eq!(j1979::vin(&mut l).unwrap().as_deref(), Some(VIN));
            assert_eq!(l.adapter(), "SocketCAN can0");
            assert_eq!(bus.sent[..before.len()], before[..], "the same frames");
        }
    }

    /// ICA-107 after the connect: trouble reported in the middle of a session stops the link for good. The request
    /// under way fails with why, and every later one (a read, a hand-back, a probe) is refused with nothing sent; a
    /// long request stops between two frames.
    #[test]
    fn trouble_on_the_bus_later_stops_the_link_for_good() {
        let mut bus = SimBus::new(SimCar::engine_off());
        let mut l = CanLink::connect(&mut bus, "can0").unwrap();
        assert!(l.request(&[0x01, 0x0C]).is_ok());
        let n = l.frames().sent.len();
        l.frames_mut().failing = Some((n, BusTrouble::NoAck));
        let e = l.request(&[0x01, 0x0C]).unwrap_err().to_string();
        assert!(
            e.contains(
                "can0 reported that nothing acknowledged its frame (the ignition is off, the plug is not seated, or \
                 the bit rate is wrong)"
            ) && e.contains("sends nothing more on this connection")
                && e.contains("A new connection asks again with one request"),
            "{e}"
        );
        assert_eq!(
            l.frames().sent.len(),
            n + 1,
            "the one frame that brought it"
        );
        // the bus would answer again: the link stays stopped all the same
        l.frames_mut().failing = None;
        for r in [
            l.request(&[0x01, 0x0C]),
            l.request_to(0x7E0, 0x7E8, &[0x3E, 0x00]),
            l.request_to(0x7E0, 0x7E8, &[0x10, 0x01]),
            l.probe(0x7E0, 0x7E8, &[0x3E, 0x00]),
        ] {
            let e = r.unwrap_err();
            assert!(
                matches!(&e, ObdError::Adapter(m) if m.contains("stopped sending")),
                "{e}"
            );
        }
        assert_eq!(l.frames().sent.len(), n + 1, "nothing more went out");
        drop(l);
        // a long request: its first frame brings the trouble, and no consecutive frame follows
        let mut bus = SimBus::new(SimCar::engine_off());
        let mut l = CanLink::connect(&mut bus, "can0").unwrap();
        let n = l.frames().sent.len();
        l.frames_mut().failing = Some((n, BusTrouble::Protocol));
        let long = [&[0x22][..], &[0xF1, 0x90].repeat(8)].concat();
        let e = l.request_to(0x7E0, 0x7E8, &long).unwrap_err().to_string();
        assert!(e.contains("a protocol error on the bus"), "{e}");
        assert_eq!(l.frames().sent.len(), n + 1, "the first frame only");
        // and the interface's own counters are named when it tells them
        let mut bus = SimBus::new(SimCar::engine_off());
        let mut l = CanLink::connect(&mut bus, "can0").unwrap();
        let n = l.frames().sent.len();
        l.frames_mut().failing = Some((n, BusTrouble::ErrorPassive));
        l.frames_mut().link = Some(netlink_state(2, 128, 0));
        let e = l.request(&[0x01, 0x0C]).unwrap_err().to_string();
        assert!(
            e.contains(
                "(the interface is now error-passive, transmit errors 128, receive errors 0)"
            ),
            "{e}"
        );
    }

    /// ICA-107, the key turned off and on again under a recording on a CAN interface (the review's lock-out): the
    /// frame sent into the sleeping bus is acknowledged by nothing, the link stops, and the controller is left
    /// error-passive at 128 transmit errors with no receive errors. Each new connection (the recording's reopen) may
    /// ask its one first request, gets the same answer and sends nothing more; with the key on again it connects and
    /// reads, and the controller's reports on its way back down (the warning level, then error-active) stop nothing.
    /// From error-active the warning level reached again is trouble as ever.
    #[test]
    fn after_key_off_a_new_connection_asks_once_and_goes_on_at_key_on() {
        let mut bus = SimBus::new(SimCar::new());
        {
            let mut l = CanLink::connect(&mut bus, "can0").unwrap();
            assert!(l.request(&[0x01, 0x0C]).is_ok());
            let n = l.frames().sent.len();
            // key off: no module is awake to acknowledge
            l.frames_mut().failing = Some((n, BusTrouble::NoAck));
            let e = l.request(&[0x01, 0x0C]).unwrap_err().to_string();
            assert!(
                e.contains("the ignition is off, the plug is not seated, or the bit rate is wrong"),
                "{e}"
            );
            assert!(!e.contains("An interface set to another bit rate"), "{e}");
            assert!(l.request(&[0x01, 0x0C]).is_err());
            assert_eq!(
                l.frames().sent.len(),
                n + 1,
                "stopped: nothing more on this link"
            );
        }
        // what that leaves, by the kernel's account
        bus.link = Some(netlink_state(2, 128, 0));
        for attempt in 0..3 {
            let before = bus.sent.len();
            let e = CanLink::connect(&mut bus, "can0")
                .err()
                .unwrap()
                .to_string();
            assert!(e.contains("the ignition is off"), "{attempt}: {e}");
            assert_eq!(
                bus.sent.len(),
                before + 1,
                "{attempt}: one request, no more"
            );
        }
        // key on: the same interface, still error-passive until a frame goes through
        bus.failing = None;
        let mut l = CanLink::connect(&mut bus, "can0").expect("connected again by itself");
        assert_eq!(j1979::vin(&mut l).unwrap().as_deref(), Some(VIN));
        // its counter comes down with each frame that goes through: 127 is the warning level, then error-active
        l.frames_mut().report(BusTrouble::ErrorWarning);
        assert!(
            l.request(&[0x01, 0x0C]).is_ok(),
            "coming down is not trouble"
        );
        l.frames_mut().report(BusTrouble::ErrorWarning);
        assert!(
            l.request(&[0x01, 0x0C]).is_ok(),
            "nor the same level said again"
        );
        l.frames_mut().report(BusTrouble::Recovered);
        assert!(l.request(&[0x01, 0x0C]).is_ok());
        l.frames_mut().report(BusTrouble::ErrorWarning);
        let e = l.request(&[0x01, 0x0C]).unwrap_err().to_string();
        assert!(e.contains("reached the error-warning level"), "{e}");
        assert!(l.request(&[0x01, 0x0C]).is_err(), "and for good");
        drop(l);
        // the same from the warning level (127 transmit errors after one frame went through, then key off again)
        bus.link = Some(netlink_state(1, 127, 0));
        let mut l = CanLink::connect(&mut bus, "can0").unwrap();
        l.frames_mut().report(BusTrouble::ErrorPassive);
        assert!(
            l.request(&[0x01, 0x0C]).is_err(),
            "worse than it was is trouble"
        );
    }

    /// ICA-107 and ICA-112 together, through the recorder itself (`drive::run`, what `icarus record` runs) on a CAN
    /// interface: the key goes off in the middle of a recording, the frame into the sleeping bus is acknowledged by
    /// nothing and the link stops; the recorder opens the adapter again, each try asks its one request and is told the
    /// ignition is off; the key comes back and the same recording goes on by itself, with nobody bringing the interface
    /// down and up. The phases follow the frames on the bus, not the clock.
    #[test]
    fn a_recording_on_a_can_interface_goes_on_by_itself_after_the_key_was_off() {
        use crate::drive::{run, Config, Driver, Plan};
        use crate::socketcan::{CanState, LinkState};
        use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
        use std::sync::{Arc, Mutex};

        /// The one simulated bus, as each connection's link reaches it.
        struct OnBus(Arc<Mutex<SimBus>>);
        impl Frames for OnBus {
            fn send(&mut self, f: &Frame) -> io::Result<()> {
                self.0.lock().unwrap().send(f)
            }
            fn recv(&mut self, timeout: Duration) -> io::Result<Option<Frame>> {
                self.0.lock().unwrap().recv(timeout)
            }
            fn take_trouble(&mut self) -> Option<BusTrouble> {
                self.0.lock().unwrap().take_trouble()
            }
            fn link_state(&mut self) -> Option<LinkState> {
                self.0.lock().unwrap().link_state()
            }
        }

        /// 0: recording; 1: the key is off; 2: the key is on again; 3: enough rows since.
        struct Bench {
            bus: Arc<Mutex<SimBus>>,
            dir: std::path::PathBuf,
            phase: AtomicU8,
            mark: AtomicUsize,
            /// The frames each refused try to open sent.
            tries: Vec<usize>,
            said: Vec<String>,
            until: Instant,
        }
        impl Driver for Bench {
            fn open(&mut self) -> Result<Box<dyn Link>, String> {
                let before = self.bus.lock().unwrap().sent.len();
                match CanLink::connect(OnBus(self.bus.clone()), "can0") {
                    Ok(l) => Ok(Box::new(l)),
                    Err(e) => {
                        let mut bus = self.bus.lock().unwrap();
                        self.tries.push(bus.sent.len() - before);
                        // the third try told so, the key is turned on (the controller still error-passive: its
                        // counter comes down only with the frames that now get through)
                        if self.tries.len() == 3 {
                            bus.failing = None;
                            self.mark.store(bus.sent.len(), Ordering::SeqCst);
                            self.phase.store(2, Ordering::SeqCst);
                        }
                        Err(e.to_string())
                    }
                }
            }
            fn plan(&mut self, link: &mut dyn Link) -> Result<Plan, String> {
                let offered = j1979::supported(link)
                    .map_err(|e| e.to_string())?
                    .into_iter()
                    .flat_map(|s| s.2)
                    .filter(|p| j1979::pid(*p).is_some())
                    .collect();
                Ok(Plan {
                    offered,
                    adapter: link.adapter(),
                    stand_in: link.stand_in(),
                    modules: None,
                    gps: None,
                    accel: None,
                    settings_error: None,
                    dir: self.dir.clone(),
                    keep_awake: false,
                    vin: j1979::vin(link).ok().flatten(),
                    vehicle: None,
                    fuel: None,
                    calibration: None,
                })
            }
            fn stop(&self) -> Option<String> {
                let mut bus = self.bus.lock().unwrap();
                let sent = bus.sent.len();
                match self.phase.load(Ordering::SeqCst) {
                    // some sweeps recorded: the key goes off, and the controller is left as an unanswered frame
                    // leaves it
                    0 if sent >= self.mark.load(Ordering::SeqCst) + 60 => {
                        bus.failing = Some((sent, BusTrouble::NoAck));
                        bus.link = Some(LinkState {
                            bitrate: Some(500_000),
                            state: Some(CanState::ErrorPassive),
                            errors: Some((128, 0)),
                        });
                        self.phase.store(1, Ordering::SeqCst);
                    }
                    2 if sent >= self.mark.load(Ordering::SeqCst) + 60 => {
                        self.phase.store(3, Ordering::SeqCst);
                        return Some("recorded again".into());
                    }
                    _ => {}
                }
                (Instant::now() >= self.until).then(|| "too long".into())
            }
            fn say(&mut self, line: &str) {
                self.said.push(line.to_string());
            }
        }

        let dir = crate::TestDir::new("can-key-off");
        let bus = Arc::new(Mutex::new(SimBus::new(SimCar::new())));
        let mut bench = Bench {
            bus: bus.clone(),
            dir: dir.to_path_buf(),
            phase: AtomicU8::new(0),
            mark: AtomicUsize::new(0),
            tries: Vec::new(),
            said: Vec::new(),
            until: Instant::now() + Duration::from_secs(60),
        };
        let cfg = Config {
            retry: Duration::from_millis(1),
            ..Config::default()
        };
        let mut n =
            crate::notify::Notifier::new(true, Box::new(crate::notify::tests::StandIn::default()));
        let files = run(&cfg, &mut bench, &mut n).unwrap();
        let said = bench.said.join("\n");
        assert_eq!(bench.phase.load(Ordering::SeqCst), 3, "{said}");
        assert_eq!(bench.tries, [1, 1, 1], "one request each try: {said}");
        assert!(
            said.contains("The adapter stopped answering")
                && said.contains(
                    "the ignition is off, the plug is not seated, or the bit rate is wrong"
                ),
            "{said}"
        );
        assert!(said.contains("Waiting for the adapter ("), "{said}");
        assert_eq!(
            said.matches("Connected: SocketCAN can0").count(),
            2,
            "{said}"
        );
        // one recording, gone on in the same file
        assert_eq!(files.len(), 1, "{files:?}");
        assert_eq!(said.matches("Recording stopped").count(), 1, "{said}");
        let rows = std::fs::read_to_string(&files[0])
            .unwrap()
            .lines()
            .filter(|l| !l.starts_with('#'))
            .count();
        assert!(rows > 4, "{rows} rows");
    }

    /// ICA-107: an interface at the wrong bit rate still stops for good. Its first request brings protocol errors (the
    /// modules' error flags) and ends the connect; what it leaves is receive errors, or a transmit counter past 128,
    /// and with either every later connection is refused before anything is sent. So is one whose counters the kernel
    /// does not give (it cannot be told from an unanswered frame), and bus-off whatever the counters. Even with the
    /// counters of an unanswered frame, the first error report of any kind ends the connect after its one request.
    #[test]
    fn a_wrong_bit_rate_still_stops_for_good() {
        use crate::socketcan::{CanState, LinkState};
        let mut bus = SimBus::new(SimCar::new());
        bus.failing = Some((0, BusTrouble::Protocol));
        let e = CanLink::connect(&mut bus, "can0")
            .err()
            .unwrap()
            .to_string();
        assert!(
            e.contains("a protocol error on the bus")
                && e.contains("An interface set to another bit rate"),
            "{e}"
        );
        assert_eq!(bus.sent.len(), 1);
        let refused = |bus: &mut SimBus, what: &str| {
            for _ in 0..2 {
                let before = bus.sent.len();
                let e = CanLink::connect(&mut *bus, "can0")
                    .err()
                    .unwrap()
                    .to_string();
                assert!(
                    e.contains("before Icarus sent anything, so nothing was sent on it"),
                    "{what}: {e}"
                );
                assert!(e.contains("`ip -details link show can0`"), "{what}: {e}");
                assert_eq!(bus.sent.len(), before, "{what}: nothing was sent");
            }
        };
        for (state, tx, rx) in [
            (1, 104, 17),
            (2, 128, 130),
            (2, 136, 0),
            (1, 96, 1),
            (2, 255, 0),
        ] {
            bus.link = Some(netlink_state(state, tx, rx));
            refused(&mut bus, &format!("state {state}, tx {tx}, rx {rx}"));
        }
        bus.link = Some(LinkState {
            bitrate: Some(500_000),
            state: Some(CanState::ErrorPassive),
            errors: None,
        });
        refused(&mut bus, "no counters");
        for (tx, rx) in [(0, 0), (128, 0), (255, 255)] {
            bus.link = Some(netlink_state(3, tx, rx));
            refused(&mut bus, "bus-off");
        }
        // the counters of an unanswered frame, but the bus answers with errors: one request, and stopped
        bus.link = Some(netlink_state(2, 128, 0));
        let before = bus.sent.len();
        let e = CanLink::connect(&mut bus, "can0")
            .err()
            .unwrap()
            .to_string();
        assert!(e.contains("a protocol error on the bus"), "{e}");
        assert_eq!(bus.sent.len(), before + 1);
    }

    /// ICA-190: on a bus that carries CAN FD frames (what an interface with mtu 72 is) a 62-byte message goes in one frame
    /// of 64 bytes and a 4000-byte one in a first frame and consecutive frames of 64, and both come back whole, the
    /// module answering in the same frames. The first frame announces 4000 as `1F A0`, the single frame escapes as `00 3E`.
    #[test]
    fn can_fd_frames_carry_a_single_frame_and_a_long_message() {
        let mut bus = SimBus::new(SimCar::new());
        bus.fd = Some(64);
        bus.echo = Some(0x7B0);
        let mut l = CanLink::connect(&mut bus, "vcan0").unwrap();
        assert_eq!(l.fd, Some(64));
        let before = l.frames_mut().sent.len();
        let mut one = vec![0x22];
        one.extend((1..62).map(|i| i as u8));
        let a = l.request_to(0x7B0, 0x7B8, &one).unwrap();
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].data[0], 0x62);
        assert_eq!(&a[0].data[1..], &one[1..]);
        let sent = l.frames_mut().sent.clone();
        assert_eq!(sent.len(), before + 1, "one frame for 62 bytes");
        assert_eq!(sent[before].data.len(), 64);
        assert_eq!(&sent[before].data[..2], &[0x00, 62]);

        let mut long = vec![0x22];
        long.extend((1..4000).map(|i| (i * 13) as u8));
        let before = l.frames_mut().sent.len();
        let a = l.request_to(0x7B0, 0x7B8, &long).unwrap();
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].data.len(), 4000);
        assert_eq!(a[0].data[0], 0x62);
        assert_eq!(&a[0].data[1..], &long[1..]);
        let sent = l.frames_mut().sent.clone();
        // 62 bytes in the first frame, 63 in each consecutive one (3938 more: 63 frames, the last 32 bytes), and the
        // tester's own flow control
        let fd: Vec<_> = sent[before..].iter().filter(|f| f.data.len() > 8).collect();
        assert_eq!(fd.len(), 1 + 63);
        assert_eq!(&fd[0].data[..2], &[0x1F, 0xA0]);
        assert!(fd.iter().all(|f| f.data.len() == 64 || f.data.len() == 48));
        assert_eq!(fd.last().unwrap().data.len(), 48);
    }

    /// ICA-190: a bus that is not set up for CAN FD frames keeps every frame classic, however long the message, and a
    /// message past what classic frames announce (4095) is refused with nothing sent.
    #[test]
    fn a_classic_bus_stays_classic() {
        let mut bus = SimBus::new(SimCar::new());
        bus.echo = Some(0x7B0);
        let mut l = CanLink::connect(&mut bus, "can0").unwrap();
        assert_eq!(l.fd, None);
        let mut long = vec![0x22];
        long.extend(std::iter::repeat_n(7, 300));
        let a = l.request_to(0x7B0, 0x7B8, &long).unwrap();
        assert_eq!(a[0].data.len(), 301);
        assert!(l.frames_mut().sent.iter().all(|f| f.data.len() <= 8));
        let n = l.frames_mut().sent.len();
        let huge = vec![0x22; 4100];
        assert!(l.request_to(0x7B0, 0x7B8, &huge).is_err());
        assert_eq!(l.frames_mut().sent.len(), n);
    }

    /// The same over a real virtual CAN interface, when one exists (it needs root once to make:
    /// `sudo ip link add vcan0 type vcan && sudo ip link set vcan0 up`): a thread plays the simulated vehicle on a second
    /// socket on vcan0.
    #[test]
    #[ignore = "needs a vcan0 interface"]
    fn obd_ii_over_a_real_vcan0() {
        use crate::socketcan;
        let (Ok(tester), Ok(mut car_side)) = (socketcan::open("vcan0"), socketcan::open("vcan0"))
        else {
            eprintln!("no vcan0 here: skipped");
            return;
        };
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let done = stop.clone();
        let car = std::thread::spawn(move || {
            let mut sim = SimBus::new(SimCar::new());
            serve(&mut car_side, &mut sim, || {
                done.load(std::sync::atomic::Ordering::Relaxed)
            })
        });
        let mut l = CanLink::connect(tester, "vcan0").unwrap();
        assert_eq!(j1979::vin(&mut l).unwrap().as_deref(), Some(VIN));
        let id = uds::module_identity(&mut l, 0x7E0, 0x7E8).unwrap();
        assert!(id.contains(&("part number", "89661-ICARUS".to_string())));
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        car.join().unwrap().unwrap();
    }

    /// ICA-305: a BMW's engine computer (6F1.12), a value in one frame and one in several, over a CAN interface: every frame sent, flow control included, begins with the module's address.
    #[test]
    fn a_bmw_engine_is_read_over_can() {
        let mut l = link(SimCar::bmw());
        crate::sim::reads_as_a_bmw(&mut l);
        let frames = sent(&mut l);
        let to_modules: Vec<&Frame> = frames.iter().filter(|f| f.id == 0x6F1).collect();
        assert!(!to_modules.is_empty());
        assert!(
            to_modules
                .iter()
                .all(|f| matches!(f.data[0], 0x12 | 0x18 | 0x5D)),
            "{to_modules:?}"
        );
        assert!(to_modules.iter().any(|f| f.data[1] == 0x30), "flow control");
    }
}
