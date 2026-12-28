//! The link to the vehicle's modules, whatever carries it: an ELM327/STN adapter (`elm`), a J2534 pass-through device
//! (`passthru`: Tactrix OpenPort, VF Tuner's WiFlash, ...), a vehicle over Ethernet (`doip`), or the simulated car. Everything above this (OBD-II services,
//! UDS/KWP, reports, tests) asks through a `Link` and does not care which.
//!
//! Every link to a real vehicle refuses, before sending, a request `lock::changes_vehicle` names when the session is read-only
//! (`--read-only`, ICARUS_READ_ONLY=1) or the vehicle's Read-Only switch is on (`lock::writes_allowed`), as `Elm` does: the
//! write paths check too, but this is the floor.
//!
//! Module IDs are CAN IDs: up to 7FF an 11-bit ID, above it a 29-bit one (Honda's 18DAxxF1).

use crate::elm::{Answer, Elm, ObdError, Protocol};

/// Which modules a link can reach: the ID widths it can send on the vehicle's diagnostic bus (OBD pins 6 and 14), and the
/// other buses it can switch to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reach {
    /// 11-bit module IDs (7E0, 7B0, 241...).
    pub can11: bool,
    /// 29-bit module IDs (18DA30F1...).
    pub can29: bool,
    /// Ford's medium-speed CAN on OBD pins 3 and 11 (`bus = "ms-can"` in a profile).
    pub ms_can: bool,
    /// 29-bit module IDs on a vehicle whose OBD-II runs on 11-bit CAN, reached by switching the adapter's protocol to
    /// 29-bit CAN and back (`Bus::Can29`, ICA-64): an ELM327 that tried ATTP7 and a vehicle on protocol 6. SocketCAN
    /// carries both widths at once (`can29`), and needs no switch.
    pub switch29: bool,
}

impl Reach {
    /// What any link on a vehicle using `p` reaches: the ID width of the vehicle's own ISO 15765 CAN protocol, no other
    /// bus (J1939, heavy trucks' own language, is not one Icarus asks modules in).
    pub fn of(p: Protocol) -> Reach {
        Reach {
            can11: matches!(p, Protocol::Can11At500 | Protocol::Can11At250),
            can29: matches!(p, Protocol::Can29At500 | Protocol::Can29At250),
            ms_can: false,
            switch29: false,
        }
    }
}

/// The CAN bus a link's requests go out on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bus {
    /// The vehicle's diagnostic CAN on OBD pins 6 and 14 (high-speed CAN): every OBD-II request.
    Main,
    /// Ford's medium-speed CAN on pins 3 and 11 (125 kbit/s, 11-bit IDs).
    MsCan,
    /// The same pins at 29-bit IDs (ISO 15765-4 protocol 7, 500 kbit/s) on a vehicle whose OBD-II runs on 11-bit CAN
    /// (protocol 6): the adapter tries protocol 7 (`ATTP7`) and goes back (`ATTP6`), as for the medium-speed CAN.
    Can29,
}

/// What stands where a vehicle would be, on a link that reaches none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StandIn {
    /// Icarus's simulated vehicle, in any of its forms (`sim`, `sim:off`, `sim:replay=FILE`, `sim:j2534`...).
    Sim,
    /// A capture played back (`replay:FILE`).
    Replay,
}

impl StandIn {
    /// In words, as a drive recording's `# stand-in:` line has it.
    pub fn words(self) -> &'static str {
        match self {
            StandIn::Sim => "the simulated vehicle",
            StandIn::Replay => "a replayed capture",
        }
    }
}

