//! J2534 pass-through devices: the standard interface most tuning and dealer software uses on Windows (SAE J2534-1, the
//! `PassThru...` functions). Icarus does not load anyone's Windows library; each device gets a driver of its own that speaks
//! the device's wire protocol (USB, serial or Wi-Fi) and offers the same handful of operations, `PassThru`. On top of any
//! of them, `PassThruLink` is a `Link`: OBD-II and one-module requests over ISO 15765 (ISO-TP on CAN), with the device
//! doing the segmentation and flow control, as J2534 devices do.
//!
//! Devices: `SimPassThru` (the simulated car, for tests and `--adapter sim:j2534`); the Tactrix OpenPort 2.0 (`openport`,
//! `--adapter openport`); the Drewtech Mongoose Pro (`mongoose`, a raw-CAN cable, so `open_link` puts `canlink::CanLink`
//! over it rather than `PassThruLink`); the WiFlash (VF Tuner's ESP32 device) once its protocol has been learned by watching it
//! (docs/INTERFACES.md). `open_link` opens the one an `--adapter` names.

use crate::elm::{Answer, ObdError, Protocol};
use crate::link::Link;
use crate::port::J2534Device;
use crate::sim::SimCar;
use icarus_core::moddata::capture::answer_ext;
use std::time::{Duration, Instant};

/// The link to the vehicle through the J2534 device `dev` names (`--adapter openport`, `sim:j2534`): ISO 15765 at
/// 500 kbit/s, as `PassThruLink::connect` opens it; an OpenPort finds 11-bit or 29-bit CAN first (`PassThruLink::find`).
pub fn open_link(dev: &J2534Device) -> Result<Box<dyn Link>, String> {
    let e = |x: ObdError| x.to_string();
    Ok(match dev {
        J2534Device::Sim => {
            Box::new(PassThruLink::connect(SimPassThru::new(SimCar::new())).map_err(e)?)
        }
        J2534Device::OpenPort(Some(path)) => {
            Box::new(PassThruLink::find(crate::openport::open_tty(path).map_err(e)?).map_err(e)?)
        }
        // a raw-CAN cable: Icarus's own ISO-TP over it, at OBD-II's 500 kbit/s
        J2534Device::Mongoose(path) => {
            let cable = crate::mongoose::open_tty(path, 500_000).map_err(e)?;
            let label = cable.label();
            Box::new(
                crate::canlink::CanLink::connect(cable, path)
                    .map_err(e)?
                    .named(label)
                    .with_bitrate(Some(500_000)),
            )
        }
        // the port found is named, as `--adapter` did not say it
        J2534Device::OpenPort(None) => {
            let path = crate::openport::find(std::path::Path::new("/sys/bus/usb/devices"))?;
            let at = |x: ObdError| format!("{path}: {x}");
            Box::new(PassThruLink::find(crate::openport::open_tty(&path).map_err(at)?).map_err(at)?)
        }
    })
}

/// The J2534 protocols Icarus uses. J1850 and Chrysler SCI are left out: none of the vehicles in view use them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum J2534Protocol {
    /// Raw CAN frames.
    Can,
    /// ISO-TP over CAN: the device segments and reassembles, and sends flow control.
    Iso15765,
    /// KWP2000 on the K-line.
    Iso14230,
    /// ISO 9141 on the K-line.
    Iso9141,
}

/// One message on a channel: on CAN its 11- or 29-bit ID and the payload (for ISO 15765 the whole reassembled message).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PassThruMsg {
    pub id: u32,
    pub data: Vec<u8>,
    /// ISO 15765 with extended addressing (J2534-1's ISO15765_ADDR_TYPE): the address byte that goes first on the wire, in
    /// front of `data`. None: normal addressing. A message read never carries it (`PassThruLink` takes it off).
    pub ext: Option<u8>,
    /// When the cable says the message was received or sent, in its own microseconds (J2534-1's Timestamp): a 32-bit
    /// counter that wraps about every 71.6 minutes (`Unwrap` carries it on). None where the device gives none.
    pub timestamp: Option<u32>,
    /// A message of our own coming back (J2534-1's TX_MSG_TYPE in RxStatus), only when loopback is on
    /// (`config::LOOPBACK`).
    pub loopback: bool,
}

impl PassThruMsg {
    /// A message to or from `id`, with no extended address, no timestamp and not a loopback.
    pub fn new(id: u32, data: Vec<u8>) -> PassThruMsg {
        PassThruMsg {
            id,
            data,
            ext: None,
            timestamp: None,
            loopback: false,
        }
    }
}

/// The cable's 32-bit microsecond timestamps carried on as one running count: each one adds the distance from the one
/// before, so the wrap at 2^32 (about every 71.6 minutes) does not send time backwards. A step of less than half a wrap
/// (about 35.8 minutes) forward is time passing; a step the other way of less than half a wrap is a stamp older than the
/// last (a loopback or send-done stamp), which takes the count back by that much instead of a whole wrap forward. A bus
/// that is heard at all makes steps far smaller than either.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Unwrap {
    last: Option<u32>,
    total: i64,
}

impl Unwrap {
    /// The running count in microseconds since the first timestamp given (0 for the first); it can fall when a stamp is
    /// older than the one before.
    pub fn feed(&mut self, ts: u32) -> i64 {
        if let Some(last) = self.last {
            // (the two's complement reading of the distance: below half a wrap forward, else backward)
            self.total += i64::from(ts.wrapping_sub(last) as i32);
        }
        self.last = Some(ts);
        self.total
    }
}

/// J2534-1's configuration parameters (PassThruIoctl GET_CONFIG, SET_CONFIG), the ones Icarus uses.
pub mod config {
    /// The bit rate.
    pub const DATA_RATE: u32 = 0x01;
    /// 1: the device gives back each message sent as a message received (`PassThruMsg::loopback`).
    pub const LOOPBACK: u32 = 0x03;
    /// ISO 15765's block size (BS) the device puts in its flow control to a module's long answer: 0 sends all at once.
    pub const ISO15765_BS: u32 = 0x1E;
    /// ISO 15765's separation time (STmin, ISO-TP's byte) the device asks a module for between consecutive frames.
    pub const ISO15765_STMIN: u32 = 0x1F;
}

/// What a message filter does with a message (J2534-1's PassThruStartMsgFilter, FilterType). The ISO 15765 flow-control filter
/// has its own call (`PassThru::flow_control`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterKind {
    /// Messages whose bits under the mask equal the pattern's come in (PASS_FILTER, 1).
    Pass,
    /// Messages whose bits under the mask equal the pattern's are dropped (BLOCK_FILTER, 2).
    Block,
}

/// What a device that lacks a J2534 operation says.
fn unsupported(what: &str) -> ObdError {
    ObdError::Adapter(format!("this J2534 device does not do {what} (yet)"))
}

/// What a device says about itself (J2534 PassThruReadVersion).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Versions {
    pub device: String,
    pub firmware: String,
    pub api: String,
}