pub trait Link {
    /// An OBD-II request to every module (CAN: the functional ID 7DF, or 18DB33F1 on 29-bit CAN); each module's answer.
    fn request(&mut self, data: &[u8]) -> Result<Vec<Answer>, ObdError>;
    /// `request`, for an answer known beforehand to be `frames` CAN frames long from the one module that answers (a
    /// service 01 read, whose values' lengths the standard fixes: `j1979::frames_for`). A link that can end its wait
    /// once that many are in may (ICA-118: an ELM327's response-count digit, `Elm::request_counted`, off unless asked
    /// for); every other link waits as `request` does, which is this default.
    fn request_counted(&mut self, data: &[u8], _frames: usize) -> Result<Vec<Answer>, ObdError> {
        self.request(data)
    }
    /// How many `request_counted` calls the link asked a second time by itself since the last call (an ELM327's
    /// request that failed with the response-count digit, asked again without it): requests on the bus that the caller
    /// did not make, for whoever counts them. None on a link that never does.
    fn take_asked_again(&mut self) -> usize {
        0
    }
    /// A request to one module on CAN: sent to `tx`, answered from `rx` (11-bit: usually tx + 8; 29-bit 18DAxxF1: from
    /// 18DAF1xx).
    fn request_to(&mut self, tx: u32, rx: u32, data: &[u8]) -> Result<Vec<Answer>, ObdError>;
    /// A module sweep's probe (ICA-103): tester present (`3E`, nothing else) sent to `tx`, listening to every ID a module
    /// could answer from rather than only `rx` (11-bit: 700-7FF; 29-bit: 18DAF1xx), since a module does not always answer
    /// at its request ID + 8. Returns every message heard in the answer's time, each with its sender (one longer than a frame
    /// may be only its first frame's bytes: a probe's answer is one frame, so no flow control goes out for the rest); which
    /// of them answer the probe is `uds::answers_probe`'s to say, and which show their sender to be some module's answer ID
    /// `uds::is_response`'s. It hears at least what `request_to(tx, rx)` would. A link that cannot listen that wide listens
    /// to `rx` alone (this default: a J2534 device's ISO 15765 channel takes in only the IDs it has a filter for).
    fn probe(&mut self, tx: u32, rx: u32, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        crate::uds::check_probe(data)?;
        self.request_to(tx, rx, data)
    }
    /// A read of a Subaru's own values over the K-line (`ssm`, ICA-284), and its answer's data. Only an ELM327 or STN adapter
    /// can: every other link refuses it, sending nothing.
    fn ssm_kline(&mut self, _data: &[u8]) -> Result<Vec<u8>, ObdError> {
        Err(ObdError::Adapter(
            "this adapter cannot read a Subaru over the K-line".into(),
        ))
    }
    /// Sets the adapter back after `ssm_kline` (any other request does it too).
    fn leave_ssm_line(&mut self) -> Result<(), ObdError> {
        Ok(())
    }
    /// The vehicle's signalling.
    fn protocol(&self) -> Protocol;
    /// What carries the link: the adapter's or device's name and firmware.
    fn adapter(&self) -> String;
    /// The voltage at the OBD port (the vehicle's battery) measured now, when the adapter can.
    fn voltage(&mut self) -> Option<f64>;
    /// Whether this link, as it was opened, is a cable all the way (docs/DESIGN.md, rule 5): asked of the port or
    /// interface it opened, never of what the adapter's path leads to now, so a udev symlink moved after connecting
    /// does not change the answer (ICA-206). Not unless the link can tell.
    fn wired(&self) -> bool {
        false
    }
    /// What this link reaches in place of a vehicle, when it reaches none (the simulated vehicle, a capture played
    /// back): asked of the link itself, as `wired` is, so nothing about it depends on what it happens to answer.
    /// Whatever is kept about a vehicle is not kept for one (`j1979::vin`, a drive recording's header).
    fn stand_in(&self) -> Option<StandIn> {
        None
    }
    /// Sets the extended address byte for the `request_to` calls that follow (a module behind a gateway), or None for
    /// normal addressing. A link that cannot address modules that way refuses Some.
    fn set_ext(&mut self, ext: Option<u8>) -> Result<(), ObdError> {
        match ext {
            None => Ok(()),
            Some(_) => Err(ObdError::Adapter(
                "this link cannot reach modules behind a gateway (extended addressing)".into(),
            )),
        }
    }
    /// Which modules this link can reach (`vehicles::ModuleAddr::unreachable` says why one is not).
    fn reach(&self) -> Reach {
        Reach::of(self.protocol())
    }
    /// Moves the `request_to` calls that follow to another bus (`uds::at_module` does, and moves them back). Broadcasts
    /// always go on the main bus. A link that cannot switch refuses any bus but the main one.
    fn set_bus(&mut self, bus: Bus) -> Result<(), ObdError> {
        match bus {
            Bus::Main => Ok(()),
            Bus::MsCan => Err(ObdError::Adapter(
                "this link cannot switch to Ford's medium-speed CAN".into(),
            )),
            Bus::Can29 => Err(ObdError::Adapter(
                "this link cannot switch to 29-bit CAN on an 11-bit vehicle".into(),
            )),
        }
    }
    /// The notes on modules left out of broadcasts' answers since the last call (a message that did not add up), each once
    /// a connection: whoever shows a broadcast's answers shows these too, so a module is never lost silently.
    fn take_dropped(&mut self) -> Vec<String> {
        Vec::new()
    }
    /// The requests sent onto the bus since the last call (ICA-80's comparison with a listening device; ICA-241 for a CAN
    /// link): (when, request ID, bytes), oldest first. None where the link keeps none.
    fn take_sent(&mut self) -> Vec<(std::time::Instant, u32, Vec<u8>)> {
        Vec::new()
    }
    /// What each request to one module brought back since the last call, for the vehicle's record (ICA-70); none where the
    /// link does not keep them.
    fn take_outcomes(&mut self) -> Vec<crate::record::Outcome> {
        Vec::new()
    }
    /// Learns from the vehicle's record (ICA-71): reads it refused for good are not asked again. Links that cannot ignore it.
    fn remember(&mut self, _record: &crate::record::Record) {}
    /// Forgets what the module at `tx` (behind a gateway, `ext`) refused for good (`remember`): those reads are sent
    /// again, once the gates have let them through as always (ICA-229: a module reflashed or replaced).
    fn forget(&mut self, _tx: u32, _ext: Option<u8>) {}
    /// How many requests this link has answered from what it remembers (`remember`) instead of sending them: the
    /// refusal the vehicle gave before comes back and nothing goes onto the bus. Whoever keeps what went out (a
    /// session's recording) leaves those out. None on a link that sends everything it is asked.
    fn spared(&self) -> usize {
        0
    }
    /// The make named for a bench ECU on this connection (ICA-222: `benchmake::bind` keeps it only when the VIN was blank
    /// then); it goes with the connection. None on a link that keeps none.
    fn bench_make(&self) -> Option<String> {
        None
    }
    /// Keeps (or forgets, None) the bench make for this connection; false when this link cannot keep one (then a bench
    /// ECU's writes stay refused: `benchmake::bind` says so).
    fn keep_bench_make(&mut self, _make: Option<String>) -> bool {
        false
    }
    /// Whether the vehicle is on OBD over UDS (SAE J1979-2, ICA-188): it answered `22 F400` where it gave nothing to
    /// `01 00` when the link connected, so its OBD-II reads go through `j1979_2`. Only the ELM327 link finds out; every
    /// other link reads OBD-II's own services.
    fn obd_on_uds(&self) -> bool {
        false
    }
    /// The logical address a broadcast goes to, on a vehicle reached over DoIP (ISO 13400-2, ICA-191: `doip::DoipLink`).
    /// Such a vehicle is asked in UDS only, one module at a time, each named by a 16-bit logical address rather than a
    /// CAN ID: `j1979::vins` reads the VIN with `22 F190` there, and `obd info`, `codes` and `module` ask that module.
    /// None on every other link.
    fn doip_target(&self) -> Option<u16> {
        None
    }
}