/// The operations of a J2534 device Icarus needs, by the standard's meaning.
pub trait PassThru {
    fn version(&mut self) -> Result<Versions, ObdError>;
    /// Opens a channel (PassThruConnect); returns its ID.
    fn connect(&mut self, protocol: J2534Protocol, baud: u32) -> Result<u32, ObdError>;
    fn disconnect(&mut self, channel: u32) -> Result<(), ObdError>;
    /// An ISO 15765 flow-control filter (PassThruStartMsgFilter, FLOW_CONTROL_FILTER): answers from `rx` are taken in, and
    /// flow control for them is sent to `tx`. Returns the filter's ID.
    fn flow_control(&mut self, channel: u32, tx: u32, rx: u32) -> Result<u32, ObdError>;
    /// `connect` for ISO 15765 or raw CAN with 29-bit IDs (J2534-1's CAN_29BIT_ID flag) when `id29`. A device that cannot
    /// refuses it.
    fn connect_ext(
        &mut self,
        protocol: J2534Protocol,
        baud: u32,
        id29: bool,
    ) -> Result<u32, ObdError> {
        if id29 {
            Err(unsupported("29-bit CAN IDs"))
        } else {
            self.connect(protocol, baud)
        }
    }
    /// `flow_control` for ISO 15765 with extended addressing (ISO15765_ADDR_TYPE): the address byte `ext` follows the ID in
    /// the filter's flow control, and the one the answers begin with (`answer_ext`) in its pattern. A device that cannot
    /// refuses it.
    fn flow_control_ext(
        &mut self,
        channel: u32,
        tx: u32,
        rx: u32,
        ext: Option<u8>,
    ) -> Result<u32, ObdError> {
        match ext {
            None => self.flow_control(channel, tx, rx),
            Some(_) => Err(unsupported("extended addressing")),
        }
    }
    /// A pass or block filter on raw CAN or the K-line (J2534-1's PASS_FILTER, BLOCK_FILTER): a message is taken in when its
    /// ID (on the K-line, its first four bytes) under `mask` equals `pattern`. J2534-1's default is that a channel with no
    /// pass filter passes nothing, so reading raw CAN or the K-line starts with one (mask 0, pattern 0 passes everything).
    /// Returns the filter's ID.
    fn start_filter(
        &mut self,
        _channel: u32,
        _kind: FilterKind,
        _mask: u32,
        _pattern: u32,
    ) -> Result<u32, ObdError> {
        Err(unsupported("pass and block filters"))
    }
    /// Ends a filter (PassThruStopMsgFilter).
    fn stop_filter(&mut self, _channel: u32, _filter: u32) -> Result<(), ObdError> {
        Err(unsupported("stopping a filter"))
    }
    /// Reads a configuration parameter (`config`; PassThruIoctl GET_CONFIG).
    fn get_config(&mut self, _channel: u32, _param: u32) -> Result<u32, ObdError> {
        Err(unsupported("reading a configuration parameter"))
    }
    /// Sets a configuration parameter (`config`; PassThruIoctl SET_CONFIG).
    fn set_config(&mut self, _channel: u32, _param: u32, _value: u32) -> Result<(), ObdError> {
        Err(unsupported("setting a configuration parameter"))
    }
    /// Sends one message (PassThruWriteMsgs).
    fn write(&mut self, channel: u32, msg: &PassThruMsg, timeout: Duration)
        -> Result<(), ObdError>;
    /// The next message received on the channel, or None when none came in `timeout` (PassThruReadMsgs).
    fn read(&mut self, channel: u32, timeout: Duration) -> Result<Option<PassThruMsg>, ObdError>;
    /// The voltage at the OBD port (PassThruIoctl READ_VBATT), when the device measures it.
    fn battery_voltage(&mut self) -> Result<Option<f64>, ObdError>;
    /// Whether the device, as it was opened, is on a cable all the way (`Link::wired`). Not unless it can tell.
    fn wired(&self) -> bool {
        false
    }
    /// What the device reaches in place of a vehicle, when it reaches none (`Link::stand_in`).
    fn stand_in(&self) -> Option<crate::link::StandIn> {
        None
    }
}

/// How long a module has to start answering (ISO 15765-3's P2) and, after it said "response pending" (7F xx 78), how much
/// longer it may take each time (P2*).
const P2: Duration = Duration::from_millis(1000);
const P2_STAR: Duration = Duration::from_millis(5000);

/// The waits of a J2534 link (ICA-152: fields, as `canlink::Timing`, no longer constants): `answer` is P2, how long a
/// module has to start answering, `pending` how long after each "response pending" (P2*, the module's own when it gave
/// one: `PassThruLink::note_session_answer`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timing {
    pub answer: Duration,
    pub pending: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            answer: P2,
            pending: P2_STAR,
        }
    }
}
const OBD_FUNCTIONAL: u32 = 0x7DF;
/// OBD-II's functional request on 29-bit CAN (ISO 15765-4): priority 18, DB (functional), target 33, from the tester F1.
const OBD_FUNCTIONAL_29: u32 = 0x18DB_33F1;

/// The (request ID, answer ID) of the module at slot `i` (0-7) that the link opens a flow-control filter for at the start:
/// on 11-bit CAN the engine-side 7E0-7E7 answered from 7E8-7EF, on 29-bit CAN the modules at addresses 10-17 (18DAxxF1 answered
/// from 18DAF1xx, as `canlink` hears them).
fn module_pair(can29: bool, i: u32) -> (u32, u32) {
    if can29 {
        (0x18DA_00F1 | ((0x10 + i) << 8), 0x18DA_F100 | (0x10 + i))
    } else {
        (0x7E0 + i, 0x7E8 + i)
    }
}

/// How an answer's sender is written: three digits, or eight for a 29-bit ID (as `canlink` and the ELM327 show them).
fn sender(id: u32) -> String {
    if id > 0x7FF {
        format!("{id:08X}")
    } else {
        format!("{id:03X}")
    }
}

/// A J2534 device as Icarus's link to the vehicle (ISO 15765 on 11-bit or 29-bit CAN, at 500 kbit/s unless one was named).
pub struct PassThruLink<D: PassThru> {
    dev: D,
    channel: u32,
    name: String,
    /// (tx, rx, address byte) triples that have a flow-control filter.
    pairs: Vec<(u32, u32, Option<u8>)>,
    /// The channel is on 29-bit CAN (ISO 15765-4's second protocol).
    can29: bool,
    /// The bit rate the channel was opened at.
    bitrate: u32,
    /// The address byte of extended addressing for `request_to` (`Link::set_ext`: Toyota's gateway at 750).
    ext: Option<u8>,
    pub timing: Timing,
    /// P2* learned per (tx, rx) module pair from `10 xx` answers (never below `timing.pending`, at least 5 s).
    learned: std::collections::BTreeMap<(u32, u32), Duration>,
    /// `note_session_answer` was called: the caller chose the wait link-wide, so nothing is learned on top of it.
    explicit_wait: bool,
}

impl<D: PassThru> PassThruLink<D> {
    /// Opens an ISO 15765 channel and the filters for OBD-II's eight engine-side modules (7E0-7E7 answered from 7E8-7EF).
    pub fn connect(dev: D) -> Result<Self, ObdError> {
        Self::with_timing(dev, Timing::default())
    }

    /// Reads P2* from a module's positive answer to a session change (`50 xx P2 P2*`) and waits that long (plus
    /// `policy`'s margin, at most its cap) after each "response pending" from now on; without the record, the policy's
    /// fallback (5 s by default). Returns the wait now in force (ICA-152).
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

    /// The wait learned for the module `tx`/`rx` from its session answer, if any.
    #[cfg(test)]
    pub(crate) fn learned_wait(&self, tx: u32, rx: u32) -> Option<Duration> {
        self.learned.get(&(tx, rx)).copied()
    }

    /// `connect` with other waits.
    pub fn with_timing(dev: D, timing: Timing) -> Result<Self, ObdError> {
        Self::open_on(dev, timing, false, 500_000)
    }

    /// Finds the vehicle's CAN as `canlink` does (ICA-132): OBD-II's first request (01 00) on 11-bit CAN, then on 29-bit CAN
    /// (CAN_29BIT_ID, the broadcast 18DB33F1, flow-control filters for the modules at 18DAxxF1), both at 500 kbit/s, the rate
    /// of every OBD-II CAN vehicle. Nothing is tried at 250 kbit/s here (`find_at`). A device that cannot open 29-bit CAN
    /// is left on the 11-bit channel, and so is a vehicle that answers on neither (a bench ECM, a module-only session,
    /// the ignition off): the connect does not fail on silence, only the requests do, as with `connect`.
    pub fn find(dev: D) -> Result<Self, ObdError> {
        Self::find_at(dev, 500_000)
    }

    /// `find` at the bit rate the owner named: 500 or 250 kbit/s, nothing else (ISO 15765-4's two). Only a named rate is
    /// ever used other than 500: a wrong rate puts errors on the bus with every frame, and a J2534 cable gives no report of
    /// them (`canlink`'s bus-trouble checks, ICA-107, have nothing to read here), so this is never tried on a guess.
    pub fn find_at(dev: D, bitrate: u32) -> Result<Self, ObdError> {
        if bitrate != 500_000 && bitrate != 250_000 {
            return Err(ObdError::Adapter(format!(
                "ISO 15765-4 runs at 500 or 250 kbit/s, not {bitrate}"
            )));
        }
        let mut link = Self::open_on(dev, Timing::default(), false, bitrate)?;
        match link.request(&[0x01, 0x00]) {
            Ok(a) if !a.is_empty() => return Ok(link),
            Ok(_) | Err(ObdError::NoData) => {}
            Err(e) => return Err(e),
        }
        // 29-bit CAN: the channel is opened again with the flag; a device without it stays as it was
        let d = &mut link.dev;
        let _ = d.disconnect(link.channel);
        match Self::open_channel(&mut link.dev, true, bitrate) {
            Ok((channel, pairs)) => {
                (link.channel, link.pairs, link.can29) = (channel, pairs, true);
            }
            Err(_) => {
                // a device that cannot open 29-bit CAN stays on 11-bit, as `connect` would have left it
                let (channel, pairs) = Self::open_channel(&mut link.dev, false, bitrate)?;
                (link.channel, link.pairs, link.can29) = (channel, pairs, false);
                return Ok(link);
            }
        }
        match link.request(&[0x01, 0x00]) {
            Ok(a) if !a.is_empty() => Ok(link),
            Ok(_) | Err(ObdError::NoData) => {
                // Silence on both widths is not a refusal to connect: a bench ECM, a module-only session or the ignition
                // off are all silent to 01 00, and the module paths used to connect and fail per request. The link goes
                // back to the 11-bit channel `connect` opens (it costs the two answer waits above, once).
                let _ = link.dev.disconnect(link.channel);
                let (channel, pairs) = Self::open_channel(&mut link.dev, false, bitrate)?;
                (link.channel, link.pairs, link.can29) = (channel, pairs, false);
                Ok(link)
            }
            Err(e) => Err(e),
        }
    }