/// A boxed link is a link (the command line picks the kind of link when it connects: an adapter or a CAN interface).
impl<L: Link + ?Sized> Link for Box<L> {
    fn request(&mut self, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        (**self).request(data)
    }
    fn request_counted(&mut self, data: &[u8], frames: usize) -> Result<Vec<Answer>, ObdError> {
        (**self).request_counted(data, frames)
    }
    fn take_asked_again(&mut self) -> usize {
        (**self).take_asked_again()
    }
    fn request_to(&mut self, tx: u32, rx: u32, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        (**self).request_to(tx, rx, data)
    }
    fn ssm_kline(&mut self, data: &[u8]) -> Result<Vec<u8>, ObdError> {
        (**self).ssm_kline(data)
    }
    fn leave_ssm_line(&mut self) -> Result<(), ObdError> {
        (**self).leave_ssm_line()
    }
    fn probe(&mut self, tx: u32, rx: u32, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        (**self).probe(tx, rx, data)
    }
    fn protocol(&self) -> Protocol {
        (**self).protocol()
    }
    fn adapter(&self) -> String {
        (**self).adapter()
    }
    fn voltage(&mut self) -> Option<f64> {
        (**self).voltage()
    }
    fn wired(&self) -> bool {
        (**self).wired()
    }
    fn stand_in(&self) -> Option<StandIn> {
        (**self).stand_in()
    }
    fn set_ext(&mut self, ext: Option<u8>) -> Result<(), ObdError> {
        (**self).set_ext(ext)
    }
    fn reach(&self) -> Reach {
        (**self).reach()
    }
    fn set_bus(&mut self, bus: Bus) -> Result<(), ObdError> {
        (**self).set_bus(bus)
    }
    fn take_dropped(&mut self) -> Vec<String> {
        (**self).take_dropped()
    }
    fn take_sent(&mut self) -> Vec<(std::time::Instant, u32, Vec<u8>)> {
        (**self).take_sent()
    }
    fn take_outcomes(&mut self) -> Vec<crate::record::Outcome> {
        (**self).take_outcomes()
    }
    fn remember(&mut self, record: &crate::record::Record) {
        (**self).remember(record)
    }
    fn forget(&mut self, tx: u32, ext: Option<u8>) {
        (**self).forget(tx, ext)
    }
    fn spared(&self) -> usize {
        (**self).spared()
    }
    fn bench_make(&self) -> Option<String> {
        (**self).bench_make()
    }
    fn keep_bench_make(&mut self, make: Option<String>) -> bool {
        (**self).keep_bench_make(make)
    }
    fn obd_on_uds(&self) -> bool {
        (**self).obd_on_uds()
    }
    fn doip_target(&self) -> Option<u16> {
        (**self).doip_target()
    }
}