    /// Opens an ISO 15765 channel and the flow-control filters of the eight modules `module_pair` names.
    #[allow(clippy::type_complexity)]
    fn open_channel(
        dev: &mut D,
        can29: bool,
        bitrate: u32,
    ) -> Result<(u32, Vec<(u32, u32, Option<u8>)>), ObdError> {
        let channel = dev.connect_ext(J2534Protocol::Iso15765, bitrate, can29)?;
        let mut pairs = Vec::new();
        for i in 0..8 {
            let (tx, rx) = module_pair(can29, i);
            dev.flow_control(channel, tx, rx)?;
            pairs.push((tx, rx, None));
        }
        Ok((channel, pairs))
    }

    fn open_on(mut dev: D, timing: Timing, can29: bool, bitrate: u32) -> Result<Self, ObdError> {
        let v = dev.version()?;
        let (channel, pairs) = Self::open_channel(&mut dev, can29, bitrate)?;
        // the battery asked once here, so a device that cannot answer fails to connect; a write asks again (`voltage`)
        dev.battery_voltage()?;
        let name = [v.device, v.firmware]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        Ok(PassThruLink {
            dev,
            channel,
            name,
            pairs,
            can29,
            bitrate,
            ext: None,
            timing,
            learned: std::collections::BTreeMap::new(),
            explicit_wait: false,
        })
    }

    /// Sets the flow control the device sends a module whose answer is long (ISO15765_BS and ISO15765_STMIN, J2534-1): a
    /// block size of 0 and a separation time of 0 ask for every frame at once, as fast as the bus goes, for reading a whole
    /// image later. Not used yet by anything that reads.
    pub fn set_flow_control_rates(&mut self, block_size: u8, st_min: u8) -> Result<(), ObdError> {
        self.dev
            .set_config(self.channel, config::ISO15765_BS, u32::from(block_size))?;
        self.dev
            .set_config(self.channel, config::ISO15765_STMIN, u32::from(st_min))
    }

    /// The device itself, to look at (what a simulated one was sent). Read only: a message written to it past `request`
    /// and `request_to` would skip the Read-Only switch's check (`lock`), so nothing outside this module gets the device
    /// to write with. Dropping the link closes the device.
    ///
    /// ```
    /// use icarus_obd::link::Link;
    /// use icarus_obd::passthru::{PassThru, PassThruLink, SimPassThru};
    /// use icarus_obd::sim::SimCar;
    /// let mut l = PassThruLink::connect(SimPassThru::new(SimCar::new())).unwrap();
    /// l.request(&[0x01, 0x00]).unwrap();
    /// let m = l.device().sent[0].clone();
    /// assert_eq!((m.id, m.data), (0x7DF, vec![0x01, 0x00]));
    /// ```
    ///
    /// Writing to the device through it does not build:
    ///
    /// ```compile_fail,E0596
    /// use icarus_obd::link::Link;
    /// use icarus_obd::passthru::{PassThru, PassThruLink, SimPassThru};
    /// use icarus_obd::sim::SimCar;
    /// let mut l = PassThruLink::connect(SimPassThru::new(SimCar::new())).unwrap();
    /// l.request(&[0x01, 0x00]).unwrap();
    /// let m = l.device().sent[0].clone();
    /// l.device().write(0, &m, std::time::Duration::from_secs(1)).unwrap();
    /// ```
    pub fn device(&self) -> &D {
        &self.dev
    }

    /// Sends `data` to `to` and gathers the answers from IDs `from` accepts: a module that says "response pending"
    /// (7F xx 78) is waited for (P2* each time); with `one`, the first real answer ends it.
    fn exchange(
        &mut self,
        to: u32,
        from: impl Fn(u32) -> bool,
        data: &[u8],
        one: bool,
    ) -> Result<Vec<Answer>, ObdError> {
        self.dev.write(
            self.channel,
            &PassThruMsg {
                ext: self.ext,
                ..PassThruMsg::new(to, data.to_vec())
            },
            self.timing.answer,
        )?;
        let mut answers = Vec::new();
        let mut deadline = Instant::now() + self.timing.answer;
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            let Some(mut m) = self.dev.read(self.channel, left)? else {
                break;
            };
            if !from(m.id) {
                continue;
            }
            // extended addressing: the module's address byte first, which is taken off; another's is not an answer
            if let Some(a) = answer_ext(to, self.ext) {
                if m.data.first() != Some(&a) {
                    continue;
                }
                m.data.remove(0);
            }
            if m.data.len() >= 3 && m.data[0] == 0x7F && m.data[2] == 0x78 {
                deadline = Instant::now() + self.timing.pending;
                continue;
            }
            answers.push(Answer {
                from: sender(m.id),
                data: m.data,
            });
            if one {
                break;
            }
        }
        if answers.is_empty() {
            return Err(ObdError::NoData);
        }
        Ok(answers)
    }
}

impl<D: PassThru> PassThruLink<D> {
    /// The backstop under every write path, as on the ELM327 and CAN links: a request that would change the vehicle goes
    /// only when the session is not read-only and the vehicle's Read-Only switch is off.
    fn read_only_check(&mut self, data: &[u8]) -> Result<(), ObdError> {
        if crate::lock::changes_vehicle(data) {
            crate::lock::writes_allowed(self).map_err(ObdError::ReadOnly)?;
        }
        Ok(())
    }
}

impl<D: PassThru> Link for PassThruLink<D> {
    fn request(&mut self, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        self.read_only_check(data)?;
        let can29 = self.can29;
        // (a functional request has no address byte, whatever `set_ext` said)
        let ext = self.ext.take();
        let r = self.exchange(
            if can29 {
                OBD_FUNCTIONAL_29
            } else {
                OBD_FUNCTIONAL
            },
            move |id| {
                if can29 {
                    id & 0xFFFF_FF00 == 0x18DA_F100
                } else {
                    (0x7E8..=0x7EF).contains(&id)
                }
            },
            data,
            false,
        );
        self.ext = ext;
        r
    }

    fn request_to(&mut self, tx: u32, rx: u32, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        self.read_only_check(data)?;
        if self.can29 {
            if tx <= 0x7FF || rx <= 0x7FF || tx > 0x1FFF_FFFF || rx > 0x1FFF_FFFF {
                return Err(ObdError::Adapter(format!(
                    "{tx:X}/{rx:X} are not 29-bit CAN IDs"
                )));
            }
        } else if tx > 0x7FF || rx > 0x7FF {
            return Err(ObdError::Adapter(format!(
                "{tx:X}/{rx:X} are not 11-bit CAN IDs"
            )));
        }
        let ext = self.ext;
        if !self.pairs.contains(&(tx, rx, ext)) {
            self.dev.flow_control_ext(self.channel, tx, rx, ext)?;
            self.pairs.push((tx, rx, ext));
        }
        let saved = self.timing.pending;
        if let Some(l) = self.learned.get(&(tx, rx)) {
            self.timing.pending = saved.max(*l);
        }
        let r = self.exchange(tx, |id| id == rx, data, true);
        self.timing.pending = saved;
        let answers = r?;
        // ICA-152: a positive answer to a session change (`10 xx`) with its record lengthens this module's wait after
        // "response pending" to its P2*: never below the link's own, at least 5 s, no other module, a short answer nothing
        if !self.explicit_wait && data.first() == Some(&0x10) {
            for a in answers.iter().filter(|a| a.data.first() == Some(&0x50)) {
                if let Some(t) = crate::timing::SessionTimes::from_session_answer(&a.data) {
                    let w = crate::timing::Policy::default()
                        .pending(Some(t))
                        .max(crate::timing::DEFAULT_PENDING);
                    self.learned.insert((tx, rx), w);
                    break;
                }
            }
        }
        Ok(answers)
    }

    fn protocol(&self) -> Protocol {
        match (self.can29, self.bitrate) {
            (false, 250_000) => Protocol::Can11At250,
            (true, 250_000) => Protocol::Can29At250,
            (true, _) => Protocol::Can29At500,
            (false, _) => Protocol::Can11At500,
        }
    }

    fn adapter(&self) -> String {
        self.name.clone()
    }