impl Link for Elm {
    fn request(&mut self, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        Elm::request(self, data)
    }
    fn request_counted(&mut self, data: &[u8], frames: usize) -> Result<Vec<Answer>, ObdError> {
        Elm::request_counted(self, data, frames)
    }
    fn take_asked_again(&mut self) -> usize {
        Elm::take_asked_again(self)
    }
    fn request_to(&mut self, tx: u32, rx: u32, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        Elm::request_to(self, tx, rx, data)
    }
    fn ssm_kline(&mut self, data: &[u8]) -> Result<Vec<u8>, ObdError> {
        Elm::ssm_kline(self, data)
    }
    fn leave_ssm_line(&mut self) -> Result<(), ObdError> {
        Elm::leave_ssm_line(self)
    }
    fn probe(&mut self, tx: u32, rx: u32, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        Elm::probe(self, tx, rx, data)
    }
    fn protocol(&self) -> Protocol {
        self.protocol
    }
    fn adapter(&self) -> String {
        format!(
            "{}{}",
            self.id,
            self.stn
                .as_ref()
                .map(|s| format!(" ({s})"))
                .unwrap_or_default()
        )
    }
    fn set_ext(&mut self, ext: Option<u8>) -> Result<(), ObdError> {
        Elm::set_ext(self, ext);
        Ok(())
    }
    fn voltage(&mut self) -> Option<f64> {
        Elm::measure_voltage(self)
    }
    fn wired(&self) -> bool {
        Elm::wired(self)
    }
    fn stand_in(&self) -> Option<StandIn> {
        Elm::stand_in(self)
    }
    fn reach(&self) -> Reach {
        Elm::reach(self)
    }
    fn set_bus(&mut self, bus: Bus) -> Result<(), ObdError> {
        Elm::set_bus(self, bus)
    }
    fn take_dropped(&mut self) -> Vec<String> {
        Elm::take_dropped(self)
    }
    fn take_sent(&mut self) -> Vec<(std::time::Instant, u32, Vec<u8>)> {
        Elm::take_sent(self)
    }
    fn take_outcomes(&mut self) -> Vec<crate::record::Outcome> {
        Elm::take_outcomes(self)
    }
    fn remember(&mut self, record: &crate::record::Record) {
        Elm::remember(self, record)
    }
    fn forget(&mut self, tx: u32, ext: Option<u8>) {
        Elm::forget(self, tx, ext)
    }
    fn spared(&self) -> usize {
        self.spared
    }
    fn bench_make(&self) -> Option<String> {
        Elm::bench_make(self)
    }
    fn keep_bench_make(&mut self, make: Option<String>) -> bool {
        Elm::keep_bench_make(self, make);
        true
    }
    fn obd_on_uds(&self) -> bool {
        self.obd_on_uds
    }
}