    /// Extended addressing (ISO15765_ADDR_TYPE): `request_to` puts the address byte in front of each message and takes it off
    /// the answer, with a flow-control filter of its own for the address (Toyota's modules behind the gateway at 750). A
    /// device that cannot refuses at the first request.
    fn set_ext(&mut self, ext: Option<u8>) -> Result<(), ObdError> {
        self.ext = ext;
        Ok(())
    }

    /// The battery measured now (`atr 16` on the OpenPort); None when the device cannot answer this time. Never a reading
    /// from when it connected: the write paths judge the battery by this.
    fn voltage(&mut self) -> Option<f64> {
        self.dev.battery_voltage().ok().flatten()
    }

    /// The device as it was opened (`PassThru::wired`): the OpenPort by the serial port it holds.
    fn wired(&self) -> bool {
        self.dev.wired()
    }

    fn stand_in(&self) -> Option<crate::link::StandIn> {
        self.dev.stand_in()
    }
}

/// The simulated car behind a simulated J2534 device: the same modules and answers as `SimCar` behind its simulated ELM327,
/// at the message level a J2534 device works at. Only answers that pass a flow-control filter are delivered, as on a real
/// device.
pub struct SimPassThru {
    car: SimCar,
    channel: Option<u32>,
    /// rx IDs with a filter, each with the address byte its answers begin with, if any.
    filters: Vec<(u32, Option<u8>)>,
    inbox: std::collections::VecDeque<PassThruMsg>,
    /// Every message written to the device, for the tests to look at.
    pub sent: Vec<PassThruMsg>,
    /// A module with a clock on this device (`with_timed`, ICA-152).
    timed: Option<crate::simtime::Timed>,
}

impl SimPassThru {
    pub fn new(car: SimCar) -> SimPassThru {
        SimPassThru {
            car,
            channel: None,
            filters: Vec::new(),
            inbox: Default::default(),
            sent: Vec::new(),
            timed: None,
        }
    }

    /// Puts a module with a clock on the device (ICA-152): a message to `timed.tx` goes to it, not to the simulated
    /// car, and its answers (from `timed.rx`, which must have a filter) come out of `read` at scaled real times, a
    /// silent module taking the whole of a `read`'s timeout.
    pub fn with_timed(mut self, timed: crate::simtime::Timed) -> SimPassThru {
        self.timed = Some(timed);
        self
    }

    /// The module with a clock, to look at.
    pub fn timed(&self) -> Option<&crate::simtime::Timed> {
        self.timed.as_ref()
    }

    fn open(&self, channel: u32) -> Result<(), ObdError> {
        if self.channel == Some(channel) {
            Ok(())
        } else {
            Err(ObdError::Adapter(format!("channel {channel} is not open")))
        }
    }
}

impl PassThru for SimPassThru {
    fn version(&mut self) -> Result<Versions, ObdError> {
        Ok(Versions {
            device: "Icarus simulated J2534".into(),
            firmware: "1.0".into(),
            api: "04.04".into(),
        })
    }

    fn connect(&mut self, protocol: J2534Protocol, baud: u32) -> Result<u32, ObdError> {
        if protocol != J2534Protocol::Iso15765 || baud != 500_000 {
            return Err(ObdError::Adapter(
                "the simulated car speaks ISO 15765 at 500 kbit/s".into(),
            ));
        }
        self.channel = Some(1);
        Ok(1)
    }

    fn disconnect(&mut self, channel: u32) -> Result<(), ObdError> {
        self.open(channel)?;
        self.channel = None;
        self.filters.clear();
        Ok(())
    }

    fn flow_control(&mut self, channel: u32, tx: u32, rx: u32) -> Result<u32, ObdError> {
        self.flow_control_ext(channel, tx, rx, None)
    }

    fn flow_control_ext(
        &mut self,
        channel: u32,
        tx: u32,
        rx: u32,
        ext: Option<u8>,
    ) -> Result<u32, ObdError> {
        self.open(channel)?;
        self.filters.push((rx, answer_ext(tx, ext)));
        Ok(self.filters.len() as u32)
    }

    fn write(
        &mut self,
        channel: u32,
        msg: &PassThruMsg,
        _timeout: Duration,
    ) -> Result<(), ObdError> {
        self.open(channel)?;
        self.sent.push(msg.clone());
        if let Some(t) = self.timed.as_mut().filter(|t| t.tx == msg.id) {
            t.request(&msg.data);
            return Ok(());
        }
        if msg.ext.is_some() {
            for (id, ext, data) in self.car.can_answers(msg.id, msg.ext, &msg.data) {
                if self.filters.contains(&(id, ext)) {
                    // (as a device gives it: the address byte first in the data)
                    let data = ext.into_iter().chain(data).collect();
                    self.inbox.push_back(PassThruMsg::new(id, data));
                }
            }
            return Ok(());
        }
        let answers: Vec<(u32, Vec<u8>)> = if msg.id == OBD_FUNCTIONAL {
            self.car
                .broadcast_answers(&msg.data)
                .into_iter()
                .filter_map(|(h, d)| u32::from_str_radix(h, 16).ok().map(|id| (id, d)))
                .collect()
        } else {
            self.car
                .module_answers(msg.id, &msg.data)
                .into_iter()
                .map(|d| (msg.id + 8, d))
                .collect()
        };
        for (id, data) in answers {
            if self.filters.contains(&(id, None)) {
                self.inbox.push_back(PassThruMsg::new(id, data));
            }
        }
        Ok(())
    }

    fn read(&mut self, channel: u32, timeout: Duration) -> Result<Option<PassThruMsg>, ObdError> {
        self.open(channel)?;
        if let Some(m) = self.inbox.pop_front() {
            return Ok(Some(m));
        }
        match self.timed.as_mut() {
            Some(t) if self.filters.contains(&(t.rx, None)) => Ok(t
                .next(timeout)
                .map(|(_, data)| PassThruMsg::new(t.rx, data))),
            _ => Ok(None),
        }
    }

    fn battery_voltage(&mut self) -> Result<Option<f64>, ObdError> {
        Ok(self.car.battery_volts())
    }

    /// The simulation reaches no vehicle, so it counts as wired, as `Target::wired` says of `sim:j2534`.
    fn wired(&self) -> bool {
        true
    }

    fn stand_in(&self) -> Option<crate::link::StandIn> {
        Some(crate::link::StandIn::Sim)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::j1979;

    fn link() -> PassThruLink<SimPassThru> {
        PassThruLink::connect(SimPassThru::new(SimCar::new())).unwrap()
    }

    #[test]
    fn a_read_only_vehicle_is_never_changed_over_j2534() {
        crate::lock::switch_for_test(&[crate::sim::VIN]);
        let mut l = link();
        assert!(matches!(l.request(&[0x04]), Err(ObdError::ReadOnly(_))));
        assert!(matches!(
            l.request_to(0x7C0, 0x7C8, &[0x2E, 0xA0, 0x01, 0x00]),
            Err(ObdError::ReadOnly(_))
        ));
        assert!(l.request(&[0x01, 0x0C]).is_ok(), "reads go");
        crate::lock::switch_for_test(&[]);
    }

    #[test]
    fn obd_services_read_the_same_over_j2534() {
        let mut l = link();
        assert_eq!(l.adapter(), "Icarus simulated J2534 1.0");
        assert_eq!(l.voltage(), Some(12.6));
        assert_eq!(
            j1979::vin(&mut l).unwrap().as_deref(),
            Some(crate::sim::VIN)
        );
        let rpm = l.request(&[0x01, 0x0C]).unwrap();
        assert_eq!(rpm[0].from, "7E8");
        assert_eq!(&rpm[0].data[..2], &[0x41, 0x0C]);
    }

    #[test]
    fn one_module_and_response_pending() {
        let mut l = link();
        // the engine's identity (UDS 22 F1 87), and the instrument cluster, which first answers "response pending"
        let a = l.request_to(0x7E0, 0x7E8, &[0x22, 0xF1, 0x87]).unwrap();
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].data[0], 0x62);
        let m = l.request_to(0x7C0, 0x7C8, &[0x19, 0x02, 0xFF]).unwrap();
        assert_eq!(
            m[0].data[0], 0x59,
            "the pending answer is waited out, not returned: {m:?}"
        );
        assert!(matches!(
            l.request_to(0x702, 0x70A, &[0x3E, 0x00]),
            Err(ObdError::NoData)
        ));
        assert!(
            l.request_to(0x800, 0x808, &[0x3E, 0x00]).is_err(),
            "29-bit IDs are refused"
        );
    }

    /// ICA-305: a BMW's engine computer (6F1.12), a value in one frame and one in several, over a J2534 device.
    #[test]
    fn a_bmw_engine_is_read_over_j2534() {
        let mut l = PassThruLink::connect(SimPassThru::new(SimCar::bmw())).unwrap();
        crate::sim::reads_as_a_bmw(&mut l);
    }
}
