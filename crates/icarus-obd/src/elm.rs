//! The ELM327 command language, which almost every OBD adapter speaks (the OBDLink MX+ speaks it on its STN chip, plus STN
//! extras). Text commands end with a carriage return; the adapter answers in hex lines and ends with a `>` prompt.
//!
//! Icarus switches headers on (`ATH1`) so every answer says which module sent it (several answer an OBD request: engine,
//! transmission...), and puts multi-frame CAN messages (ISO 15765-2, "ISO-TP") back together itself.

use crate::link::Bus;
use crate::port::Port;
use icarus_core::moddata::capture::answer_ext;
use std::fmt;
use std::io;
use std::time::{Duration, Instant};

/// Serial speeds an ELM327 or STN adapter is found at, most likely first: OBDLink's USB cables (EX, SX) at 115200, the
/// ELM327's own 38400, then the faster and slower ones some clones use, and last the ones only a bus watch asks for
/// (`WATCH_SPEEDS`), where an adapter stays when the watch did not get to put it back (the program killed, a panic).
pub const SERIAL_SPEEDS: [u32; 7] = [
    115_200, 38_400, 500_000, 230_400, 9_600, 1_000_000, 2_000_000,
];

/// Whether `baud` is a speed a bus watch may have left an adapter at (`WATCH_SPEEDS`).
fn watch_speed(baud: u32) -> bool {
    WATCH_SPEEDS.stn.contains(&baud) || WATCH_SPEEDS.elm.contains(&baud)
}

/// How the adapter is reset when it is set up: `ATZ`, as if its power went off and on, or `ATWS`, the warm start that
/// keeps a speed `AT BRD` or `STBR` set (the ELM327 datasheet: AT Z loses it, AT WS keeps it, and is "preferred" when
/// the speed was changed).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reset {
    Full,
    Warm,
}

/// Opens the adapter `target` names and speaks to it (`Elm::connect`). A serial adapter that does not answer, or answers
/// nonsense, at its speed is tried at the other usual ones (`SERIAL_SPEEDS`): only the adapter is spoken to, never the
/// vehicle. The note says which speed answered when it was not the one given (an OBDLink EX at 115200 behind a `/dev/ttyUSB0`
/// that meant 38400).
pub fn connect_target(target: &crate::port::Target) -> Result<(Elm, Option<String>), String> {
    connect_target_as(target, Search::ObdIi)
}

/// `connect_target`, searching as `search` says (ICA-188: `Search::AlsoUds` for the commands that read a vehicle on
/// OBD over UDS).
pub fn connect_target_as(
    target: &crate::port::Target,
    search: Search,
) -> Result<(Elm, Option<String>), String> {
    use crate::port::Target;
    match target {
        Target::Serial { path, baud } => connect_serial(path, *baud, search, &mut |b| {
            Target::Serial {
                path: path.clone(),
                baud: b,
            }
            .open()
        }),
        // a capture says which CAN it is, and holds no first request to find it with: set up as for listening, so
        // nothing of the recording is used up by connecting
        Target::Replay(file) => {
            let car = crate::replay::ReplayCar::open(file)?;
            let (protocol, about) = (car.protocol_number(), car.about().to_string());
            Elm::listen(Box::new(car), protocol)
                .map(|e| (e, Some(about)))
                .map_err(|e| e.to_string())
        }
        t => {
            let connected = t.open().map_err(|e| e.to_string()).and_then(|port| {
                Elm::connect_hinted_with(
                    port,
                    Reset::Full,
                    search,
                    &crate::record::last_used_hint(),
                )
                .map_err(|e| e.to_string())
            });
            match (connected, t) {
                (Ok(elm), _) => Ok((elm, None)),
                // a paired adapter its maker locked to its own app is said to be one (`devices::maker_locked`), by the
                // paired list read once in this program (not again at every failed try)
                (Err(e), Target::Bluetooth { addr, .. }) => {
                    static PAIRED: std::sync::OnceLock<Vec<(String, String)>> =
                        std::sync::OnceLock::new();
                    let paired = PAIRED
                        .get_or_init(|| crate::devices::paired_in(&crate::systree::ThisSystem));
                    Err(crate::devices::with_locked_note(paired, *addr, e))
                }
                (Err(e), _) => Err(e),
            }
        }
    }
}

/// What an ELM327 or STN adapter says about itself (ICA-216, `icarus doctor --adapter`): its ID (`ATI`, from the reset),
/// an STN chip's (`STI`) and its device line (`STDI`, e.g. "OBDLink MX+ r2.3"), the serial speed it answered at, and the
/// voltage at the OBD port.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AdapterInfo {
    pub id: String,
    pub stn: Option<String>,
    pub device: Option<String>,
    /// This computer's side of the serial line when it answered (None over Bluetooth, Wi-Fi or the simulated adapter).
    pub speed: Option<u32>,
    pub voltage: Option<f64>,
    /// How the speed was found, when it was not the one given.
    pub note: Option<String>,
}

/// Asks the adapter `target` names who it is, and nothing else (`AdapterInfo`): a reset (`ATZ`, which gives its ID), echo
/// and line feeds off, the STN's `STI` and `STDI`, and `ATRV`. No protocol is set and nothing goes onto the vehicle's bus;
/// a serial adapter that does not answer at its speed is looked for at the others as `connect_target` does. Only an
/// ELM327 or STN adapter: a CAN interface, an SLCAN adapter or a J2534 cable has none of these.
pub fn identify_target(target: &crate::port::Target) -> Result<AdapterInfo, String> {
    let (elm, note) = adapter_only(target)?;
    Ok(identify_elm(elm, note))
}

/// The adapter `target` names, set up to speak to it alone (`Elm::setup` with no protocol command: a reset, echo, line
/// feeds, spaces and headers, `STI`, `ATRV`), a serial one looked for at the usual speeds. Nothing goes onto the
/// vehicle's bus. Only an ELM327 or STN adapter (or a stand-in for one): a CAN interface, an SLCAN adapter or a J2534
/// cable is refused, with why.
fn adapter_only(target: &crate::port::Target) -> Result<(Elm, Option<String>), String> {
    use crate::port::Target;
    let how = |p: Box<dyn Port>, reset: Reset| Elm::setup(p, "", reset);
    match target {
        Target::Serial { path, baud } => connect_serial_with(
            path,
            *baud,
            &mut |b| {
                Target::Serial {
                    path: path.clone(),
                    baud: b,
                }
                .open()
            },
            &how,
        ),
        Target::Sim { .. }
        | Target::Bluetooth { .. }
        | Target::Ble { .. }
        | Target::Tcp(_)
        | Target::Replay(_)
        | Target::SimReplay(_)
        | Target::SimBench(_) => Ok((adapter_on(target.open().map_err(|e| e.to_string())?)?, None)),
        _ => Err(NOT_ELM.into()),
    }
}

/// Opens the adapter `target` names for a bench check (ICA-193, `Elm::bench`): a serial adapter looked for at the
/// usual speeds as `connect_target` does, or the simulated adapter (`sim`, `sim:bench`). Every other kind is refused
/// with nothing opened: the bench check speaks to an ELM327 or STN adapter on a cable (`bench::target` says which).
pub fn bench_target(target: &crate::port::Target) -> Result<(Elm, Option<String>), String> {
    use crate::port::Target;
    match target {
        Target::Serial { path, baud } => bench_serial(path, *baud, &mut |b| {
            Target::Serial {
                path: path.clone(),
                baud: b,
            }
            .open()
        }),
        Target::Sim { .. } | Target::SimBench(_) => {
            let port = target.open().map_err(|e| e.to_string())?;
            Elm::bench(port)
                .map(|e| (e, None))
                .map_err(|e| e.to_string())
        }
        _ => Err(
            "the bench check speaks to an ELM327 or STN adapter on a USB cable (or the simulated one) only".into(),
        ),
    }
}

/// `bench_target` on a serial port: its speed found as `connect_serial_with` finds it, with the adapter only set up
/// (no protocol command, so nothing a speed's try could take for a wrong speed), then the protocol tried and checked
/// once at the speed that answered (`Elm::bench_protocol`): a refusal there ends it, with no other speed tried and the
/// adapter not reset again.
pub(crate) fn bench_serial(
    path: &str,
    baud: u32,
    open: &mut dyn FnMut(u32) -> io::Result<Box<dyn Port>>,
) -> Result<(Elm, Option<String>), String> {
    let (elm, note) = connect_serial_with(path, baud, open, &|p, reset| Elm::setup(p, "", reset))?;
    let elm = elm.bench_protocol().map_err(|e| format!("{path}: {e}"))?;
    Ok((elm, note))
}

/// `adapter_only` on a port opened already (Bluetooth, Wi-Fi, the simulated adapter).
pub(crate) fn adapter_on(port: Box<dyn Port>) -> Result<Elm, String> {
    Elm::setup(port, "", Reset::Full).map_err(|e| e.to_string())
}

/// `identify_target` on a port opened already.
#[cfg(test)]
pub(crate) fn identify_port(port: Box<dyn Port>) -> Result<AdapterInfo, String> {
    Ok(identify_elm(adapter_on(port)?, None))
}

/// Why a CAN interface, an SLCAN adapter, a J2534 cable or a DoIP vehicle is not asked as an ELM327 adapter.
const NOT_ELM: &str =
    "not an ELM327 or STN adapter (a CAN interface, an SLCAN adapter, a J2534 cable or DoIP): it has \
     no AT commands";

/// The command that sets an ELM327's stored protocol back to automatic (ICA-236). The ELM327 data sheet (ELM327DSI, for
/// v2.0; "SP 00 [erase the Stored Protocol]" and "SP h"): "SP h" sets the protocol "and also save[s] it as the new
/// default", whatever the AT M0/M1 setting; "Beginning with v1.3 of the ELM327, a write to EEPROM will no longer be
/// performed for an SP 0 (or an SP A0, or SP 0A) command, but the command will still reset the protocol to 0 for you. If
/// you really want to change what is stored in the internal EEPROM, you must now use the new AT SP 00 command." It also
/// says SP 00 "should not normally be used when connecting to a vehicle": it is an adapter setting, sent only when I ask
/// for it (`icarus doctor --adapter A --reset-protocol`), never at a connect. The OBDLink Family Reference and
/// Programming Manual (FRPM, for the STN chips) says the same of an OBDLink: "If a protocol has already been saved to
/// NVM, 'ATSP00' can be used to clear the NVM saved value and reset the protocol to Automatic." Not yet seen on a real
/// OBDLink.
pub const ERASE_STORED_PROTOCOL: &str = "ATSP00";

/// The memory function's commands, `ATM0` (memory off) and `ATM1` (on): Icarus never sends either (ICA-238). With the
/// memory function on, the ELM327 data sheet (ELM327DSI, "M0 and M1" and "TP h") says each valid protocol found, and a
/// protocol tried with `ATTP` that proves valid, is stored as the adapter's new default. Turning memory off first would
/// stop that, but only if `ATM0` is not itself kept. The ELM327 data sheet makes the setting volatile: its default "is
/// determined by the voltage level at pin 5 during power up (or system reset)", and "Memory can always be enabled or
/// disabled with the AT M1 and AT M0 commands". The OBDLink FRPM gives "ATM 1|0 Memory on*/off" (on by default) and
/// "By default, memory is on, and OBDLink records the last detected protocol in non-volatile memory", and does not say
/// whether `ATM0` is kept: its list of what is saved in non-volatile memory (STRSTNVM) does not name it, but nothing
/// says it is not. An OBDLink is what I use, so an `ATM0` that might stay in its memory for every other program is not
/// sent. A tried protocol may therefore still be stored; `ERASE_STORED_PROTOCOL` sets it back when I ask.
pub const MEMORY_COMMANDS: [&str; 2] = ["ATM0", "ATM1"];

/// What an ELM327 or STN adapter answered to `ERASE_STORED_PROTOCOL` (ICA-236).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProtocolReset {
    /// Its ID (from the reset) and an STN chip's (`STI`).
    pub id: String,
    pub stn: Option<String>,
    /// The answer's lines as the adapter gave them ("OK"; "?" from one that does not know the command).
    pub answer: Vec<String>,
    /// What stands where an adapter and a vehicle would be, when it is no real adapter (the simulated one).
    pub stand_in: Option<crate::link::StandIn>,
    /// How a serial adapter's speed was found, when it was not the one given.
    pub note: Option<String>,
}

impl ProtocolReset {
    /// Whether the adapter took it (answered OK).
    pub fn taken(&self) -> bool {
        self.answer.iter().any(|l| l == "OK")
    }
}

/// Why `target` is never sent `ERASE_STORED_PROTOCOL`, if it is not: anything but an ELM327 or STN adapter or the
/// simulated one. A capture played back has no adapter behind it; the others have no AT commands.
pub fn protocol_reset_refused(target: &crate::port::Target) -> Option<&'static str> {
    use crate::port::Target;
    match target {
        Target::Serial { .. }
        | Target::Bluetooth { .. }
        | Target::Ble { .. }
        | Target::Tcp(_)
        | Target::Sim { .. }
        | Target::SimReplay(_)
        | Target::SimBench(_) => None,
        Target::Replay(_) => Some("a capture played back: there is no adapter behind it to set"),
        Target::Can(_) | Target::Slcan { .. } | Target::J2534(_) | Target::Doip(_) => Some(NOT_ELM),
    }
}

/// Sets the stored protocol of the ELM327 or STN adapter `target` names back to automatic (`ERASE_STORED_PROTOCOL`) and
/// says what it answered. Only the adapter is spoken to: its setup (`adapter_only`, no protocol command) and the one
/// command; nothing goes to the vehicle, and none needs to be connected. Refused, with nothing opened, for what
/// `protocol_reset_refused` names.
pub fn reset_stored_protocol(target: &crate::port::Target) -> Result<ProtocolReset, String> {
    if let Some(why) = protocol_reset_refused(target) {
        return Err(why.into());
    }
    let (elm, note) = adapter_only(target)?;
    erase_stored_protocol(elm, note)
}

/// `reset_stored_protocol` on an adapter set up already (`adapter_only`).
fn erase_stored_protocol(mut elm: Elm, note: Option<String>) -> Result<ProtocolReset, String> {
    let answer = elm
        .command(ERASE_STORED_PROTOCOL, Duration::from_secs(2))
        .map_err(|e| e.to_string())?;
    Ok(ProtocolReset {
        id: elm.id.clone(),
        stn: elm.stn.clone(),
        answer,
        stand_in: elm.stand_in(),
        note,
    })
}

/// `identify_target`'s answers from an adapter set up already.
fn identify_elm(mut elm: Elm, note: Option<String>) -> AdapterInfo {
    let device = if elm.stn.is_some() {
        elm.command("STDI", Duration::from_secs(2))
            .ok()
            .and_then(|r| {
                r.into_iter()
                    .find(|l| !l.is_empty() && l != "?" && l != "OK")
            })
    } else {
        None
    };
    AdapterInfo {
        id: elm.id.clone(),
        stn: elm.stn.clone(),
        device,
        speed: elm.port.speed(),
        voltage: elm.voltage,
        note,
    }
}

/// Opens the adapter `target` names to listen only (ICA-80): `Elm::listen` on `protocol`, with `connect_target`'s search for
/// a serial adapter's speed (which speaks only to the adapter). Nothing goes onto the bus.
pub fn listen_target(
    target: &crate::port::Target,
    protocol: u8,
) -> Result<(Elm, Option<String>), String> {
    use crate::port::Target;
    let how = |p: Box<dyn Port>, reset: Reset| Elm::listen_with(p, protocol, reset);
    match target {
        Target::Serial { path, baud } => connect_serial_with(
            path,
            *baud,
            &mut |b| {
                Target::Serial {
                    path: path.clone(),
                    baud: b,
                }
                .open()
            },
            &how,
        ),
        Target::Can(_) | Target::Slcan { .. } => {
            Err("a CAN interface or an SLCAN adapter is watched with icarus bus watch, which is listen-only already".into())
        }
        t => {
            let port = t.open().map_err(|e| e.to_string())?;
            how(port, Reset::Full)
                .map(|e| (e, None))
                .map_err(|e| e.to_string())
        }
    }
}

/// Opens the ELM327 or STN adapter `target` names, set up on `protocol` (its number, `Protocol::number`) with nothing sent
/// onto the bus, as `listen_target` sets one up (ICA-237): for a vehicle that answers nothing even to a new connection's
/// first request, so a parked program holds the adapter for its looks at the battery and engine speed rather than open it
/// again every few seconds. Only an adapter on a serial port, Bluetooth, TCP or the simulated vehicle.
pub fn open_quiet(target: &crate::port::Target, protocol: u8) -> Result<Elm, String> {
    use crate::port::Target;
    match target {
        Target::Serial { .. }
        | Target::Bluetooth { .. }
        | Target::Ble { .. }
        | Target::Tcp(_)
        | Target::Sim { .. } => listen_target(target, protocol).map(|(e, _)| e),
        _ => Err("only an ELM327 or STN adapter is opened with the vehicle not answering".into()),
    }
}

/// `connect_target` for a serial port, opened at a speed by `open` (a missing port or no permission is said at once).
fn connect_serial(
    path: &str,
    first: u32,
    search: Search,
    open: &mut dyn FnMut(u32) -> io::Result<Box<dyn Port>>,
) -> Result<(Elm, Option<String>), String> {
    connect_serial_with(path, first, open, &|p, reset| {
        Elm::connect_hinted_with(p, reset, search, &crate::record::last_used_hint())
    })
}

/// `connect_serial` with the adapter set up by `how` (`Elm::connect_with`, or `Elm::listen_with` for a listener).
///
/// At a speed a bus watch asks for (`watch_speed`), other than the one given, the adapter may be one a watch left there:
/// it is set up with a warm start (`Reset::Warm`; an `ATZ` would send it back to its power-on speed before it answered,
/// and nothing would be found). At one only a watch asks for (1 and 2 Mbaud) it is then put back by its handshake
/// (`Elm::switch_speed`) at the speed given, or 115200 when that is a watch speed too, so the next program finds it
/// where it looks first; one at 500000, a speed some adapters are set to, is left there.
fn connect_serial_with(
    path: &str,
    first: u32,
    open: &mut dyn FnMut(u32) -> io::Result<Box<dyn Port>>,
    how: &dyn Fn(Box<dyn Port>, Reset) -> Result<Elm, ObdError>,
) -> Result<(Elm, Option<String>), String> {
    // a serial port whose USB device is a cable Icarus has no ELM327 language for (the OpenPort 1.3, an OpenPort 2.0
    // named as a plain port) is not opened as an adapter: the speed search's ATZ at each speed would go onto its K-line.
    // Tests give no real computer to read: `devices::driverless_port_in` is tested on a made-up one
    if !crate::test_home_active() {
        crate::devices::driverless_port_in(
            &crate::systree::ThisSystem,
            std::path::Path::new("/sys/bus/usb/devices"),
            path,
        )?;
    }
    let mut tried: Vec<u32> = vec![];
    let mut first_err: Option<ObdError> = None;
    for baud in std::iter::once(first).chain(SERIAL_SPEEDS.into_iter().filter(|b| *b != first)) {
        let port = open(baud).map_err(|e| format!("{path}: {e}"))?;
        let warm = baud != first && watch_speed(baud);
        // 500000 is a speed some adapters are set to as well: one found there is warm-started and left there
        let left = warm && !SERIAL_SPEEDS[..5].contains(&baud);
        match how(port, if warm { Reset::Warm } else { Reset::Full }) {
            Ok(mut elm) => {
                let note = if left {
                    let back = if watch_speed(first) { 115_200 } else { first };
                    Some(match elm.switch_speed(back) {
                        Ok(true) => format!(
                            "{path} answered at {baud} baud, where a bus watch left it, and is put back at {back}"
                        ),
                        Ok(false) => format!(
                            "{path} answered at {baud} baud, where a bus watch left it, and did not go back to {back}: \
                             it stays at {baud} until it is unplugged from the OBD port"
                        ),
                        Err(e) => return Err(format!("{path}: {e}")),
                    })
                } else {
                    (baud != first).then(|| {
                        format!(
                            "{path} answered at {baud} baud, not {first} ({path}@{baud} names it)"
                        )
                    })
                };
                return Ok((elm, note));
            }
            Err(e @ (ObdError::Timeout(_) | ObdError::Adapter(_))) => {
                tried.push(baud);
                first_err.get_or_insert(e);
            }
            Err(e) => return Err(e.to_string()),
        }
    }
    let speeds: Vec<String> = tried.iter().map(|b| b.to_string()).collect();
    Err(format!(
        "{}; {path} was tried at {} baud. An OBDLink EX or SX takes its power from the vehicle: it answers only when plugged \
         into the OBD port. If it is plugged in, unplug it from the OBD port for a few seconds and plug it back in (that \
         resets it, whatever speed a program left it at), then try again",
        first_err.map(|e| e.to_string()).unwrap_or_default(),
        speeds.join(", ")
    ))
}

#[derive(Debug)]
pub enum ObdError {
    Io(io::Error),
    /// No `>` prompt in time: the adapter is busy, asleep or not an ELM327.
    Timeout(String),
    /// The adapter said something went wrong (`?`, `CAN ERROR`, `BUFFER FULL`...).
    Adapter(String),
    /// The adapter could not reach any module (ignition off, or no OBD-II on this vehicle).
    NoConnection(String),
    /// Nothing answered this request (often: a value this vehicle does not offer).
    NoData,
    /// An answer that could not be read.
    Garbled(String),
    /// A request that would change the vehicle, refused because its Read-Only switch is on (`lock`).
    ReadOnly(String),
}

impl ObdError {
    /// Whether this is no answer rather than a failure: NO DATA, UNABLE TO CONNECT, or a CAN error (with the key off
    /// nothing on the bus acknowledges a request, and some adapters say CAN ERROR for it). A sleeping vehicle answers
    /// so; a dead link (`Io`) or an answer that does not add up is a failure (ICA-180).
    pub fn is_silence(&self) -> bool {
        match self {
            ObdError::NoData | ObdError::NoConnection(_) => true,
            ObdError::Adapter(m) => m.to_uppercase().contains("CAN ERROR"),
            _ => false,
        }
    }
}

impl fmt::Display for ObdError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            ObdError::Io(e) => write!(f, "adapter link: {e}"),
            ObdError::Timeout(c) => write!(
                f,
                "no answer to {c} in time (is the adapter on and an ELM327?)"
            ),
            ObdError::Adapter(m) => write!(f, "the adapter said: {m}"),
            ObdError::NoConnection(m) => write!(
                f,
                "{m}: is the ignition on (engine off is fine) and the adapter fully in the port?"
            ),
            ObdError::NoData => f.write_str("no module answered (the vehicle may not offer this)"),
            ObdError::Garbled(l) => write!(f, "could not read the answer {l:?}"),
            ObdError::ReadOnly(why) => write!(f, "{why}"),
        }
    }
}

impl std::error::Error for ObdError {}

impl From<io::Error> for ObdError {
    fn from(e: io::Error) -> Self {
        ObdError::Io(e)
    }
}

/// What is known of a vehicle's protocol before the adapter connects to it (ICA-171), from its record in the garage
/// folder (`record::Record::hint`) or its profile. Nothing here is guessed: with none, a connection is the automatic search
/// alone, as before.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProtocolHint {
    /// The protocol number that last answered on this vehicle (`ATDPN`'s): tried first, with `ATTP`.
    pub last: Option<u8>,
    /// The older protocols (1 to 5: J1850, ISO 9141-2, KWP2000 on the K-line) that may be tried one by one when the
    /// automatic search finds nothing. Empty for a vehicle known to be on CAN, and for one nothing is known of.
    pub allowed: Vec<u8>,
}

impl ProtocolHint {
    /// The vehicle's record says protocol `n` last answered: it is tried first. A vehicle on CAN (6 to 9) is never tried
    /// on another CAN rate or width (`ATSP8`, `ATSP9` at 250 kbit/s on a 500 kbit/s bus is the wrong-rate transmission
    /// ICA-107 guards against) and is sent no K-line or J1850 protocol by Icarus's own tries (pin 7 of a CAN vehicle may
    /// be a switched line). The automatic search (`ATSP0`) that follows a failed remembered protocol is the adapter's
    /// own and may initialize those lines itself. An older one (1 to 5) may be tried on the other older protocols if the search misses it.
    pub fn remembered(n: u8) -> ProtocolHint {
        let allowed = if (1..=5).contains(&n) {
            ProtocolHint::pre_can().allowed
        } else {
            Vec::new()
        };
        ProtocolHint {
            last: (1..=9).contains(&n).then_some(n),
            allowed,
        }
    }

    /// The record or profile says the vehicle is older than CAN, and not which protocol: after the automatic search, the
    /// K-line and J1850 protocols are tried one by one (fast KWP2000, 5-baud KWP2000, ISO 9141-2, J1850 VPW, J1850 PWM).
    pub fn pre_can() -> ProtocolHint {
        ProtocolHint {
            last: None,
            allowed: vec![5, 4, 3, 2, 1],
        }
    }
}

/// How long to wait for the answer to `01 00` on protocol `n`: a K-line protocol (3 to 5) wakes the module first (a
/// 5-baud address at 5 bit/s takes about two seconds, then the keywords), so it is given 20 seconds; the others 15.
fn kline_wait(n: u8) -> Duration {
    Duration::from_secs(if (3..=5).contains(&n) { 20 } else { 15 })
}

/// The OBD-II signalling the vehicle uses, as the adapter numbers them (`ATDPN`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    J1850Pwm,
    J1850Vpw,
    Iso9141,
    Kwp5Baud,
    KwpFast,
    Can11At500,
    Can29At500,
    Can11At250,
    Can29At250,
    J1939,
    /// Diagnostics over Ethernet (ISO 13400-2, `doip`): no CAN reached by Icarus itself; the vehicle's gateway carries
    /// each request to its module.
    DoIp,
    Other(u8),
}

impl Protocol {
    pub fn from_number(n: u8) -> Protocol {
        match n {
            1 => Protocol::J1850Pwm,
            2 => Protocol::J1850Vpw,
            3 => Protocol::Iso9141,
            4 => Protocol::Kwp5Baud,
            5 => Protocol::KwpFast,
            6 => Protocol::Can11At500,
            7 => Protocol::Can29At500,
            8 => Protocol::Can11At250,
            9 => Protocol::Can29At250,
            10 => Protocol::J1939,
            n => Protocol::Other(n),
        }
    }

    /// The adapter's number for it (`from_number`'s inverse).
    pub fn number(self) -> u8 {
        match self {
            Protocol::J1850Pwm => 1,
            Protocol::J1850Vpw => 2,
            Protocol::Iso9141 => 3,
            Protocol::Kwp5Baud => 4,
            Protocol::KwpFast => 5,
            Protocol::Can11At500 => 6,
            Protocol::Can29At500 => 7,
            Protocol::Can11At250 => 8,
            Protocol::Can29At250 => 9,
            Protocol::J1939 => 10,
            // DoIP has no ELM327 number: 0, the adapter's "automatic", is the nearest to none (no ELM327 is ever set
            // to it, since a DoIP link is never an ELM327)
            Protocol::DoIp => 0,
            Protocol::Other(n) => n,
        }
    }

    pub fn is_can(self) -> bool {
        matches!(
            self,
            Protocol::Can11At500
                | Protocol::Can29At500
                | Protocol::Can11At250
                | Protocol::Can29At250
                | Protocol::J1939
        )
    }

    /// Hex characters of the header in front of each answer line.
    fn header_chars(self) -> usize {
        match self {
            Protocol::Can11At500 | Protocol::Can11At250 => 3,
            Protocol::Can29At500 | Protocol::Can29At250 | Protocol::J1939 => 8,
            _ => 6,
        }
    }

    pub fn describe(self) -> &'static str {
        match self {
            Protocol::J1850Pwm => "SAE J1850 PWM (41.6 kbit/s; older Fords)",
            Protocol::J1850Vpw => "SAE J1850 VPW (10.4 kbit/s; older GM and Chrysler)",
            Protocol::Iso9141 => "ISO 9141-2 (K-line; older Chrysler, European and Asian cars)",
            Protocol::Kwp5Baud => "ISO 14230-4 KWP2000, 5-baud start (K-line)",
            Protocol::KwpFast => "ISO 14230-4 KWP2000, fast start (K-line)",
            Protocol::Can11At500 => {
                "ISO 15765-4 CAN, 11-bit IDs, 500 kbit/s (most vehicles from 2008)"
            }
            Protocol::Can29At500 => "ISO 15765-4 CAN, 29-bit IDs, 500 kbit/s",
            Protocol::Can11At250 => "ISO 15765-4 CAN, 11-bit IDs, 250 kbit/s",
            Protocol::Can29At250 => "ISO 15765-4 CAN, 29-bit IDs, 250 kbit/s",
            Protocol::J1939 => "SAE J1939 CAN (heavy trucks)",
            Protocol::DoIp => {
                "DoIP (ISO 13400-2): UDS over Ethernet, through the vehicle's gateway"
            }
            Protocol::Other(_) => "a protocol Icarus does not name",
        }
    }
}

/// One module's answer: who sent it (the header) and the message (starting with the service byte + 0x40, or 0x7F for a
/// refusal).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    pub from: String,
    pub data: Vec<u8>,
}

impl Answer {
    /// What the sending module most likely is (the OBD-II standard's usual addresses).
    pub fn module(&self) -> &'static str {
        let last = self
            .from
            .get(self.from.len().saturating_sub(2)..)
            .unwrap_or("");
        match (self.from.len(), self.from.as_str(), last) {
            (3, "7E8", _) | (8, _, "10") | (6, _, "10") => "engine (ECM/PCM)",
            (3, "7E9", _) | (8, _, "18") | (6, _, "18") => "transmission (TCM)",
            (3, "7EA", _) | (8, _, "28") | (6, _, "28") => "ABS / chassis",
            _ => "another module",
        }
    }

    /// The refusal code when the module said no (0x7F service code).
    pub fn refusal(&self) -> Option<(u8, u8)> {
        (self.data.first() == Some(&0x7F) && self.data.len() >= 3)
            .then(|| (self.data[1], self.data[2]))
    }
}

/// An ELM327 or STN adapter, set up and on the vehicle's protocol. Requests go onto the bus only through `request` and
/// `request_to`, which make the Read-Only switch's check first (`read_only_check`); the adapter's own command line, which
/// sends a command of hex digits onto the bus as it is, is not handed out:
///
/// ```
/// use icarus_obd::elm::Elm;
/// use icarus_obd::sim::SimCar;
/// let mut elm = Elm::connect(Box::new(SimCar::engine_off())).unwrap();
/// assert!(elm.request(&[0x01, 0x00]).is_ok());
/// ```
///
/// Saying a command to the adapter from outside this module does not build:
///
/// ```compile_fail,E0624
/// use icarus_obd::elm::Elm;
/// use icarus_obd::sim::SimCar;
/// let mut elm = Elm::connect(Box::new(SimCar::engine_off())).unwrap();
/// elm.command("2EA00100", std::time::Duration::from_secs(1)).unwrap();
/// ```
pub struct Elm {
    port: Box<dyn Port>,
    /// The adapter's own name (`ATI`), e.g. "ELM327 v1.5".
    pub id: String,
    /// An STN chip's name (`STI`) when the adapter has one (OBDLink).
    pub stn: Option<String>,
    pub protocol: Protocol,
    /// The voltage at the OBD port (`ATRV`, the vehicle's battery) as read when the adapter connected, for showing. A
    /// write judges the battery measured now (`measure_voltage`), never this.
    pub voltage: Option<f64>,
    /// The one module requests go to (request ID, answer ID), or None: OBD's broadcast to every module (7DF, or 18DB33F1
    /// on 29-bit CAN).
    target: Option<(u32, u32)>,
    /// The extended address byte `request_to` uses from now on (`set_ext`: a module behind a gateway, such as Toyota's
    /// body modules behind 750), and the one the adapter is set to (`ATCEA`), which follows it before each request (None:
    /// not known, after a switch of bus, so it is said again).
    want_ext: Option<u8>,
    ext: Option<Option<(u8, u8)>>,
    /// The bus `request_to` uses from now on (`set_bus`), and the one the adapter is on (None: not known, after a switch
    /// that failed), which follows it before each request; broadcasts and watching always go on the main bus.
    want_bus: Bus,
    bus: Option<Bus>,
    /// Why this adapter cannot switch to the medium-speed CAN, once it refused to.
    no_ms_can: Option<String>,
    /// The adapter is set to Subaru's K-line (`ssm_kline`); the next request of any other kind sets it back.
    ssm_line: bool,
    /// Why this adapter cannot switch to 29-bit CAN on an 11-bit vehicle (`Bus::Can29`), once it refused to.
    no_can29: Option<String>,
    /// The vehicle's own OBD-II protocol while the adapter is switched to 29-bit CAN (`self.protocol` is protocol 7 then).
    home: Option<Protocol>,
    /// Why this adapter cannot open its receive filter wide for a sweep's probe, once it refused to or reported trouble
    /// under it (`probe`, which then listens to the guessed answer ID alone for the rest of the connection).
    no_wide: Option<String>,
    /// CAN auto-formatting is off (`ATCAF0`, for watching the bus): it goes back on (`ATCAF1`) before the next request,
    /// which needs the adapter to add and strip ISO-TP's length bytes.
    raw_frames: bool,
    /// A watch may acknowledge frames (ATCSM0): set only by `acknowledge_on_bench`, inside a bench session on the
    /// simulator's bench ECU (ICA-198). Never set on a path that may reach a vehicle.
    bench_ack: bool,
    /// The senders left out of the last broadcast's answers, with why (a message that did not add up): the others' answers
    /// were kept (`parse_broadcast`).
    pub dropped: Vec<(String, String)>,
    /// Every sender left out of a broadcast on this connection, as a note, not yet taken (`take_dropped`): each (sender,
    /// why) once, so a loop of broadcasts does not repeat it.
    unseen: Vec<String>,
    seen: std::collections::BTreeSet<(String, String)>,
    /// The requests this adapter sent onto the bus lately (ICA-80: shown beside what a listening adapter saw): (when, the
    /// request ID, the request's bytes), the last `SENT_KEEP`.
    sent: std::collections::VecDeque<(Instant, u32, Vec<u8>)>,
    /// What each request to one module brought back, not yet taken (`take_outcomes`, ICA-70: the vehicle's record).
    outcomes: Vec<crate::record::Outcome>,
    /// Reads this vehicle refused for good on an earlier connection (`remember`, ICA-71): (request ID, address byte,
    /// request) -> the refusal's code. Not sent again: the refusal comes back as before.
    refused: std::collections::HashMap<crate::record::Asked, u8>,
    /// The identity reads' answers as checksums (`record::identity_sum`), each with its `record::sum_changes`: the
    /// record's (`remember`), then this connection's.
    sums: std::collections::HashMap<crate::record::Asked, (u64, u8)>,
    /// How many requests the record spared on this connection.
    pub spared: usize,
    /// How many requests onto the bus brought an answer back on this connection (lines of hex: a module's data or its
    /// refusal), whoever asked: a parked window reads the vehicle again once one does (ICA-180).
    pub answered: u64,
    /// The make named for a bench ECU on this connection (ICA-222, `benchmake::bind`): kept only when its VIN was blank
    /// when it was named, and gone with the connection.
    bench: Option<String>,
    /// The response-count digit (ICA-118, `count_responses`): off unless turned on.
    count: Count,
    /// The CAN frames each data read of a module behind a gateway was last answered with (`request_behind`), and how many
    /// reads in a row failed with that count.
    behind: std::collections::HashMap<crate::record::Asked, u8>,
    behind_misses: u8,
    /// The vehicle is on OBD over UDS (SAE J1979-2, ICA-188): found when it connected (`find_obd_on_uds`).
    pub(crate) obd_on_uds: bool,
}

/// The response-count digit's state on one connection (ICA-118). An ELM327 from v1.3 takes one hex digit after a
/// request's bytes (`01 05 1`): "how many lines of data to receive", after which it prompts at once instead of waiting
/// out its timeout for more (the ELM327 data sheet, "Talking to the Vehicle" and "Setting Timeouts"; it warns that a
/// number smaller than the responses coming causes trouble on the bus). With headers on, as Icarus keeps them, a CAN
/// answer of several frames is a line a frame, so the count Icarus sends is the answer's frames. It sends it only for a
/// service 01 read, whose answer's length is known beforehand, and only when one module answers
/// (`Elm::request_counted`), and stops for the connection after `COUNT_MISSES` requests in a row failed with it.
#[derive(Debug, Default)]
struct Count {
    /// Asked for (`Elm::count_responses`).
    on: bool,
    /// Exactly one module answered the connection's first request (0100): with two, the count would cut one short.
    one_module: bool,
    /// Requests sent with the digit, how many of the last in a row failed with it, and how many were asked again
    /// without it and not yet taken (`take_asked_again`).
    sent: usize,
    misses: u8,
    asked_again: usize,
    /// Why it was turned off for this connection, once it was.
    off: Option<String>,
}

/// This many requests in a row that fail with the response-count digit turn it off for the connection.
pub const COUNT_MISSES: u8 = 3;

/// How many sent requests an adapter keeps for `take_sent`.
const SENT_KEEP: usize = 256;

const LINE_ERRORS: [&str; 12] = [
    "CAN ERROR",
    "BUS ERROR",
    "BUS BUSY",
    "DATA ERROR",
    "BUFFER FULL",
    "<RX ERROR",
    "FB ERROR",
    "STOPPED",
    "ACT ALERT",
    "LV RESET",
    "ERROR",
    "?",
];

/// Which searches a connection makes (ICA-188).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Search {
    /// OBD-II's own (`01 00`) alone, as every connection but the few below makes it: the window, the recorder, `icarus
    /// mcp`, reports and every automatic try. Finding nothing, it says a newer vehicle on OBD over UDS answers the
    /// commands that read one.
    ObdIi,
    /// OBD-II's, then OBD on UDS (SAE J1979-2) when it finds nothing: only the commands that read such a vehicle
    /// (`icarus obd info`, `codes`, `live`).
    AlsoUds,
}

/// What `Elm::find_obd_on_uds` found.
enum Found {
    /// A vehicle on OBD over UDS: the lines of its answer to `22 F400`.
    Uds(Vec<String>),
    /// An OBD-II vehicle after all, answering `01 00` on the protocol tried: the lines of that answer.
    ObdIi(Vec<String>),
    /// Neither; whether the automatic search was set back.
    Nothing { restored: bool },
}

/// Whether the adapter's answer to the search reported errors on the bus (`ERR..`, `BUS ERROR`, `CAN ERROR`): the bus
/// may run at another rate than the one OBD on UDS would be tried at.
fn bus_errors(lines: &[String]) -> bool {
    lines.iter().any(|l| l.to_uppercase().contains("ERR"))
}

/// What is said where OBD-II's search found no vehicle and OBD on UDS was not tried (`Search::ObdIi`).
pub const UDS_HINT: &str =
    "a newer vehicle on OBD over UDS answers `icarus obd info` / `codes` / `live`";

impl Elm {
    /// Resets the adapter, sets it up, and finds the vehicle's protocol (the vehicle's ignition must be on), by
    /// OBD-II's own search (`Search::ObdIi`).
    pub fn connect(port: Box<dyn Port>) -> Result<Elm, ObdError> {
        Elm::connect_with(port, Reset::Full, Search::ObdIi)
    }

    /// `connect`, trying OBD on UDS when OBD-II's search finds nothing (`Search::AlsoUds`, ICA-188).
    pub fn connect_or_uds(port: Box<dyn Port>) -> Result<Elm, ObdError> {
        Elm::connect_with(port, Reset::Full, Search::AlsoUds)
    }

    /// `connect`, resetting the adapter as `reset` says and searching as `search` says.
    pub(crate) fn connect_with(
        port: Box<dyn Port>,
        reset: Reset,
        search: Search,
    ) -> Result<Elm, ObdError> {
        Elm::connect_hinted_with(port, reset, search, &ProtocolHint::default())
    }

    /// `connect`, knowing what the vehicle's record says of its protocol (`ProtocolHint`, ICA-171): the protocol that
    /// last answered is tried first, then the automatic search, then (only where the record or profile allows it) the
    /// older protocols one by one. `connect_target_as`, which the window and
    /// the command open every adapter through, passes the last-used vehicle's hint (`record::last_used_hint`).
    pub fn connect_hinted(port: Box<dyn Port>, hint: &ProtocolHint) -> Result<Elm, ObdError> {
        Elm::connect_hinted_with(port, Reset::Full, Search::ObdIi, hint)
    }

    /// `connect_with` and the hint. Every protocol tried is tried with `ATTP` (never `ATSP n`, which writes it into the
    /// adapter's memory at once); the automatic search is `ATSP0`, which writes nothing. `ATPC` closes a protocol before
    /// the next is tried, and a K-line protocol is given its longer wake-up wait (`kline_wait`). With the adapter's
    /// memory function on, a protocol tried and found valid may be stored as its default all the same (ICA-238,
    /// `MEMORY_COMMANDS`): only a protocol a vehicle answered on is, which the automatic search stores as well, and a
    /// wrong protocol is never stored; nothing here changes that setting.
    pub(crate) fn connect_hinted_with(
        port: Box<dyn Port>,
        reset: Reset,
        search: Search,
        hint: &ProtocolHint,
    ) -> Result<Elm, ObdError> {
        let remembered = hint.last.filter(|n| (1..=9).contains(n));
        let start = match remembered {
            Some(n) => format!("ATTP{n:X}"),
            None => "ATSP0".to_string(),
        };
        let mut elm = Elm::setup(port, &start, reset)?;
        // the first request makes the adapter try each protocol until one answers
        elm.protocol = Protocol::Other(0);
        let first_wait = remembered.map_or(Duration::from_secs(15), kline_wait);
        let mut first = elm.raw_request("0100", first_wait)?;
        let nothing = |lines: &[String]| {
            matches!(
                check_errors(lines),
                Err(ObdError::NoConnection(_) | ObdError::NoData)
            )
        };
        let mut tried_more = false;
        if remembered.is_some() && nothing(&first) {
            // the remembered protocol did not answer: the automatic search, as every connection made before
            tried_more = true;
            elm.protocol_close_and("ATSP0")?;
            first = elm.raw_request("0100", Duration::from_secs(15))?;
        }
        if nothing(&first) && !hint.allowed.is_empty() {
            // the search missed it (an older K-line or J1850 vehicle can be): only the protocols the record or profile
            // allows, each tried by its number, never one the vehicle is known not to be on
            tried_more = true;
            for &n in hint.allowed.iter().filter(|n| (1..=5).contains(*n)) {
                if Some(n) == remembered {
                    continue;
                }
                elm.protocol_close_and(&format!("ATTP{n:X}"))?;
                first = elm.raw_request("0100", kline_wait(n))?;
                if !nothing(&first) {
                    break;
                }
            }
            if nothing(&first) {
                // nothing answered: the adapter goes back to the automatic search
                elm.protocol_close_and("ATSP0")?;
            }
        }
        // a search that also reads OBD over UDS goes on to its 22 F400 probe below, as a plain connect would
        if tried_more && nothing(&first) && search == Search::ObdIi {
            return Err(ObdError::NoConnection(
                "the adapter answers, but no vehicle does".into(),
            ));
        }
        // nothing answered 01 00 on any protocol: a vehicle on OBD over UDS (SAE J1979-2) answers 22 F400 instead,
        // asked only where the caller reads such a vehicle, and never after the search saw errors on the bus
        let first = match (check_errors(&first), search) {
            (Ok(()), _) => first,
            (Err(ObdError::NoConnection(m)), Search::ObdIi) => {
                return Err(ObdError::NoConnection(format!("{m} ({UDS_HINT})")))
            }
            (Err(e @ (ObdError::NoData | ObdError::NoConnection(_))), Search::AlsoUds) => {
                let said = |e: ObdError, why: &str| match e {
                    ObdError::NoConnection(m) => ObdError::NoConnection(format!("{m} ({why})")),
                    e => ObdError::NoConnection(format!("{e} ({why})")),
                };
                if bus_errors(&first) {
                    return Err(said(
                        e,
                        "the adapter reported errors on the bus while it searched, so OBD over UDS was not tried at \
                         500 kbit/s",
                    ));
                }
                match elm.find_obd_on_uds() {
                    Found::Uds(lines) | Found::ObdIi(lines) => lines,
                    Found::Nothing { restored: true } => return Err(e),
                    Found::Nothing { restored: false } => {
                        return Err(said(
                            e,
                            "and the adapter did not take ATSP0 after OBD over UDS was tried: unplug it for a few \
                             seconds to reset it",
                        ))
                    }
                }
            }
            (Err(e), _) => return Err(e),
        };
        let dpn = elm.command("ATDPN", Duration::from_secs(2))?;
        let n = dpn
            .first()
            .map(|s| s.trim_start_matches('A'))
            .and_then(|s| u8::from_str_radix(s, 16).ok());
        elm.protocol = Protocol::from_number(n.ok_or_else(|| ObdError::Garbled(dpn.join(" ")))?);
        // how many modules answered that first request: the response-count digit is only for one (ICA-118)
        let senders: std::collections::BTreeSet<String> = parse_broadcast(&first, elm.protocol)
            .map(|(answers, _)| answers.into_iter().map(|a| a.from).collect())
            .unwrap_or_default();
        elm.count.one_module = senders.len() == 1;
        Ok(elm)
    }

    /// Closes the protocol (`ATPC`) and sends `cmd` (a protocol to try, or the automatic search), which the adapter must
    /// take.
    fn protocol_close_and(&mut self, cmd: &str) -> Result<(), ObdError> {
        self.command("ATPC", Duration::from_secs(2))?;
        let said = self.command(cmd, Duration::from_secs(2))?;
        if said.iter().any(|l| l == "OK") {
            Ok(())
        } else {
            Err(ObdError::Adapter(format!(
                "the adapter did not take {cmd} (it answered {said:?})"
            )))
        }
    }

    /// After a search that found no vehicle answering `01 00` (ICA-188): whether the vehicle is on OBD over UDS (SAE
    /// J1979-2), asked `22 F400` (which live values it offers, a read by both read-only checks) on ISO 15765-4 CAN at
    /// 500 kbit/s, 11-bit IDs (protocol 6) and then 29-bit (7), the only buses J1979-2 runs on through the OBD port as I
    /// know it (from memory, not from its text).
    ///
    /// Each protocol is only tried (`ATTP`), never set: `ATSP` with a protocol writes it into the adapter's memory as its
    /// default at once (the ELM327 data sheet), at every try. `ATTP` makes no write of its own, but the data sheet's "TP h"
    /// and "M0 and M1" say that with the adapter's memory function on (AT M1, or its pin 5 high at power-up) a protocol
    /// tried and found valid is stored as the new default all the same; Icarus does not change that setting (see
    /// `MEMORY_COMMANDS`). A positive answer is confirmed by asking `01 00` again on that protocol: a vehicle that answers
    /// it now (a module that was still starting at the first search) is an OBD-II vehicle on that protocol
    /// (`Found::ObdIi`), and only one that still gives nothing is taken for OBD on UDS (`Found::Uds`, `obd_on_uds` on).
    /// Any error on the way (a timeout, a refused command) counts as not found; with nothing found the automatic search is
    /// set back (`ATSP0`, which since the ELM327's v1.3 writes nothing itself) and its answer checked, asked once more
    /// after a "STOPPED" (a late answer cut short).
    fn find_obd_on_uds(&mut self) -> Found {
        const ASK: [u8; 3] = [0x22, 0xF4, 0x00];
        let reads = crate::uds::check_read_only(&ASK).is_ok() && self.read_only_check(&ASK).is_ok();
        for n in [6u8, 7] {
            if !reads {
                break;
            }
            let tried = self
                .command(&format!("ATTP{n}"), Duration::from_secs(2))
                .is_ok_and(|r| r.iter().any(|l| l == "OK"));
            if !tried {
                continue;
            }
            self.protocol = Protocol::from_number(n);
            let positive = |lines: &[String], protocol: Protocol, head: &[u8]| {
                check_errors(lines).is_ok()
                    && parse_broadcast(lines, protocol)
                        .is_ok_and(|(answers, _)| answers.iter().any(|a| a.data.starts_with(head)))
            };
            let Ok(lines) = self.raw_request("22F400", Duration::from_secs(5)) else {
                continue;
            };
            if !positive(&lines, self.protocol, &[0x62, 0xF4, 0x00]) {
                continue;
            }
            let Ok(again) = self.raw_request("0100", Duration::from_secs(5)) else {
                continue;
            };
            if positive(&again, self.protocol, &[0x41, 0x00]) {
                return Found::ObdIi(again);
            }
            if matches!(check_errors(&again), Err(ObdError::NoData)) {
                self.obd_on_uds = true;
                return Found::Uds(lines);
            }
        }
        self.protocol = Protocol::Other(0);
        let set_back = |elm: &mut Elm| {
            elm.command("ATSP0", Duration::from_secs(2))
                .map(|r| r.iter().any(|l| l == "OK"))
        };
        let restored = match set_back(self) {
            Ok(true) => true,
            _ => matches!(set_back(self), Ok(true)),
        };
        Found::Nothing { restored }
    }

    /// Sets the adapter up to listen only (ICA-80): reset, its formatting and the protocol given (an ELM327 protocol number:
    /// 6 is ISO 15765-4 CAN, 11-bit, 500 kbit/s, what most vehicles since 2008 use), and nothing else. The protocol is
    /// only tried (`ATTP`), never set (`ATSP` with a protocol writes it into the adapter's memory as its default at once,
    /// the ELM327 data sheet says, at every watch). With the adapter's memory function on, a tried protocol found valid
    /// is stored as its default all the same (`MEMORY_COMMANDS`). No request goes onto
    /// the bus, not even the protocol search `connect` makes with its first request. Watch with `monitor` or `monitor_ids`,
    /// which make the adapter silent first (it acknowledges nothing).
    pub fn listen(port: Box<dyn Port>, protocol: u8) -> Result<Elm, ObdError> {
        Elm::listen_with(port, protocol, Reset::Full)
    }

    /// `listen`, resetting the adapter as `reset` says.
    pub(crate) fn listen_with(
        port: Box<dyn Port>,
        protocol: u8,
        reset: Reset,
    ) -> Result<Elm, ObdError> {
        if !(1..=0xC).contains(&protocol) {
            return Err(ObdError::Adapter(format!(
                "no protocol {protocol:X} to listen on"
            )));
        }
        let mut elm = Elm::setup(port, &format!("ATTP{protocol:X}"), reset)?;
        elm.protocol = Protocol::from_number(protocol);
        Ok(elm)
    }

    /// Sets the adapter up for a bench check (ICA-193, `bench`): reset and its formatting (`setup` with no protocol
    /// command), then the protocol checked (`bench_protocol`). Only the adapter is spoken to; nothing goes onto the bus,
    /// not even `connect`'s search.
    pub fn bench(port: Box<dyn Port>) -> Result<Elm, ObdError> {
        Elm::setup(port, "", Reset::Full)?.bench_protocol()
    }

    /// ISO 15765-4 CAN at 500 kbit/s with 11-bit IDs tried (`ATTP6`), never set (`ATSP6`, which the ELM327 data sheet
    /// says writes the protocol into the adapter's memory at once as its default; see `ERASE_STORED_PROTOCOL`). The data
    /// sheet's TP h is SP h without that immediate write, but with the adapter's memory function on (AT M1, or its pin 5
    /// high at power-up) a protocol tried and found valid is stored as the new default all the same: Icarus does not
    /// change that setting (`MEMORY_COMMANDS`). The adapter must take `ATTP6` and then say it is on protocol 6 itself
    /// (`ATDPN` answering `6`): a search's `A6`, or any other, is refused in the check's own words, as
    /// `ObdError::ReadOnly`. It runs once, after the serial speed is found (`bench_serial`), so no refusal is taken for
    /// an adapter at the wrong speed.
    pub(crate) fn bench_protocol(mut self) -> Result<Elm, ObdError> {
        let refused =
            |why: String| ObdError::ReadOnly(format!("bench check: {why}: the check stops here"));
        let tried = self.command("ATTP6", Duration::from_secs(2))?;
        if !tried.iter().any(|l| l == "OK") {
            return Err(refused(format!(
                "the adapter did not take ATTP6 (it answered {tried:?})"
            )));
        }
        let dpn = self.command("ATDPN", Duration::from_secs(2))?;
        match dpn.first().map(|s| s.trim()) {
            Some("6") => {
                self.protocol = Protocol::Can11At500;
                Ok(self)
            }
            said => Err(refused(format!(
                "after ATTP6 the adapter says it is on protocol {} (ATDPN), not 6 (CAN, 11-bit, 500 kbit/s)",
                said.filter(|s| !s.is_empty()).unwrap_or("(nothing)")
            ))),
        }
    }

    /// The requests sent onto the bus since the last call (ICA-80): (when, request ID, bytes), oldest first.
    pub fn take_sent(&mut self) -> Vec<(Instant, u32, Vec<u8>)> {
        self.sent.drain(..).collect()
    }

    /// Reset and setup: echo, line feeds and spaces as Icarus reads them, headers on, the protocol command `sp`; then the
    /// adapter's chip (STI) and the battery's voltage. Only the adapter is spoken to. A warm start (`Reset::Warm`) that
    /// the adapter does not know (no ID in its answer) is followed by `ATZ`.
    fn setup(port: Box<dyn Port>, sp: &str, how: Reset) -> Result<Elm, ObdError> {
        let mut elm = Elm {
            port,
            id: String::new(),
            stn: None,
            protocol: Protocol::Other(0),
            voltage: None,
            target: None,
            want_ext: None,
            ext: Some(None),
            want_bus: Bus::Main,
            bus: Some(Bus::Main),
            no_ms_can: None,
            ssm_line: false,
            no_can29: None,
            home: None,
            no_wide: None,
            raw_frames: false,
            bench_ack: false,
            dropped: Vec::new(),
            unseen: Vec::new(),
            seen: Default::default(),
            sent: Default::default(),
            outcomes: Vec::new(),
            refused: Default::default(),
            sums: Default::default(),
            spared: 0,
            answered: 0,
            bench: None,
            count: Count::default(),
            behind: Default::default(),
            behind_misses: 0,
            obd_on_uds: false,
        };
        let named = |r: &[String]| r.iter().any(|l| l.to_uppercase().contains("ELM"));
        let mut reset = match how {
            Reset::Warm => elm.command("ATWS", Duration::from_secs(4))?,
            Reset::Full => vec![],
        };
        if !named(&reset) {
            reset = elm.command("ATZ", Duration::from_secs(4))?;
        }
        elm.id = reset
            .iter()
            .rev()
            .find(|l| l.to_uppercase().contains("ELM"))
            .cloned()
            .unwrap_or_else(|| reset.join(" "));
        // no protocol command (`sp` empty) when only the adapter's identity is asked (`identify_target`)
        for c in ["ATE0", "ATL0", "ATS1", "ATH1", sp]
            .into_iter()
            .filter(|c| !c.is_empty())
        {
            let r = elm.command(c, Duration::from_secs(2))?;
            if !r.iter().any(|l| l == "OK") {
                return Err(ObdError::Adapter(format!("{c} gave {r:?}")));
            }
        }
        elm.stn = elm
            .command("STI", Duration::from_secs(2))
            .ok()
            .and_then(|r| r.into_iter().find(|l| l.starts_with("STN")));
        elm.voltage = elm
            .command("ATRV", Duration::from_secs(2))
            .ok()
            .and_then(|r| r.first().and_then(|v| v.trim_end_matches('V').parse().ok()));
        Ok(elm)
    }

    /// Whatever is left from before (a late answer) goes before a command, for half a second at most: an adapter still in
    /// monitor mode streams until it is sent a character, and a port that never went quiet held Icarus up for good.
    fn drain_left_over(&mut self) -> Result<(), ObdError> {
        let mut junk = [0u8; 256];
        let quiet_by = Instant::now() + Duration::from_millis(500);
        while self.port.recv(&mut junk, Duration::ZERO)? > 0 && Instant::now() < quiet_by {}
        Ok(())
    }

    /// The voltage at the OBD port measured now (`ATRV`: the adapter answers, nothing goes onto the bus); None when the
    /// adapter does not answer with a number this time (it timed out, said `?`, or a line left from a bus watch came
    /// first). Never the reading from when it connected (`voltage`, for showing): the write paths judge the battery by
    /// this, and an hour-old 12.6 V says nothing about the battery now.
    pub fn measure_voltage(&mut self) -> Option<f64> {
        self.read_voltage().ok().flatten()
    }

    /// `measure_voltage`, with what went wrong kept: an error when the adapter could not be asked (`ObdError::Io`: the
    /// link is gone) or did not answer in time, None when it answered with no number. A parked window tells a dead
    /// adapter from a sleeping vehicle by it (ICA-180).
    pub fn read_voltage(&mut self) -> Result<Option<f64>, ObdError> {
        Ok(self
            .command("ATRV", Duration::from_secs(2))?
            .first()
            .and_then(|v| v.trim().trim_end_matches('V').parse::<f64>().ok()))
    }

    /// Whether the port this adapter was opened on is a cable all the way (`Port::wired`). Judged by the open port
    /// itself, so a symlink moved after connecting (udev giving `/dev/obdlink` to another adapter) does not change it.
    pub fn wired(&self) -> bool {
        self.port.wired()
    }

    /// What the open port reaches in place of a vehicle, if it reaches none (`Port::stand_in`).
    pub fn stand_in(&self) -> Option<crate::link::StandIn> {
        self.port.stand_in()
    }

    /// Sends one command and returns the answer's lines (without the echo, "SEARCHING..." and blank lines). Private: a
    /// command of hex digits, or an STN's STPX, goes onto the bus as it is, so only this module's own requests say one,
    /// after the Read-Only switch's check (`read_only_check`).
    fn command(&mut self, cmd: &str, timeout: Duration) -> Result<Vec<String>, ObdError> {
        self.drain_left_over()?;
        // a request (hex bytes, not an AT or ST command) goes onto the bus: kept for take_sent. An odd digit at its end
        // is the response count (`request_counted`), which stays in the adapter
        if cmd.len() >= 2 && cmd.bytes().all(|b| b.is_ascii_hexdigit()) {
            let bytes: Vec<u8> = (0..cmd.len() - 1)
                .step_by(2)
                .filter_map(|i| u8::from_str_radix(&cmd[i..i + 2], 16).ok())
                .collect();
            let id = match self.target {
                Some((tx, _)) => tx,
                None if matches!(self.protocol, Protocol::Can29At500 | Protocol::Can29At250) => {
                    0x18DB33F1
                }
                None => 0x7DF,
            };
            self.sent.push_back((Instant::now(), id, bytes));
            if self.sent.len() > SENT_KEEP {
                self.sent.pop_front();
            }
        }
        self.port.send(format!("{cmd}\r").as_bytes())?;
        let deadline = Instant::now() + timeout;
        let mut text = Vec::new();
        let mut buf = [0u8; 512];
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(ObdError::Timeout(cmd.to_string()));
            }
            let n = self
                .port
                .recv(&mut buf, left.min(Duration::from_millis(200)))?;
            text.extend_from_slice(&buf[..n]);
            if text.contains(&b'>') {
                break;
            }
        }
        let text = String::from_utf8_lossy(&text);
        let squash = |s: &str| {
            s.chars()
                .filter(|c| !c.is_whitespace())
                .collect::<String>()
                .to_uppercase()
        };
        let echo = squash(cmd);
        let lines: Vec<String> = text
            .split(['\r', '\n', '>'])
            .map(|l| l.trim().to_string())
            .filter(|l| {
                !l.is_empty()
                    && squash(l) != echo
                    && !l.starts_with("SEARCHING")
                    && !l.starts_with("BUS INIT")
            })
            .collect();
        // a request answered: a line of hex (a module's data or refusal, ISO-TP's "0:" counters included), not words
        // such as NO DATA or CAN ERROR
        let request = cmd.len() >= 2 && cmd.bytes().all(|b| b.is_ascii_hexdigit());
        if request
            && lines.iter().any(|l| {
                l.bytes().any(|b| b.is_ascii_hexdigit())
                    && l.bytes()
                        .all(|b| b.is_ascii_hexdigit() || b == b' ' || b == b':')
            })
        {
            self.answered += 1;
        }
        Ok(lines)
    }

    fn raw_request(&mut self, hex: &str, timeout: Duration) -> Result<Vec<String>, ObdError> {
        self.command(hex, timeout)
    }

    /// The backstop under every write path: a request that would change the vehicle (`lock::changes_vehicle`) is sent
    /// only when the session is not read-only and the vehicle's Read-Only switch is off, whichever part of Icarus asks.
    /// Reads, and the requests that hand control back, always go.
    fn read_only_check(&mut self, data: &[u8]) -> Result<(), ObdError> {
        if crate::lock::changes_vehicle(data) {
            crate::lock::writes_allowed(self).map_err(ObdError::ReadOnly)?;
        }
        Ok(())
    }

    /// Sends an OBD request (e.g. `[0x01, 0x0C]`, engine speed) to every module and returns each one's answer. A sender
    /// whose message does not add up is left out and named in `dropped` (and once a connection in `take_dropped`'s notes);
    /// the other senders' answers are kept.
    pub fn request(&mut self, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        self.broadcast(data, None)
    }

    /// Turns the response-count digit on or off for this connection (ICA-118; off when it connects). On, a request
    /// whose answer's length is known beforehand (`request_counted`) carries the number of lines to wait for, so the
    /// adapter prompts as soon as they are in. An experiment until it is measured to help on the adapters in hand
    /// (`icarus obd bench --digit`): nothing turns it on by itself.
    pub fn count_responses(&mut self, on: bool) {
        self.count = Count {
            on,
            one_module: self.count.one_module,
            asked_again: self.count.asked_again,
            ..Count::default()
        };
    }

    /// The response-count digit on this connection, in words: whether it goes out, how many requests carried it, and why
    /// not when it does not.
    pub fn counting(&self) -> String {
        let c = &self.count;
        let sent = format!(
            "{} request{} carried it",
            c.sent,
            if c.sent == 1 { "" } else { "s" }
        );
        match (&c.off, c.on) {
            (_, false) => "off".into(),
            (Some(why), _) => format!("turned off: {why} ({sent})"),
            (None, _) if !self.protocol.is_can() => {
                "asked for, but not sent: only on CAN is an answer's length in frames known beforehand".into()
            }
            (None, _) if !c.one_module => {
                "asked for, but not sent: more than one module answered the first request (0100), and the count \
                 would cut one of them short"
                    .into()
            }
            (None, _) => format!("on ({sent})"),
        }
    }

    /// `request`, for an answer known beforehand to be `frames` CAN frames long from the one module that answers (a
    /// service 01 read: `j1979::frames_for`). With the response-count digit on (`count_responses`), on CAN, and when
    /// one module alone answered this connection's first request, the request carries `frames` as the digit, so the
    /// adapter stops waiting once they are in. A request that fails with the digit is asked again at once without it,
    /// so no answer is lost to it; `COUNT_MISSES` such in a row turn it off for the connection (said once in
    /// `take_dropped`'s notes). In every other case this is `request`: any service but 01 among them, since no other
    /// answer's length is known beforehand (a count on a request that changes the vehicle, or on one a module may
    /// answer "response pending", is never sent).
    pub fn request_counted(&mut self, data: &[u8], frames: usize) -> Result<Vec<Answer>, ObdError> {
        let goes = self.count.on
            && self.count.off.is_none()
            && self.count.one_module
            && self.protocol.is_can()
            && data.first() == Some(&0x01)
            && (1..=15).contains(&frames);
        if !goes {
            return self.broadcast(data, None);
        }
        self.count.sent += 1;
        match self.broadcast(data, Some(frames as u8)) {
            Ok(a) => {
                self.count.misses = 0;
                Ok(a)
            }
            // the link itself is gone, or the request was refused before it was sent: not the digit's doing
            Err(e @ (ObdError::Io(_) | ObdError::ReadOnly(_))) => Err(e),
            Err(e) => {
                self.count.misses += 1;
                if self.count.misses >= COUNT_MISSES {
                    let why =
                        format!("{COUNT_MISSES} requests in a row failed with it (the last: {e})");
                    self.unseen.push(format!(
                        "The response-count digit was turned off for this connection: {why}; requests go without it \
                         from here on"
                    ));
                    self.count.off = Some(why);
                }
                self.count.asked_again += 1;
                self.broadcast(data, None)
            }
        }
    }

    /// How many counted requests were asked again without the digit since the last call: each is a second request on
    /// the bus that `request_counted`'s caller did not make itself (whoever counts requests adds them).
    pub fn take_asked_again(&mut self) -> usize {
        std::mem::take(&mut self.count.asked_again)
    }

    /// `request`, with the response-count digit `count` after the request's bytes when given.
    fn broadcast(&mut self, data: &[u8], count: Option<u8>) -> Result<Vec<Answer>, ObdError> {
        self.read_only_check(data)?;
        if self.protocol.is_can() && data.len() > 7 {
            return Err(ObdError::Adapter(format!(
                "a request of {} bytes to every module does not fit one CAN frame, and Icarus sends no longer one to \
                 every module",
                data.len()
            )));
        }
        self.bus_to(Bus::Main)?;
        self.format_frames()?;
        self.ext_to(None)?;
        self.point_at_everyone()?;
        self.dropped.clear();
        let lines = self.request_lines_counted(data, count)?;
        let (answers, dropped) = parse_broadcast(&lines, self.protocol)?;
        // with the count, a message that does not add up may be one the count cut short: an error, so it is asked
        // again without (`request_counted`), never a sender quietly left out
        if let (Some(_), Some((from, why))) = (count, dropped.first()) {
            return Err(ObdError::Garbled(format!("{from}: {why}")));
        }
        self.keep_dropped(data, dropped);
        Ok(answers)
    }

    /// Notes the senders a broadcast of `data` left out: in `dropped`, and once each in the notes `take_dropped` gives.
    fn keep_dropped(&mut self, data: &[u8], dropped: Vec<(String, String)>) {
        for (from, why) in &dropped {
            if self.seen.insert((from.clone(), why.clone())) {
                let req: Vec<String> = data.iter().map(|b| format!("{b:02X}")).collect();
                self.unseen.push(format!(
                    "{from}'s answer to {} (asked of every module) was left out: {why}; the other modules' answers \
                     were kept",
                    req.join(" ")
                ));
            }
        }
        self.dropped = dropped;
    }

    /// The notes on senders left out of broadcasts since the last call, each once a connection: whoever shows a
    /// broadcast's answers shows these too, so a module is never lost silently.
    pub fn take_dropped(&mut self) -> Vec<String> {
        std::mem::take(&mut self.unseen)
    }

    /// Points the adapter back at every module (OBD's broadcast) when a request to one module moved it.
    fn point_at_everyone(&mut self) -> Result<(), ObdError> {
        if self.target.is_some() {
            let cmds = header_commands(None, self.reach().can29, None);
            // not known until every command is taken: one refused halfway leaves the adapter between two targets
            self.target = Some(UNKNOWN_TARGET);
            self.ok_commands(&cmds.iter().map(String::as_str).collect::<Vec<_>>())?;
            self.target = None;
        }
        Ok(())
    }

    /// What this adapter reaches on this vehicle: the ID width of the vehicle's CAN protocol, and Ford's medium-speed CAN
    /// when the adapter has an STN chip (an OBDLink, which switches buses: `STN_UNVERIFIED`), the vehicle's OBD-II runs on
    /// 11-bit CAN at 500 kbit/s (Ford's high-speed CAN), and the adapter has not refused the switch.
    pub fn reach(&self) -> crate::link::Reach {
        // switched to 29-bit CAN for a module, the vehicle is still the one whose OBD-II runs on 11-bit CAN
        let own = self.home.unwrap_or(self.protocol);
        crate::link::Reach {
            ms_can: self.stn.is_some() && self.no_ms_can.is_none() && own == Protocol::Can11At500,
            switch29: self.no_can29.is_none() && own == Protocol::Can11At500,
            ..crate::link::Reach::of(own)
        }
    }

    /// Moves the `request_to` calls that follow to `bus` (the switch is made now; `uds::at_module` moves them back).
    /// Broadcasts and watching always go on the main bus, switching back first. A switch that fails is tried again before
    /// the next request, so no request goes out on a bus other than its own.
    pub fn set_bus(&mut self, bus: Bus) -> Result<(), ObdError> {
        if bus == Bus::MsCan && !self.reach().ms_can {
            return Err(ObdError::Adapter(self.no_ms_can.clone().unwrap_or_else(|| {
                "switching to Ford's medium-speed CAN needs an OBDLink (an STN chip) on a vehicle whose OBD-II runs on \
                 11-bit CAN at 500 kbit/s; this adapter or vehicle is not one"
                    .into()
            })));
        }
        if bus == Bus::Can29 && !self.reach().switch29 {
            return Err(ObdError::Adapter(self.no_can29.clone().unwrap_or_else(|| {
                "switching to 29-bit CAN needs a vehicle whose OBD-II runs on 11-bit CAN at 500 kbit/s; this vehicle is not one"
                    .into()
            })));
        }
        self.want_bus = bus;
        self.bus_to(bus)
    }

    /// Puts the adapter on `bus` when it is not there (or not known to be). After a switch the adapter's header, filters
    /// and extended addressing are said again before the next request.
    fn bus_to(&mut self, bus: Bus) -> Result<(), ObdError> {
        self.leave_ssm_line()?;
        if self.bus == Some(bus) {
            return Ok(());
        }
        let cmd = match bus {
            Bus::MsCan => STN_UNVERIFIED.ms_can,
            Bus::Can29 => TRY_CAN29,
            Bus::Main => STN_UNVERIFIED.main_bus,
        };
        self.bus = None;
        (self.target, self.ext) = (Some(UNKNOWN_TARGET), None);
        match self.ok_commands(&[cmd]) {
            Ok(()) => {
                self.bus = Some(bus);
                // 29-bit answers carry 8-digit headers: they are read as protocol 7's, and the vehicle's own protocol
                // is remembered for what the adapter reaches
                match (bus, self.home) {
                    (Bus::Can29, None) => {
                        self.home = Some(self.protocol);
                        self.protocol = Protocol::Can29At500;
                    }
                    (Bus::Can29, Some(_)) => {}
                    (_, home) => {
                        if let Some(p) = home {
                            self.protocol = p;
                        }
                        self.home = None;
                    }
                }
                Ok(())
            }
            // only an answer that says the command is not understood ("?") is "this adapter cannot": any other error
            // (BUS BUSY, a timeout) may be passing, and the switch is tried again with the next module
            Err(ObdError::Adapter(why)) if bus == Bus::Can29 && why.contains('?') => {
                let why = format!("this adapter refused to switch to 29-bit CAN ({why})");
                self.no_can29 = Some(why.clone());
                self.want_bus = Bus::Main;
                Err(ObdError::Adapter(why))
            }
            Err(ObdError::Adapter(why)) if bus == Bus::MsCan => {
                let why =
                    format!("this adapter refused to switch to Ford's medium-speed CAN ({why})");
                self.no_ms_can = Some(why.clone());
                self.want_bus = Bus::Main;
                Err(ObdError::Adapter(why))
            }
            Err(e) => Err(e),
        }
    }

    /// Sends a request to one module on CAN: to request ID `tx`, listening only to answer ID `rx`. 11-bit IDs (up to 7FF;
    /// the answer usually tx + 8) on a vehicle whose OBD-II uses 11-bit CAN, 29-bit IDs (18DAxxF1 answered from 18DAF1xx)
    /// on one that uses 29-bit CAN (`header_commands`). Flow control for long answers goes to `tx` too, which modules
    /// outside OBD's own 7E0-7E7 need.
    pub fn request_to(&mut self, tx: u32, rx: u32, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        // a read this vehicle refused for good before (ICA-71): not asked again, the refusal comes back as it did
        if let Some(&code) = self.refused.get(&(tx, self.want_ext, data.to_vec())) {
            if let Some(&sid) = data.first() {
                self.spared += 1;
                let from = if rx > 0x7FF {
                    format!("{rx:08X}")
                } else {
                    format!("{rx:03X}")
                };
                return Ok(vec![Answer {
                    from,
                    data: vec![0x7F, sid, code],
                }]);
            }
        }
        let r = self.request_to_inner(tx, rx, data);
        // what the module did with it, for the vehicle's record (ICA-70): data, a refusal and its reason, or silence; an
        // adapter's own trouble says nothing about the module and is left out
        let got = match &r {
            Ok(answers) => {
                let mine: Vec<&Answer> = answers
                    .iter()
                    .filter(|a| {
                        u32::from_str_radix(&a.from, 16).ok() == Some(rx) || answers.len() == 1
                    })
                    .collect();
                match mine.iter().find_map(|a| a.refusal()) {
                    Some((_, code)) => Some((crate::record::Got::Refused(code), None)),
                    None => mine.first().map(|a| {
                        (
                            crate::record::Got::Data(a.data.len()),
                            crate::record::identity_sum(data, &a.data),
                        )
                    }),
                }
            }
            Err(ObdError::NoData) | Err(ObdError::Timeout(_)) => {
                Some((crate::record::Got::Silent, None))
            }
            Err(_) => None,
        };
        if let Some((got, sum)) = got {
            // an identity answered otherwise than the record last saw (ICA-229): the module was reflashed or replaced,
            // so what it refused before is asked again from here on; not for a value that changes by itself
            // (`record::sum_changes`)
            let asked = (tx, self.want_ext, data.to_vec());
            if let Some(sum) = sum {
                let changes = crate::record::sum_changes(self.sums.get(&asked).copied(), sum);
                self.sums.insert(asked, (sum, changes));
                if changes == 1 {
                    self.forget(tx, self.want_ext);
                }
            }
            if self.outcomes.len() < 10_000 {
                self.outcomes.push(crate::record::Outcome {
                    tx,
                    ext: self.want_ext,
                    request: data.to_vec(),
                    got,
                    sum,
                });
            }
        }
        r
    }

    /// Forgets what the module at `tx` (behind a gateway, `ext`) refused for good on earlier connections (`remember`):
    /// those reads are sent again (ICA-229: a module reflashed or replaced).
    pub fn forget(&mut self, tx: u32, ext: Option<u8>) {
        self.refused.retain(|k, _| (k.0, k.1) != (tx, ext));
    }

    /// The make named for a bench ECU on this connection (ICA-222), if one is kept (`benchmake::bind`).
    pub fn bench_make(&self) -> Option<String> {
        self.bench.clone()
    }

    /// Keeps (or forgets) the bench make for this connection; `benchmake::bind` is the way in, after the VIN read blank.
    pub fn keep_bench_make(&mut self, make: Option<String>) {
        self.bench = make;
    }

    /// Learns from the vehicle's record (ICA-71): the reads it refused for good are not sent again on this connection,
    /// unless the module's identity is answered otherwise than the record last saw (ICA-229).
    pub fn remember(&mut self, r: &crate::record::Record) {
        self.refused = r.refused_for_good().into_iter().collect();
        self.sums = r.sums().into_iter().collect();
    }

    /// What the requests to single modules brought back since the last call (ICA-70).
    pub fn take_outcomes(&mut self) -> Vec<crate::record::Outcome> {
        std::mem::take(&mut self.outcomes)
    }

    /// A sweep's probe (`Link::probe`, ICA-103): tester present to `tx`, with the answers shown from every ID a module could
    /// answer from, not only `rx`. The header and flow control are said as for one module, with `ATCRA` alone in place of
    /// its answer ID, so no earlier request's answer ID stays among the adapter's filters whichever of them it goes by; then
    /// the receive filter is opened to 700-7FF (`ATCF700`, `ATCM700`), or on 29-bit CAN to 18DAF1xx (`ATCF18DAF100`,
    /// `ATCM1FFFFF00`); an STN chip gets its own pass filter instead (`STFCP`, then `STFAP`), as for watching
    /// (`monitor_ids`). Only the probe goes out under it. Afterwards the filter goes back to automatic (`ATCRA`, or `STFCP`
    /// on an STN), and the next request says its own header and answer ID again whatever happened. Behind a gateway, on the
    /// medium-speed CAN, or where the wide filter would not pass `rx` (an 11-bit ID below 700), it listens to `rx` alone,
    /// as `request_to` does.
    ///
    /// It hears at least what `request_to(tx, rx)` hears, so no module is missed that the probe at `rx` alone found before:
    /// when nothing from `rx` answered the probe through the wide filter, the probe is sent once more to `rx` alone and what
    /// that hears is added. An adapter that refuses the wide filter (`?` to ATCF, ATCM, STFCP or STFAP), or reports trouble
    /// under it, is probed at `rx` alone for the rest of the connection (`no_wide`); the scan goes on.
    ///
    /// What the module did with the probe goes in the vehicle's record (ICA-70) only from `rx`'s answer: another sender heard
    /// in the window says nothing about the module at `tx`. When `rx` did not answer, the probe at `rx` alone records it, as
    /// a request to one module does; a module found answering elsewhere is recorded when the scan asks it there again.
    ///
    /// UNVERIFIED ON HARDWARE: the filter commands are the ELM327 and STN references' as I understand them, tested only
    /// against the simulated adapter, like `STN_UNVERIFIED`. The probe at `rx` alone is the floor for that reason.
    pub fn probe(&mut self, tx: u32, rx: u32, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        crate::uds::check_probe(data)?;
        let can29 = tx > 0x7FF;
        let (f, m) = if can29 { WIDE29 } else { WIDE11 };
        if self.no_wide.is_some()
            || self.want_ext.is_some()
            || self.want_bus != Bus::Main
            || rx & m != f
            || (can29 && !crate::vehicles::is_fixed29_request(tx))
        {
            return self.request_to(tx, rx, data);
        }
        let Some(mut heard) = self.probe_wide(tx, rx, data)? else {
            // the adapter would not listen wide (remembered): the probe at rx alone
            return self.request_to(tx, rx, data);
        };
        let from_rx = heard.iter().find(|a| {
            u32::from_str_radix(&a.from, 16).ok() == Some(rx) && crate::uds::answers_probe(data, a)
        });
        if let Some(a) = from_rx {
            let got = match a.refusal() {
                Some((_, code)) => crate::record::Got::Refused(code),
                None => crate::record::Got::Data(a.data.len()),
            };
            if self.outcomes.len() < 10_000 {
                self.outcomes.push(crate::record::Outcome {
                    tx,
                    ext: None,
                    request: data.to_vec(),
                    got,
                    sum: None,
                });
            }
            return Ok(heard);
        }
        // the floor: the probe at rx alone, as before the wide probe (its outcome kept by `request_to`)
        match self.request_to(tx, rx, data) {
            Ok(a) => heard.extend(a),
            Err(ObdError::NoData) => {}
            Err(e) => return Err(e),
        }
        Ok(heard)
    }

    /// Why this adapter's probes listen to the guessed answer ID alone, when it refused the wide filter (`probe`).
    pub fn no_wide(&self) -> Option<&str> {
        self.no_wide.as_deref()
    }

    /// `probe`'s wide window: what the adapter showed through the wide filter, or None when it refused the filter or
    /// reported trouble under it (then remembered in `no_wide`). A link's own trouble (no prompt, the port lost) is an error.
    fn probe_wide(
        &mut self,
        tx: u32,
        rx: u32,
        data: &[u8],
    ) -> Result<Option<Vec<Answer>>, ObdError> {
        self.read_only_check(data)?;
        let can29 = self.sendable(tx, rx, data)?.0;
        self.bus_to(Bus::Main)?;
        self.format_frames()?;
        self.ext_to(None)?;
        // whatever happens from here, the next request says its header and answer ID again
        self.target = Some(UNKNOWN_TARGET);
        let header: Vec<String> = header_commands(Some((tx, rx)), can29, None)
            .into_iter()
            .map(|c| {
                if c.starts_with("ATCRA") {
                    "ATCRA".to_string()
                } else {
                    c
                }
            })
            .collect();
        self.ok_commands(&header.iter().map(String::as_str).collect::<Vec<_>>())?;
        let (f, m) = if can29 { WIDE29 } else { WIDE11 };
        let hex = |id: u32| {
            if can29 {
                format!("{id:08X}")
            } else {
                format!("{id:03X}")
            }
        };
        let wide: Vec<String> = if self.stn.is_some() {
            vec!["STFCP".into(), format!("STFAP {},{}", hex(f), hex(m))]
        } else {
            vec![format!("ATCF{}", hex(f)), format!("ATCM{}", hex(m))]
        };
        let heard = self
            .ok_commands(&wide.iter().map(String::as_str).collect::<Vec<_>>())
            .and_then(|()| self.request_lines(data));
        // back to automatic receive filtering; a failure here is put right by the next request, which sets its own filter
        // (ATCRA with its answer ID, or ATCRA alone before a broadcast)
        let back: &[&str] = if self.stn.is_some() {
            &["STFCP"]
        } else {
            &["ATCRA"]
        };
        let _ = self.ok_commands(back);
        match heard {
            Ok(lines) => Ok(Some(probe_heard(&lines, self.protocol))),
            Err(ObdError::NoData) => Ok(Some(Vec::new())),
            Err(ObdError::Adapter(why)) => {
                self.no_wide = Some(format!(
                    "the adapter would not listen to every answer ID ({why}), so each probe listens at the guessed one"
                ));
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }

    /// Whether a request of `data` can go to `tx`, answered from `rx`, on this vehicle and adapter: (29-bit, more than one
    /// frame), or why not.
    fn sendable(&self, tx: u32, rx: u32, data: &[u8]) -> Result<(bool, bool), ObdError> {
        if tx > 0x1FFF_FFFF || rx > 0x1FFF_FFFF || (tx > 0x7FF) != (rx > 0x7FF) {
            return Err(ObdError::Adapter(format!(
                "{tx:X}/{rx:X} are not both 11-bit or both 29-bit CAN IDs"
            )));
        }
        let (wide, mut reach) = (tx > 0x7FF, self.reach());
        if self.want_bus == Bus::Can29 {
            // switched for a 29-bit module (`at_module`): the adapter is on protocol 7 now
            (reach.can11, reach.can29) = (false, true);
        }
        if (!wide && !reach.can11) || (wide && !reach.can29) {
            return Err(ObdError::Adapter(format!(
                "talking to the module at {tx:X} needs {}-bit CAN; this vehicle uses {}",
                if wide { 29 } else { 11 },
                self.protocol.describe()
            )));
        }
        if wide && self.want_bus == Bus::MsCan {
            return Err(ObdError::Adapter(
                "on the medium-speed CAN Icarus asks on 11-bit IDs only".into(),
            ));
        }
        // a single frame carries 7 bytes (6 behind a gateway); longer requests go as several frames, which only an STN
        // chip's STPX sends
        let long = data.len() > if self.want_ext.is_some() { 6 } else { 7 };
        if long && (self.stn.is_none() || self.want_ext.is_some()) {
            return Err(ObdError::Adapter(format!(
                "a request of {} bytes needs several CAN frames, which {}",
                data.len(),
                if self.stn.is_none() {
                    "only an adapter with an STN chip (an OBDLink, with STPX) sends; this ELM327 sends one frame"
                } else {
                    "Icarus does not send to a module behind a gateway"
                }
            )));
        }
        Ok((wide, long))
    }

    fn request_to_inner(&mut self, tx: u32, rx: u32, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        self.read_only_check(data)?;
        let (wide, long) = self.sendable(tx, rx, data)?;
        self.bus_to(self.want_bus)?;
        self.format_frames()?;
        self.ext_to(self.want_ext.zip(answer_ext(tx, self.want_ext)))?;
        if self.target != Some((tx, rx)) {
            let cmds = header_commands(Some((tx, rx)), wide, self.want_ext);
            // unknown until all are taken: a header switch refused halfway (ATSH701 taken, ATCRA709 not) must not leave the
            // old target named, or the next request to it would skip its header and go to the new module
            self.target = Some(UNKNOWN_TARGET);
            self.ok_commands(&cmds.iter().map(String::as_str).collect::<Vec<_>>())?;
            self.target = Some((tx, rx));
        }
        if long {
            let cmd = stn_long_request(tx, data);
            let lines = self.command(&cmd, Duration::from_secs(5))?;
            check_errors(&lines)?;
            return parse_lines(&lines, self.protocol);
        }
        match self.want_ext {
            None => self.send_request(data),
            Some(a) => self.request_behind(tx, a, data),
        }
    }

    /// A request to the module with the address byte `a` behind a gateway. It answers late, so the adapter waits long
    /// (`ext_commands`), and after an answer as long again for more of it: 0.75 s a read on my truck, in which a recording
    /// reads nothing else. So a data read (21, 22) that was answered on this connection goes out the next time with the
    /// number of frames that answer took as its response count (as `Count`'s), and the adapter is done once they are in.
    /// An answer that no longer adds up, or is not to this request, takes the count back, so the next read goes without
    /// one; `COUNT_MISSES` in a row that failed with it (an adapter that does not know it) end it for the connection.
    fn request_behind(&mut self, tx: u32, a: u8, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        let key = (tx, Some(a), data.to_vec());
        let count = self
            .behind
            .remove(&key)
            .filter(|_| self.behind_misses < COUNT_MISSES);
        let r = self.request_lines_counted(data, count).and_then(|l| {
            let first = answer_ext(tx, Some(a)).unwrap_or(a);
            parse_lines_ext(&strip_ext(&l, first, self.protocol), self.protocol)
        });
        match &r {
            Ok(answers) => {
                if count.is_some() {
                    self.behind_misses = 0;
                }
                let read = matches!(data.first(), Some(0x21 | 0x22));
                if let ([one], [service, ident @ ..]) = (answers.as_slice(), data) {
                    let echoed = one
                        .data
                        .strip_prefix(&[service.wrapping_add(0x40)])
                        .is_some_and(|d| d.starts_with(ident));
                    let frames = frames_behind(one.data.len());
                    if read && echoed && frames <= 15 {
                        self.behind.insert(key, frames as u8);
                    }
                }
            }
            // silence is the module's doing, not the count's
            Err(ObdError::NoData) => {
                if let Some(n) = count {
                    self.behind.insert(key, n);
                }
            }
            Err(_) if count.is_some() => self.behind_misses += 1,
            Err(_) => {}
        }
        r
    }

    /// Sets the extended address byte for the requests `request_to` sends from now on (None: normal addressing). Kept
    /// until changed; broadcasts always go without one. `uds::at` sets it for one module's requests and puts it back.
    pub fn set_ext(&mut self, ext: Option<u8>) {
        self.want_ext = ext;
    }

    /// Puts the adapter's extended addressing where a request needs it (`ext_commands`).
    fn ext_to(&mut self, want: Option<(u8, u8)>) -> Result<(), ObdError> {
        if self.ext != Some(want) {
            // unknown until it is taken (as the header)
            self.ext = None;
            let cmds = ext_commands(want);
            self.ok_commands(&[&cmds[0]])?;
            // an adapter that takes the address byte but not the rest is asked all the same: it may need none of it
            for c in &cmds[1..] {
                self.command(c, Duration::from_secs(2))?;
            }
            // flow control carries the address byte too: said again with the header
            self.target = Some(UNKNOWN_TARGET);
            self.ext = Some(want);
        }
        Ok(())
    }

    /// Lets this connection's bus watches acknowledge the frames they see (`ATCSM0`, and `STCMM1` on an STN chip), so that on a
    /// bench the ECM's own frames are acknowledged and it does not sit error-passive (ICA-198; the ELM327 data sheet says
    /// turning silent monitoring off is sometimes preferred for bench testing). Refused unless this run is a bench session
    /// (`bench::on`, `--bench LABEL`) and the port is the simulator's bench ECM alone on its bus (`Port::bench_ecu`): a truck
    /// watch is always silent, and on any adapter that may reach a vehicle this is refused, nothing sent.
    pub fn acknowledge_on_bench(&mut self) -> Result<(), ObdError> {
        if !crate::bench::on() {
            return Err(ObdError::ReadOnly(
                "a watch that acknowledges frames is for a bench session only (--bench LABEL): watches stay silent".into(),
            ));
        }
        if !self.port.bench_ecu() {
            return Err(ObdError::ReadOnly(
                "a watch that acknowledges frames goes only to a bench ECM on its own bus, never to an adapter that may be on a vehicle: this watch stays silent".into(),
            ));
        }
        self.bench_ack = true;
        Ok(())
    }

    /// Watches every frame on the bus (STMA on an STN chip, else ATMA), handing each line to `each` until it returns false or
    /// the adapter stops by itself (its buffer full, for one). Returns how it ended. Nothing is sent onto the bus.
    ///
    /// Settings change for the watch, and auto-formatting is put back afterwards:
    /// - `ATCSM1`, silent monitoring: the adapter neither acknowledges frames nor sends anything while it watches. It is the
    ///   default on ELM327 v1.4 and later and on STN chips (OBDLink), and nothing in Icarus turns it off; it is said again
    ///   so a setting left by another program cannot make the adapter take part in the bus. An adapter that does not know
    ///   the command (an ELM327 before v1.4, many clones) may acknowledge frames while it watches, so Icarus does not watch
    ///   through it.
    /// - `STCMM0`, on an STN chip only: the STN's own CAN monitoring mode, receive-only (1 would make it a normal node that
    ///   acknowledges frames). STMA is the STN's monitor command, and it is not certain that `ATCSM1` alone governs it, so
    ///   both are said, and both must answer OK before anything is watched.
    /// - `ATCAF0`, CAN auto-formatting off: with it on, the adapter reads every frame as an ISO-TP message and cuts any
    ///   whose first byte is 01-07 to that length, so most of the bus's ordinary frames (an engine-speed frame "2C4 03 1A
    ///   F8 00 1C 00 00 00") lost their last bytes. Off, each frame shows whole. It goes back on (`ATCAF1`) when the watch
    ///   ends, and, if that fails, before the next request, since requests need it.
    ///
    /// - On a USB cable (`Port::wired`, with a speed that can change: `Port::speed`; never Bluetooth, `/dev/rfcomm0`
    ///   included, or Wi-Fi), the line is sped up
    ///   for the watch (`raise_speed`: `STBR` on an STN, `ATBRD` on an ELM327, by the adapter's own handshake) and put
    ///   back as soon as it ends, so a busy bus does not fill the adapter's buffer (ICA-213); an adapter that refuses or
    ///   does not confirm is watched at the speed it was at. The result says the speed watched at when it changed.
    ///
    /// An OK to `ATCSM1` or `STCMM0` proves only that the adapter accepted the command, not that it obeys it: a clone that
    /// answers OK to everything can still acknowledge frames while it watches.
    ///
    /// Only the adapter refusing `ATCSM1` or `STCMM0` is reported as an adapter that cannot stay silent; a timeout or a lost
    /// link comes back as itself. If the watch went well but `ATCAF1` failed, the watch's result comes back, saying that
    /// auto-formatting goes back on before the next request (it stays pending until it does).
    pub fn monitor(&mut self, each: impl FnMut(&str) -> bool) -> Result<String, ObdError> {
        self.monitor_ids(None, each)
    }

    /// `monitor`, the adapter passing only IDs that match `only` (filter, mask) when given: `(0x700, 0x700)` keeps the
    /// diagnostic messages (700-7FF), what another tool asks and the modules answer, when the whole bus is more than the
    /// adapter's serial link carries (it stops with BUFFER FULL). The filter goes back to automatic afterwards (ATCRA).
    pub fn monitor_ids(
        &mut self,
        only: Option<(u32, u32)>,
        each: impl FnMut(&str) -> bool,
    ) -> Result<String, ObdError> {
        self.bus_to(Bus::Main)?;
        self.point_at_everyone()?;
        // silent, unless a bench session on the bench ECM asked for the adapter to take part (`acknowledge_on_bench`), which
        // `bench_ack` records only after both checks passed; they are asked again here, so nothing but them can lead to ATCSM0
        let ack = self.bench_ack && crate::bench::on() && self.port.bench_ecu();
        let silent: &[&str] = match (self.stn.is_some(), ack) {
            (true, false) => &["ATCSM1", "STCMM0"],
            (false, false) => &["ATCSM1"],
            (true, true) => &["ATCSM0", "STCMM1"],
            (false, true) => &["ATCSM0"],
        };
        self.ok_commands(silent).map_err(|e| match e {
            ObdError::Adapter(why) => ObdError::Adapter(format!(
                "this adapter cannot promise to stay silent on the bus while it watches ({why}); \
                 an ELM327 v1.4 or later, or an OBDLink, can"
            )),
            other => other,
        })?;
        self.raw_frames = true;
        // the STN's own monitor (STMA) follows its pass filters (STFAP), not the ELM's ATCF/ATCM: with those only, an OBDLink
        // EX watched the whole bus and stopped with BUFFER FULL (the truck, 2026-11-22)
        let stn = self.stn.is_some();
        let filter: Vec<String> = match only {
            None => vec![],
            Some((f, m)) if stn => vec!["STFCP".into(), format!("STFAP {f:03X},{m:03X}")],
            Some((f, m)) => vec![format!("ATCF{f:03X}"), format!("ATCM{m:03X}")],
        };
        let filter: Vec<&str> = filter.iter().map(String::as_str).collect();
        // the serial link sped up for the watch (ICA-213), and put back as soon as it ends
        let mut raised = None;
        let watched = self
            .ok_commands(&["ATCAF0"])
            .and_then(|()| self.ok_commands(&filter))
            .and_then(|()| {
                raised = self.raise_speed()?;
                self.watch(only.is_some(), each)
            });
        let watched = match raised {
            None => watched,
            Some((from, to)) => {
                let back = self.switch_speed(from);
                let watched = watched.map_err(|e| match &back {
                    Ok(true) => e,
                    Ok(false) => ObdError::Adapter(format!(
                        "{e}; the adapter is still at {to} baud, not {from} (it goes back when it is unplugged from \
                         the OBD port for a few seconds; Icarus also finds it there next time)"
                    )),
                    Err(b) => ObdError::Adapter(format!(
                        "{e}; the adapter may still be at {to} baud, not {from} ({b}): unplug it from the OBD port for a \
                         few seconds"
                    )),
                });
                watched.map(|how| match back {
                    Ok(true) => format!(
                        "{how}; watched at {to} baud, the adapter's serial link back at {from} afterwards"
                    ),
                    Ok(false) => format!(
                        "{how}; watched at {to} baud, and the adapter's serial link did not go back to {from} (it stays \
                         at {to} until the adapter is unplugged from the OBD port; Icarus also finds it there next time)"
                    ),
                    Err(e) => format!("{how}; watched at {to} baud, and then {e}"),
                })
            }
        };
        if only.is_some() {
            // back to no filter (STN) or automatic receive filtering; the next request sets its own (ATCRA with its address)
            let _ = self.ok_commands(if stn { &["STFCP"] } else { &["ATCRA"] });
        }
        // put back whatever happened to the watch; on failure `raw_frames` stays set and the next request tries again
        match (watched, self.format_frames()) {
            (Err(e), _) => Err(e),
            (Ok(how), Ok(())) => Ok(how),
            (Ok(how), Err(e)) => Ok(format!(
                "{how}; CAN auto-formatting could not be turned back on yet ({e}), so it goes back on before the next request"
            )),
        }
    }

    /// Speeds the adapter's serial link up for a watch (ICA-213: an OBDLink EX watching the truck's whole bus at 115200
    /// stopped with BUFFER FULL after about 200 frames), when the port is a serial line whose speed can change and the
    /// speed it runs at now can be asked back afterwards. The speeds `WATCH_SPEEDS` names are tried fastest first, each
    /// with the adapter's own handshake (`switch_speed`); Some((the speed before, the one now)) when one took, None when
    /// none did (a clone that does not know the command answers `?`, and the watch goes on at the speed it was at).
    fn raise_speed(&mut self) -> Result<Option<(u32, u32)>, ObdError> {
        let Some(from) = self.port.speed().filter(|_| self.port.wired()) else {
            return Ok(None);
        };
        if self.speed_command(from).is_none() {
            return Ok(None);
        }
        let speeds: &[u32] = if self.stn.is_some() {
            &WATCH_SPEEDS.stn
        } else {
            &WATCH_SPEEDS.elm
        };
        for &to in speeds.iter().filter(|&&s| s > from) {
            if self.switch_speed(to)? {
                return Ok(Some((from, to)));
            }
        }
        Ok(None)
    }

    /// The command that asks this adapter to change its serial speed to `baud` by its handshake, or None when it cannot be
    /// said: an STN's `STBR` takes the speed itself in decimal; an ELM327's `ATBRD hh` a divisor, the speed being
    /// 4000 kbps / hh (hh 01-FF), so only a speed that comes within 3% of one is said (38400 is hh 68, 115200 hh 23:
    /// 114.3 kbps, 500000 hh 08).
    fn speed_command(&self, baud: u32) -> Option<String> {
        if baud == 0 {
            return None;
        }
        if self.stn.is_some() {
            return Some(format!("STBR {baud}"));
        }
        let div = (4_000_000 + baud / 2) / baud;
        if !(1..=0xFF).contains(&div) {
            return None;
        }
        let made = 4_000_000 / div;
        (made.abs_diff(baud) * 100 <= baud * 3).then(|| format!("ATBRD {div:02X}"))
    }

    /// Changes the adapter's serial speed, and this computer's side of the line with it, to `to`, by the handshake the
    /// ELM327 datasheet gives for `AT BRD` ("Using Higher RS232 Baud Rates") and the STN reference gives `STBR` the same:
    /// the adapter answers OK at the old speed (no prompt after it), switches, and after its wait (75 ms unless
    /// `ATBRT`/`STBRT` says otherwise) sends its ID (`ATI`'s string; an STN's `STI` string) at the new speed; when a
    /// carriage return comes back at the new speed in that wait it answers OK and stays there, and otherwise goes back to
    /// the old speed by itself. Ok(true) when both sides now run at `to`; Ok(false) when the adapter refused (`?`: a clone
    /// that does not know the command, or a speed it cannot make) or did not confirm, both sides at the old speed again;
    /// an error only when the adapter answers at neither speed.
    ///
    /// Only on a cable (`Port::wired`: a USB serial port): a serial line to a Bluetooth adapter (`/dev/rfcomm0`, the MX+)
    /// or a pty standing in for a Wi-Fi one has a speed that carries nothing, and the adapter's own serial link there
    /// goes to its radio, so it is never asked.
    fn switch_speed(&mut self, to: u32) -> Result<bool, ObdError> {
        if !self.port.wired() {
            return Ok(false);
        }
        let (Some(from), Some(cmd)) = (self.port.speed(), self.speed_command(to)) else {
            return Ok(false);
        };
        let id = self.stn.clone().unwrap_or_else(|| self.id.clone());
        if id.is_empty() {
            // nothing to know the adapter's answer at the new speed by
            return Ok(false);
        }
        self.drain_left_over()?;
        self.port.send(format!("{cmd}\r").as_bytes())?;
        let (said, _) = self.read_until(Duration::from_secs(2), |t| {
            has(t, b"OK\r") || t.contains(&b'>')
        })?;
        if !has(&said, b"OK\r") && said.contains(&b'>') {
            return Ok(false);
        }
        if has(&said, b"OK\r") {
            self.port.set_speed(to)?;
            let (seen, _) = self.read_until(Duration::from_millis(500), |t| {
                find(t, id.as_bytes()).is_some_and(|i| t[i..].contains(&b'\r'))
            })?;
            if has(&seen, id.as_bytes()) {
                self.port.send(b"\r")?;
                let (ok, _) = self.read_until(Duration::from_millis(500), |t| t.contains(&b'>'))?;
                if has(&ok, b"OK") {
                    return Ok(true);
                }
            }
        }
        self.find_speed(from, to)
    }

    /// Where the adapter is after a speed change it did not confirm: at `from` again (it goes back by itself once its
    /// wait has passed), or at `to` after all (it took the change but its OK was lost). Asked with `ATI`, which only the
    /// adapter answers; Ok(true) when it is at `to`. This computer's side is left at the speed that answered.
    fn find_speed(&mut self, from: u32, to: u32) -> Result<bool, ObdError> {
        self.port.set_speed(from)?;
        // past the adapter's own wait (75 ms, twice, by default), so it has gone back
        std::thread::sleep(Duration::from_millis(250));
        for speed in [from, to] {
            self.port.set_speed(speed)?;
            // twice: the first may only end a handshake still waiting, its characters taken for a wrong carriage return
            for _ in 0..2 {
                match self.command("ATI", Duration::from_secs(1)) {
                    Ok(lines) if lines.iter().any(|l| l.contains("ELM")) => return Ok(speed == to),
                    Ok(_) | Err(ObdError::Timeout(_)) => {}
                    Err(e) => return Err(e),
                }
            }
        }
        self.port.set_speed(from)?;
        Err(ObdError::Adapter(format!(
            "the adapter stopped answering while its serial speed was changed from {from} to {to} baud: unplug it and plug \
             it back in"
        )))
    }

    /// The adapter's bytes until `done` says what came is complete (true), or `limit` passed (false).
    fn read_until(
        &mut self,
        limit: Duration,
        done: impl Fn(&[u8]) -> bool,
    ) -> Result<(Vec<u8>, bool), ObdError> {
        let deadline = Instant::now() + limit;
        let mut text = Vec::new();
        let mut buf = [0u8; 256];
        loop {
            if done(&text) {
                return Ok((text, true));
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok((text, false));
            }
            let n = self
                .port
                .recv(&mut buf, left.min(Duration::from_millis(50)))?;
            text.extend_from_slice(&buf[..n]);
        }
    }

    /// Turns CAN auto-formatting back on after a watch (`ATCAF1`), when it is off.
    fn format_frames(&mut self) -> Result<(), ObdError> {
        if self.raw_frames {
            self.ok_commands(&["ATCAF1"])?;
            self.raw_frames = false;
        }
        Ok(())
    }

    /// Monitor mode itself: the command, then lines until `each` says stop or the adapter stops by itself. The only byte
    /// sent after the command is the one that ends monitoring, which the adapter does not put on the bus.
    /// `filtered`: an STN watches with STM, which follows its pass filters; its STMA shows everything whatever they say (the
    /// truck, 2026-11-22: with STMA the filter changed nothing). An ELM327's ATMA follows ATCF/ATCM.
    fn watch(
        &mut self,
        filtered: bool,
        mut each: impl FnMut(&str) -> bool,
    ) -> Result<String, ObdError> {
        let cmd = match (self.stn.is_some(), filtered) {
            (true, true) => "STM",
            (true, false) => "STMA",
            (false, _) => "ATMA",
        };
        self.drain_left_over()?;
        self.port.send(format!("{cmd}\r").as_bytes())?;
        let mut buf: Vec<u8> = Vec::new();
        let mut tmp = [0u8; 2048];
        let mut last = String::new();
        loop {
            let n = self.port.recv(&mut tmp, Duration::from_millis(100))?;
            buf.extend_from_slice(&tmp[..n]);
            if n == 0 && !each("") {
                break;
            }
            while let Some(i) = buf.iter().position(|b| *b == b'\r' || *b == b'>') {
                let prompt = buf[i] == b'>';
                let line = String::from_utf8_lossy(&buf[..i]).trim().to_string();
                buf.drain(..=i);
                if prompt {
                    return Ok(format!(
                        "the adapter stopped by itself{}",
                        if last.is_empty() {
                            String::new()
                        } else {
                            format!(" ({last})")
                        }
                    ));
                }
                if line.is_empty() || line.eq_ignore_ascii_case(cmd) {
                    continue;
                }
                last = line.clone();
                if !each(&line) {
                    // any character ends monitoring; then the prompt comes back
                    self.port.send(b"\r")?;
                    let deadline = Instant::now() + Duration::from_secs(3);
                    while Instant::now() < deadline {
                        let n = self.port.recv(&mut tmp, Duration::from_millis(100))?;
                        if tmp[..n].contains(&b'>') {
                            break;
                        }
                    }
                    return Ok("stopped".into());
                }
            }
        }
        self.port.send(b"\r")?;
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            let n = self.port.recv(&mut tmp, Duration::from_millis(100))?;
            if tmp[..n].contains(&b'>') {
                break;
            }
        }
        Ok("stopped".into())
    }

    /// One of `ssm::kline_read`'s requests to a Subaru's engine computer (address 10) on the K-line, and the data of its
    /// answer (ICA-284): 4800 baud, no wake-up of any kind and no idle messages, `80 10 F0`, the length, the data and a
    /// checksum the adapter adds. The caller has made sure the vehicle is a Subaru (`ssm::computer`).
    ///
    /// UNVERIFIED ON HARDWARE: the commands are the ELM327 data sheet's (`IB 48`, `BI`, `SW 00`, `SR`, `AL`), tested only
    /// against the simulated adapter.
    pub fn ssm_kline(&mut self, data: &[u8]) -> Result<Vec<u8>, ObdError> {
        if !crate::ssm::kline_read(data) {
            return Err(ObdError::ReadOnly(
                "not one of the reads Icarus sends a Subaru over the K-line".into(),
            ));
        }
        if !self.ssm_line {
            self.bus_to(Bus::Main)?;
            // set first: whatever of it was taken is undone by the next request, also when a command is refused halfway
            self.ssm_line = true;
            self.protocol_close_and("ATTP3")?;
            self.ok_commands(&["ATIB48", "ATSW00", "ATBI", "ATAL", "ATSH8010F0", "ATSRF0"])?;
        }
        let framed = [&[data.len() as u8][..], data].concat();
        let lines = self.request_lines(&framed)?;
        lines
            .iter()
            .find_map(|l| ssm_answer(l))
            .ok_or_else(|| ObdError::Garbled(lines.join(" ")))
    }

    /// Puts the adapter back from Subaru's K-line to the vehicle's own OBD-II protocol, as it was.
    pub fn leave_ssm_line(&mut self) -> Result<(), ObdError> {
        if !self.ssm_line {
            return Ok(());
        }
        self.target = Some(UNKNOWN_TARGET);
        self.ok_commands(&["ATIB10", "ATSW92", "ATNL", "ATAR"])?;
        // a tried protocol, never a stored one (`TRY_CAN29`)
        let own = self.protocol;
        self.protocol_close_and(&format!("ATTP{:X}", own.number()))?;
        // the header OBD-II's requests carry off CAN; on CAN each request says its own again
        match own {
            Protocol::Iso9141 => self.ok_commands(&["ATSH686AF1"])?,
            Protocol::Kwp5Baud | Protocol::KwpFast => self.ok_commands(&["ATSHC233F1"])?,
            _ => {}
        }
        self.ssm_line = false;
        Ok(())
    }

    fn ok_commands(&mut self, cmds: &[&str]) -> Result<(), ObdError> {
        for c in cmds {
            let r = self.command(c, Duration::from_secs(2))?;
            if !r.iter().any(|l| l == "OK") {
                return Err(ObdError::Adapter(format!("{c} gave {r:?}")));
            }
        }
        Ok(())
    }

    fn send_request(&mut self, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        let lines = self.request_lines(data)?;
        parse_lines(&lines, self.protocol)
    }

    fn request_lines(&mut self, data: &[u8]) -> Result<Vec<String>, ObdError> {
        self.request_lines_counted(data, None)
    }

    /// `request_lines`, with the response-count digit (1 to F) after the request's bytes when given.
    fn request_lines_counted(
        &mut self,
        data: &[u8],
        count: Option<u8>,
    ) -> Result<Vec<String>, ObdError> {
        let mut hex: String = data.iter().map(|b| format!("{b:02X}")).collect();
        if let Some(n) = count.filter(|n| (1..=15).contains(n)) {
            hex.push_str(&format!("{n:X}"));
        }
        let lines = self.raw_request(&hex, Duration::from_secs(5))?;
        check_errors(&lines)?;
        Ok(lines)
    }
}

/// The data of an engine computer's SSM message on the K-line (`80 F0 10`, the length, the data, the checksum), if `line` is
/// one, whole.
fn ssm_answer(line: &str) -> Option<Vec<u8>> {
    let hex: Vec<u8> = line.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let bytes = hex
        .chunks(2)
        .map(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok())
        .collect::<Option<Vec<u8>>>()?;
    let (sum, rest) = bytes.split_last()?;
    match rest {
        [0x80, 0xF0, 0x10, len, data @ ..]
            if *len as usize == data.len()
                && *sum == rest.iter().fold(0u8, |s, b| s.wrapping_add(*b)) =>
        {
            Some(data.to_vec())
        }
        _ => None,
    }
}

/// Where `part` starts in `text`.
fn find(text: &[u8], part: &[u8]) -> Option<usize> {
    if part.is_empty() {
        return Some(0);
    }
    text.windows(part.len()).position(|w| w == part)
}

fn has(text: &[u8], part: &[u8]) -> bool {
    find(text, part).is_some()
}

/// The serial speeds a watch asks the adapter for (`Elm::raise_speed`), fastest first.
pub struct WatchSpeeds {
    /// An STN chip (an OBDLink): `STBR` takes these. The STN21xx/STN22xx datasheet gives its UART up to 8 Mbps
    /// (theoretical); the OBDLink EX and SX reach the computer through an FTDI FT231X, which makes 3,000,000 / (n + k/8)
    /// baud (n from 2, k 0-7) and 2 Mbaud as a special case (FTDI's FT231X datasheet and application note AN232B-05), so
    /// these three come out exact on both sides.
    pub stn: [u32; 3],
    /// A plain ELM327: `ATBRD 08`. The ELM327 datasheet's revision history says v1.2, which brought `AT BRD`, made the
    /// serial speed adjustable to 500 kbps, and no more is asked of an ELM327 or a clone; one that does not know the
    /// command answers `?`.
    pub elm: [u32; 1],
}

/// UNVERIFIED ON HARDWARE: the speed change follows the OBDLink Family Reference and Programming Manual (`STBR`, which
/// "operates identically to ATBRD" with the speed in decimal, `?` for one it cannot make within 3%, and the STI string as
/// its ID) and the ELM327 datasheet (`AT BRD`'s handshake), tested only against the simulated adapter.
pub const WATCH_SPEEDS: WatchSpeeds = WatchSpeeds {
    stn: [2_000_000, 1_000_000, 500_000],
    elm: [500_000],
};

/// Protocol 7, ISO 15765-4 CAN at 29-bit IDs and 500 kbit/s, tried (never set: `ATSP7` would write it into the adapter's
/// memory as its default) to reach a 29-bit module on a vehicle whose OBD-II runs on protocol 6 (ICA-64); the way back
/// is `STN_UNVERIFIED.main_bus`, `ATTP6`. With the adapter's memory function on, protocol 7 found valid by a module's
/// answer may be stored as the default all the same (ICA-238, `MEMORY_COMMANDS`). The way back (`ATTP6`) only tries 6
/// and stores it once a vehicle answers on it, so a session that ends right after the module's answer can leave 7 stored
/// until the next one does; this is no worse than the way back of the medium-speed CAN.
const TRY_CAN29: &str = "ATTP7";

/// The adapter's header and filters are not known (after a switch of bus): any request says them again.
const UNKNOWN_TARGET: (u32, u32) = (u32::MAX, u32::MAX);

/// A sweep's probe listens through these receive filters (filter, mask: an ID passes when its bits under the mask equal
/// the filter's): 11-bit IDs 700-7FF, where diagnostic answers are, and on 29-bit CAN 18DAF1xx, every module's answer
/// to the tester at F1 (ISO 15765-4's normal fixed addressing).
pub const WIDE11: (u32, u32) = (0x700, 0x700);
pub const WIDE29: (u32, u32) = (0x18DA_F100, 0x1FFF_FF00);

/// The STN-only commands Icarus sends (an OBDLink's STN chip; a plain ELM327 is never sent them), and the ELM327 command
/// that goes back from them.
pub struct StnCommands {
    /// Switches to Ford's medium-speed CAN: ISO 15765, 11-bit IDs, 125 kbit/s, on OBD pins 3 and 11 (`STP 53`).
    pub ms_can: &'static str,
    /// Back to the vehicle's own OBD-II protocol on pins 6 and 14: ISO 15765-4 CAN, 11-bit, 500 kbit/s (`ATTP 6`, the
    /// ELM327's own command, which the STN takes: the protocol tried, with no write of its own as `ATSP 6` would make at
    /// every switch; with the adapter's memory function on, protocol 6 found valid is stored as its default all the
    /// same, `MEMORY_COMMANDS`). Switching to MS-CAN is offered only on that protocol.
    pub main_bus: &'static str,
    /// One request longer than a CAN frame, which the STN sends as ISO-TP frames itself: the header, the data, one answer
    /// expected (`STPX`). `{H}` and `{D}` are the header's and the data's hex digits.
    pub long_request: &'static str,
}

/// UNVERIFIED ON HARDWARE: these are the STN11xx/STN22xx family reference's commands as I understand them (STP 53 for the
/// MS-CAN on an OBDLink MX+ or EX, STPX for long messages), tested only against the simulated adapter. Until each has been
/// seen to work on a real OBDLink, a scan's "no answer" from a medium-speed module, or a refused long request, may be this
/// table's fault rather than the vehicle's. Everything Icarus sends to switch buses or send long requests is here.
pub const STN_UNVERIFIED: StnCommands = StnCommands {
    ms_can: "STP53",
    main_bus: "ATTP6",
    long_request: "STPX H:{H},D:{D},R:1",
};

/// The `STPX` command for one long request to `tx`.
pub fn stn_long_request(tx: u32, data: &[u8]) -> String {
    let header = if tx > 0x7FF {
        format!("{tx:08X}")
    } else {
        format!("{tx:03X}")
    };
    let hex: String = data.iter().map(|b| format!("{b:02X}")).collect();
    STN_UNVERIFIED
        .long_request
        .replace("{H}", &header)
        .replace("{D}", &hex)
}

/// The commands that point the adapter at one module, `Some((tx, rx))`, or back at every module (OBD's broadcast), for
/// 11-bit or 29-bit (`can29`) CAN. One module: the header requests go out under (`ATSH`), the only answer ID shown
/// (`ATCRA`), and flow control for long answers sent to `tx` (`ATFCSH`, `ATFCSD300000`: go on, no pause; `ATFCSM1`: these
/// settings, not the adapter's own guess). On 29-bit CAN, `ATSH` takes the header's lower three bytes and `ATCP` its top
/// one, the priority (18 in 18DAxxF1); the broadcast is 18DB33F1. For a module behind a gateway (`ext`) the flow control's
/// data begins with its address byte, as every frame to it does.
pub fn header_commands(target: Option<(u32, u32)>, can29: bool, ext: Option<u8>) -> Vec<String> {
    let v = |s: &[&str]| s.iter().map(|c| c.to_string()).collect::<Vec<_>>();
    let flow = format!(
        "ATFCSD{}300000",
        ext.map(|a| format!("{a:02X}")).unwrap_or_default()
    );
    match (target, can29) {
        (None, false) => v(&["ATSH7DF", "ATCRA", "ATFCSM0"]),
        (None, true) => v(&["ATCP18", "ATSHDB33F1", "ATCRA", "ATFCSM0"]),
        (Some((tx, rx)), false) => vec![
            format!("ATSH{tx:03X}"),
            format!("ATCRA{rx:03X}"),
            format!("ATFCSH{tx:03X}"),
            flow,
            "ATFCSM1".into(),
        ],
        (Some((tx, rx)), true) => vec![
            format!("ATCP{:02X}", (tx >> 24) & 0x1F),
            format!("ATSH{:06X}", tx & 0xFF_FFFF),
            format!("ATCRA{rx:08X}"),
            format!("ATFCSH{tx:08X}"),
            flow,
            "ATFCSM1".into(),
        ],
    }
}

/// The commands that set the adapter for a module behind a gateway (`want`: its address byte, and the one
/// its answers begin with, `answer_ext`), or back:
/// - `ATCEA hh`, extended addressing: the byte goes first in each frame the adapter sends;
/// - `ATTA hh`, the tester address: with extended addressing on, the adapter passes on only the frames that have this byte
///   first (the ELM327 data sheet, under CEA), F1 unless said. Toyota's modules put their own address there, so without
///   this every answer they gave was dropped (seen on my truck with an OBDLink EX, 2026-12-23: ICA-268, A2); BMW's put
///   the tester's there (F1);
/// - `ATST96` with `ATAT0`, a wait of up to 0.6 s: my truck's tire module takes 0.11 to 0.24 s to answer, the adapter gives
///   up after 0.2 s at most by itself, and sooner once the engine has answered in 0.05 s.
fn ext_commands(want: Option<(u8, u8)>) -> Vec<String> {
    match want {
        Some((a, first)) => vec![
            format!("ATCEA{a:02X}"),
            format!("ATTA{first:02X}"),
            "ATST96".into(),
            "ATAT0".into(),
        ],
        // ATST00: the adapter's own wait again
        None => vec![
            "ATCEA".into(),
            "ATTAF1".into(),
            "ATST00".into(),
            "ATAT1".into(),
        ],
    }
}

/// How many CAN frames an answer of `len` bytes takes behind a gateway, where every frame begins with the module's address
/// byte: up to 6 bytes fit one frame, a longer answer is a first frame of 5 and frames of 6 after it.
fn frames_behind(len: usize) -> usize {
    if len <= 6 {
        1
    } else {
        1 + (len - 5).div_ceil(6)
    }
}

/// Answers from a module behind a gateway carry its address byte first in each frame (Toyota: the same byte the request
/// carried, `758 2A 03 62 ...`). Some adapters strip it, some show it: which, is read from the first frame, whose next byte
/// must be a single or first frame's PCI (0x0_ or 0x1_), and the byte is taken off every frame that has it then.
pub fn strip_ext(lines: &[String], addr: u8, protocol: Protocol) -> Vec<String> {
    let hc = protocol.header_chars();
    let a = format!("{addr:02X}");
    let compact: Vec<String> = lines
        .iter()
        .map(|l| l.chars().filter(|c| !c.is_whitespace()).collect())
        .collect();
    let shown = compact.iter().find(|h| h.len() > hc + 2).is_some_and(|h| {
        h[hc..].starts_with(&a) && matches!(h.as_bytes().get(hc + 2), Some(b'0' | b'1'))
    });
    if !shown {
        return lines.to_vec();
    }
    compact
        .into_iter()
        .map(|h| {
            if h.len() > hc + 2 && h[hc..].starts_with(&a) {
                format!("{}{}", &h[..hc], &h[hc + 2..])
            } else {
                h
            }
        })
        .collect()
}

fn check_errors(lines: &[String]) -> Result<(), ObdError> {
    for l in lines {
        let u = l.to_uppercase();
        if u.contains("NO DATA") {
            return Err(ObdError::NoData);
        }
        if u.contains("UNABLE TO CONNECT") {
            return Err(ObdError::NoConnection(
                "the adapter answers, but no vehicle does".into(),
            ));
        }
        if LINE_ERRORS
            .iter()
            .any(|e| u == *e || (e.len() > 1 && u.contains(e)))
        {
            return Err(ObdError::Adapter(l.clone()));
        }
    }
    if lines.is_empty() {
        return Err(ObdError::NoData);
    }
    Ok(())
}

/// Lines with headers turned into answers: CAN frames put back together per sender, other protocols one answer per line.
/// Any message that does not add up is an error: a request to one module reads live values from these bytes.
pub fn parse_lines(lines: &[String], protocol: Protocol) -> Result<Vec<Answer>, ObdError> {
    let (answers, bad) = parse_each(lines, protocol)?;
    match bad.into_iter().next() {
        Some((_, why)) => Err(ObdError::Garbled(why)),
        None => Ok(answers),
    }
}

/// Every sender's answers, and (sender, why) for each sender left out because its message did not add up.
pub type Parsed = (Vec<Answer>, Vec<(String, String)>);

/// `parse_lines` for a broadcast (7DF), which many modules answer: a sender whose message does not add up is left out and
/// named, with why, in the second part, and every other sender's answer is kept (one module's lost frame does not lose the
/// engine's VIN). An error only when a line cannot be read at all, or no sender's answer adds up.
pub fn parse_broadcast(lines: &[String], protocol: Protocol) -> Result<Parsed, ObdError> {
    let (answers, bad) = parse_each(lines, protocol)?;
    if answers.is_empty() {
        if let Some((_, why)) = bad.first() {
            return Err(ObdError::Garbled(why.clone()));
        }
    }
    Ok((answers, bad))
}

/// Every sender's answers, and (sender, why) for each sender whose message did not add up (its answers left out, in the
/// order the problems were found). Err only for a line that is not a frame at all.
fn parse_each(lines: &[String], protocol: Protocol) -> Result<Parsed, ObdError> {
    parse_sized(lines, protocol, 8)
}

/// `parse_lines` for a module behind a gateway (extended addressing, after `strip_ext`): each frame carries 7 bytes of
/// ISO-TP, its address byte having taken the eighth.
pub fn parse_lines_ext(lines: &[String], protocol: Protocol) -> Result<Vec<Answer>, ObdError> {
    let (answers, bad) = parse_sized(lines, protocol, 7)?;
    match bad.into_iter().next() {
        Some((_, why)) => Err(ObdError::Garbled(why)),
        None => Ok(answers),
    }
}

/// What a sweep's probe heard through the wide filter (`Elm::probe`): every sender's whole message, and for a sender whose
/// message did not add up (another conversation's long message, its frames cut off) the start of it as its first frame
/// gives it, so the scan's guard still sees what kind of message it was (`uds::is_response`). A probe's own answer is one
/// frame. Lines that are not frames at all are nothing heard.
fn probe_heard(lines: &[String], protocol: Protocol) -> Vec<Answer> {
    let Ok((mut answers, bad)) = parse_each(lines, protocol) else {
        return Vec::new();
    };
    let frames = frames_of(lines, protocol).unwrap_or_default();
    for (from, _) in bad {
        let start = frames
            .iter()
            .find(|(h, b)| *h == from && b.len() >= 8 && b[0] >> 4 == 1);
        if let Some((_, b)) = start {
            answers.push(Answer {
                from,
                data: b[2..8].to_vec(),
            });
        }
    }
    answers
}

/// Lines with headers as frames: (header, bytes), or the first line that is not a frame.
fn frames_of(lines: &[String], protocol: Protocol) -> Result<Vec<(String, Vec<u8>)>, ObdError> {
    let hc = protocol.header_chars();
    let mut frames: Vec<(String, Vec<u8>)> = Vec::new();
    for l in lines {
        let hex: String = l.chars().filter(|c| !c.is_whitespace()).collect();
        if hex.len() <= hc
            || !hex.chars().all(|c| c.is_ascii_hexdigit())
            || !(hex.len() - hc).is_multiple_of(2)
        {
            return Err(ObdError::Garbled(l.clone()));
        }
        let bytes = (hc..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();
        frames.push((hex[..hc].to_uppercase(), bytes));
    }
    Ok(frames)
}

/// `parse_each` for frames of `frame` ISO-TP bytes (8 on classic CAN, 7 behind a gateway).
fn parse_sized(lines: &[String], protocol: Protocol, frame: usize) -> Result<Parsed, ObdError> {
    let frames = frames_of(lines, protocol)?;
    let mut bad: Vec<(String, String)> = Vec::new();
    if !protocol.is_can() {
        // header (priority, target, sender) then data then a checksum byte
        let mut out = Vec::new();
        for (h, b) in frames {
            if b.len() < 2 {
                bad.push((h.clone(), h));
            } else {
                out.push(Answer {
                    from: h,
                    data: b[..b.len() - 1].to_vec(),
                });
            }
        }
        let gone: Vec<String> = bad.iter().map(|b| b.0.clone()).collect();
        out.retain(|a| !gone.contains(&a.from));
        return Ok((out, bad));
    }
    // ISO-TP: single frames (0x0L), first frames (0x1L LL) and consecutive frames (0x2N), per sender. A message that does
    // not add up (a frame lost or repeated, one missing at the end, lengths classic CAN cannot carry) is an error for that
    // sender, never a short or wrong answer: live values are read from these bytes.
    struct Message {
        a: Answer,
        len: usize,
        /// The sequence number the next consecutive frame must carry: 1 after the first frame, then 2..15, 0, 1...
        next: u8,
    }
    let mut out: Vec<Message> = Vec::new();
    for (from, b) in frames {
        if bad.iter().any(|x| x.0 == from) {
            continue; // the rest of a sender whose message already did not add up
        }
        let Some(&pci) = b.first() else { continue };
        let open = |out: &Vec<Message>| {
            out.iter()
                .any(|m| m.a.from == from && m.a.data.len() < m.len)
        };
        let problem = match pci >> 4 {
            0 => {
                let len = (pci & 0x0F) as usize;
                if len == 0 || len >= frame || b.len() < 1 + len {
                    Some(format!("{from} single frame of {len} bytes"))
                } else {
                    out.push(Message {
                        a: Answer {
                            from: from.clone(),
                            data: b[1..1 + len].to_vec(),
                        },
                        len,
                        next: 0,
                    });
                    None
                }
            }
            1 => {
                let len = if b.len() >= 2 {
                    (((pci & 0x0F) as usize) << 8) | b[1] as usize
                } else {
                    0
                };
                if b.len() < frame {
                    Some(format!(
                        "{from} first frame without its {} data bytes",
                        frame - 2
                    ))
                } else if len == 0 {
                    Some(format!("{from} message longer than classic ISO-TP carries"))
                } else if len < frame {
                    Some(format!(
                        "{from} first frame of a {len}-byte message (that is a single frame's)"
                    ))
                } else if open(&out) {
                    Some(format!(
                        "{from} started a new message before the last one ended"
                    ))
                } else {
                    out.push(Message {
                        a: Answer {
                            from: from.clone(),
                            data: b[2..frame].to_vec(),
                        },
                        len,
                        next: 1,
                    });
                    None
                }
            }
            2 => match out
                .iter_mut()
                .rev()
                .find(|m| m.a.from == from && m.a.data.len() < m.len)
            {
                None => Some(format!("{from} continued a message that never started")),
                Some(m) => {
                    let seq = pci & 0x0F;
                    if seq != m.next {
                        Some(format!(
                            "{from} frame {seq} came after frame {}: a frame was lost or repeated",
                            (m.next + 15) & 0x0F
                        ))
                    } else {
                        m.next = (m.next + 1) & 0x0F;
                        let take = (m.len - m.a.data.len()).min(b.len() - 1);
                        m.a.data.extend_from_slice(&b[1..1 + take]);
                        None
                    }
                }
            },
            _ => None, // flow control: the adapter's business
        };
        if let Some(why) = problem {
            out.retain(|m| m.a.from != from);
            bad.push((from, why));
        }
    }
    let unfinished: Vec<(String, String)> = out
        .iter()
        .filter(|m| m.a.data.len() < m.len)
        .map(|m| {
            (
                m.a.from.clone(),
                format!(
                    "{} message of {} bytes ended after {}",
                    m.a.from,
                    m.len,
                    m.a.data.len()
                ),
            )
        })
        .collect();
    for (from, why) in unfinished {
        if !bad.iter().any(|b| b.0 == from) {
            out.retain(|m| m.a.from != from);
            bad.push((from, why));
        }
    }
    Ok((
        out.into_iter()
            .map(|mut m| {
                m.a.data.truncate(m.len);
                m.a
            })
            .collect(),
        bad,
    ))
}

#[cfg(test)]
pub(crate) mod tests {
    /// ICA-237: a protocol's number is the one it was made from, so the adapter opened quietly is set up on the one the
    /// connection had; and only an ELM327 or STN adapter is opened that way.
    #[test]
    fn the_protocol_numbers_go_both_ways() {
        use super::Protocol;
        for n in 1..=12u8 {
            assert_eq!(Protocol::from_number(n).number(), n);
        }
        let quiet = super::open_quiet(&crate::port::Target::parse("sim").unwrap(), 6).unwrap();
        assert_eq!(quiet.protocol, Protocol::Can11At500);
        assert!(super::open_quiet(&crate::port::Target::Can("can0".into()), 6).is_err());
    }

    /// ICA-103: what a probe heard through the wide filter keeps the start of a long message whose frames were cut off, as
    /// its first frame gives it, so the scan sees it was an answer; a whole message stays whole, and lines that are not
    /// frames are nothing heard.
    #[test]
    fn a_probe_keeps_the_start_of_a_message_cut_off() {
        use super::{probe_heard, Answer, Protocol};
        let lines: Vec<String> = ["7D6 10 0A 62 F1 90 01 02 03", "7C8 02 7E 00 AA AA AA AA AA"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            probe_heard(&lines, Protocol::Can11At500),
            vec![
                Answer {
                    from: "7C8".into(),
                    data: vec![0x7E, 0x00]
                },
                Answer {
                    from: "7D6".into(),
                    data: vec![0x62, 0xF1, 0x90, 0x01, 0x02, 0x03]
                },
            ]
        );
        assert!(probe_heard(&["SEARCHING".to_string()], Protocol::Can11At500).is_empty());
    }

    /// A serial port at one speed: the simulated car where the adapter answers; elsewhere a garbled reply to each command
    /// (a wrong speed), or bytes that never stop (an adapter left in monitor mode).
    struct AtSpeed {
        car: Option<crate::sim::SimCar>,
        reply: Vec<u8>,
        streams: bool,
    }
    fn at_speed(answers: bool) -> Box<dyn crate::port::Port> {
        Box::new(AtSpeed {
            car: answers.then(crate::sim::SimCar::new),
            reply: vec![],
            streams: false,
        })
    }
    impl crate::port::Port for AtSpeed {
        fn send(&mut self, data: &[u8]) -> io::Result<()> {
            match &mut self.car {
                Some(c) => c.send(data),
                None => {
                    self.reply = b"?\r\r>".to_vec();
                    Ok(())
                }
            }
        }
        fn recv(&mut self, buf: &mut [u8], timeout: Duration) -> io::Result<usize> {
            if let Some(c) = &mut self.car {
                return c.recv(buf, timeout);
            }
            if self.streams {
                buf[..8].copy_from_slice(b"7E8 03 4");
                return Ok(8);
            }
            if self.reply.is_empty() {
                std::thread::sleep(timeout.min(Duration::from_millis(20)));
                return Ok(0);
            }
            let n = self.reply.len().min(buf.len());
            buf[..n].copy_from_slice(&self.reply[..n]);
            self.reply.drain(..n);
            Ok(n)
        }
    }

    /// Whether an adapter is wired is asked of the port it was opened on (`Port::wired`), not of a path: the simulation
    /// is; the same simulated adapter behind a port that cannot tell is not.
    #[test]
    fn wired_is_asked_of_the_open_port() {
        assert!(Elm::connect(Box::new(crate::sim::SimCar::new()))
            .unwrap()
            .wired());
        assert!(!Elm::connect(at_speed(true)).unwrap().wired());
    }

    #[test]
    fn a_port_that_never_goes_quiet_does_not_hold_icarus_up() {
        let t = Instant::now();
        let streaming = Box::new(AtSpeed {
            car: None,
            reply: vec![],
            streams: true,
        });
        assert!(super::Elm::connect(streaming).is_err());
        assert!(t.elapsed() < Duration::from_secs(8), "{:?}", t.elapsed());
    }

    #[test]
    fn a_serial_adapter_is_found_at_another_usual_speed() {
        // an OBDLink EX answers at 115200 only; asked for 38400 first (a bare /dev/ttyUSB0), it is found and said so
        let mut asked = vec![];
        let (elm, note) =
            super::connect_serial("/dev/ttyUSB0", 38_400, super::Search::ObdIi, &mut |b| {
                asked.push(b);
                Ok(at_speed(b == 115_200))
            })
            .unwrap();
        assert_eq!(asked, [38_400, 115_200]);
        assert!(note.unwrap().contains("answered at 115200 baud, not 38400"));
        assert!(!crate::link::Link::adapter(&elm).is_empty());
        // at its own speed: no note, nothing else tried
        let mut asked = vec![];
        let (_, note) =
            super::connect_serial("/dev/ttyUSB0", 115_200, super::Search::ObdIi, &mut |b| {
                asked.push(b);
                Ok(at_speed(b == 115_200))
            })
            .unwrap();
        assert_eq!((asked, note), (vec![115_200], None));
        // nothing answers at any speed (an OBDLink EX off the vehicle): every speed tried, and why it may be silent
        let e = super::connect_serial("/dev/ttyUSB0", 38_400, super::Search::ObdIi, &mut |_| {
            Ok(at_speed(false))
        })
        .err()
        .unwrap();
        assert!(
            e.contains("38400, 115200, 500000, 230400, 9600, 1000000, 2000000")
                && e.contains("power from the vehicle")
                && e.contains("unplug it from the OBD port for a few seconds"),
            "{e}"
        );
        // a port that cannot be opened is said at once
        let e = super::connect_serial("/dev/ttyUSB9", 38_400, super::Search::ObdIi, &mut |_| {
            Err(io::Error::from(io::ErrorKind::NotFound))
        })
        .err()
        .unwrap();
        assert!(e.starts_with("/dev/ttyUSB9:"), "{e}");
    }

    /// One simulated adapter behind every port opened on it, as a cable is: the computer's side set to the speed the port
    /// is opened at, the adapter's kept as it was.
    struct Shared(std::sync::Arc<std::sync::Mutex<crate::sim::SimCar>>);
    impl crate::port::Port for Shared {
        fn send(&mut self, d: &[u8]) -> io::Result<()> {
            self.0.lock().unwrap().send(d)
        }
        fn recv(&mut self, b: &mut [u8], t: Duration) -> io::Result<usize> {
            self.0.lock().unwrap().recv(b, t)
        }
        fn wired(&self) -> bool {
            self.0.lock().unwrap().wired()
        }
        fn speed(&self) -> Option<u32> {
            self.0.lock().unwrap().speed()
        }
        fn set_speed(&mut self, baud: u32) -> io::Result<()> {
            self.0.lock().unwrap().set_speed(baud)
        }
    }

    /// What `connect_serial` gives.
    type Connected = Result<(Elm, Option<String>), String>;

    /// Connects to `car` as `connect_target` does to a serial port given at 115200: (the adapter, the note, both sides'
    /// speeds after).
    fn connect_shared(car: crate::sim::SimCar) -> (Connected, Option<(u32, u32)>) {
        let car = std::sync::Arc::new(std::sync::Mutex::new(car));
        let r = super::connect_serial("/dev/ttyUSB0", 115_200, super::Search::ObdIi, &mut |b| {
            car.lock().unwrap().set_speed(b)?;
            Ok(Box::new(Shared(car.clone())) as Box<dyn crate::port::Port>)
        });
        let speeds = car.lock().unwrap().speeds();
        (r, speeds)
    }

    /// An OBDLink EX a bus watch left at 2 Mbaud (the program killed before it put the speed back) is found at the end of
    /// the search, set up with a warm start (an ATZ would have sent it to 115200 before it answered), and put back at
    /// 115200, where the next program finds it first.
    #[test]
    fn an_adapter_left_at_a_watch_speed_is_found_and_put_back() {
        let (r, speeds) = connect_shared(crate::sim::SimCar::obdlink_ex().left_at(2_000_000));
        let (mut elm, note) = r.unwrap();
        let note = note.unwrap();
        assert!(
            note.contains("answered at 2000000 baud, where a bus watch left it")
                && note.contains("put back at 115200"),
            "{note}"
        );
        assert_eq!(speeds, Some((115_200, 115_200)));
        assert!(elm.measure_voltage().is_some(), "and it answers there");
        // the next connection finds it at once
        let car = crate::sim::SimCar::obdlink_ex();
        let (r, _) = connect_shared(car);
        assert_eq!(r.unwrap().1, None);
    }

    /// An ELM327 a watch left at 500 kbps is found there with a warm start, so ATZ does not move it away while it is being
    /// asked; 500000 being a speed some adapters are set to, it is left there.
    #[test]
    fn an_adapter_left_at_500k_is_found_with_a_warm_start() {
        let car = crate::sim::SimCar::new()
            .on_serial(115_200)
            .knowing_brd()
            .left_at(500_000);
        let (r, speeds) = connect_shared(car);
        let (mut elm, note) = r.unwrap();
        assert!(
            note.unwrap()
                .contains("answered at 500000 baud, not 115200"),
            "the usual note"
        );
        assert_eq!(speeds, Some((500_000, 500_000)));
        assert!(elm.measure_voltage().is_some());
    }

    /// ICA-268 (A2): with extended addressing on, an adapter drops every answer that does not begin with its tester address
    /// (F1 unless said), and it gives up after 0.2 s; the modules behind my truck's gateway put their own address first
    /// and took up to 0.24 s. Both are set for such a module, its address goes in the flow control too, so a long answer
    /// comes whole, and all of it is put back for a module with a request ID of its own.
    #[test]
    fn a_module_behind_a_gateway_is_heard() {
        use crate::sim::recording::Recorder;
        let (port, sent) = Recorder::new(SimCar::new());
        let mut elm = Elm::connect(Box::new(port)).unwrap();
        let mut ask = |ext: Option<u8>, tx: u32| {
            sent.lock().unwrap().clear();
            elm.set_ext(ext);
            let a = elm.request_to(tx, tx + 8, &[0x22, 0xF1, 0x87]);
            let log = sent.lock().unwrap().join(" ").replace('\r', "");
            (a.unwrap()[0].data.clone(), log)
        };
        let (data, log) = ask(Some(0x40), 0x750);
        assert!(data.ends_with(b"89221-ICARUS"), "whole: {data:02X?}");
        assert_eq!(
            log,
            "ATCEA40 ATTA40 ATST96 ATAT0 ATSH750 ATCRA758 ATFCSH750 ATFCSD40300000 ATFCSM1 22F187"
        );
        // said once; and read again, it goes with the three frames that answer took, so the adapter does not wait for more
        assert_eq!(ask(Some(0x40), 0x750), (data, "22F1873".into()));
        let (_, log) = ask(Some(0x2A), 0x750);
        assert!(
            log.starts_with("ATCEA2A ATTA2A ") && log.contains(" ATFCSD2A300000 "),
            "{log}"
        );
        let (_, log) = ask(None, 0x701);
        assert_eq!(
            log,
            "ATCEA ATTAF1 ATST00 ATAT1 ATSH701 ATCRA709 ATFCSH701 ATFCSD300000 ATFCSM1 22F187"
        );
    }

    /// ICA-268 (A2): a data read of a module behind a gateway goes out the second time with the frames its answer took, and
    /// without them again after an answer they cut short; a refusal gives none; and an adapter that does not know the count
    /// loses three readings at most.
    #[test]
    fn a_read_behind_a_gateway_goes_out_with_its_frames() {
        assert_eq!([1, 6, 7, 11, 12, 15].map(frames_behind), [1, 1, 2, 2, 3, 3]);
        use crate::sim::recording::Recorder;
        let read = vec![0x22, 0xF1, 0x87];
        let key = (0x750, Some(0x2A), read.clone());
        let begin = |car: SimCar| {
            let (port, sent) = Recorder::new(car);
            let mut elm = Elm::connect(Box::new(port)).unwrap();
            elm.set_ext(Some(0x2A));
            (elm, sent)
        };
        let last = |sent: &Log| {
            let sent = sent.lock().unwrap();
            sent.last().unwrap().trim_end().to_string()
        };
        let (mut elm, sent) = begin(SimCar::new());
        let whole = elm.request_to(0x750, 0x758, &read).unwrap();
        assert_eq!(last(&sent), "22F187");
        assert_eq!(elm.request_to(0x750, 0x758, &read).unwrap(), whole);
        assert_eq!(last(&sent), "22F1873");
        // the answer is longer than it was: that reading is lost, and the next goes without a count
        elm.behind.insert(key.clone(), 1);
        assert!(elm.request_to(0x750, 0x758, &read).is_err());
        assert_eq!((last(&sent).as_str(), elm.behind_misses), ("22F1871", 1));
        assert_eq!(elm.request_to(0x750, 0x758, &read).unwrap(), whole);
        assert_eq!(last(&sent), "22F187");
        assert_eq!(elm.request_to(0x750, 0x758, &read).unwrap(), whole);
        assert_eq!((last(&sent).as_str(), elm.behind_misses), ("22F1873", 0));
        // a refusal, twice: no count
        for _ in 0..2 {
            let a = elm.request_to(0x750, 0x758, &[0x22, 0xF1, 0x89]).unwrap();
            assert!(a[0].refusal().is_some(), "{a:?}");
            assert_eq!(last(&sent), "22F189");
        }
        // a module that is silent keeps its count, and its silence is no failure of the count
        elm.set_ext(Some(0x99));
        let gone = (0x750, Some(0x99), read.clone());
        elm.behind.insert(gone.clone(), 2);
        let silent = elm.request_to(0x750, 0x758, &read);
        assert!(matches!(silent, Err(ObdError::NoData)), "{silent:?}");
        assert_eq!((elm.behind.get(&gone), elm.behind_misses), (Some(&2), 0));
        // a clone that answers a count with "?"
        let (mut elm, sent) = begin(SimCar::new().not_counting());
        let got: Vec<bool> = (0..9)
            .map(|_| elm.request_to(0x750, 0x758, &read).is_ok())
            .collect();
        let (y, n) = (true, false);
        assert_eq!(got, [y, n, y, n, y, n, y, y, y]);
        assert_eq!(last(&sent), "22F187");
    }

    #[test]
    fn address_bytes_behind_a_gateway() {
        let l = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        // shown by the adapter: taken off every frame that has it
        let shown = l(&["758 2A 10 0B 62 F1 87 38 39", "758 2A 21 32 32 31 2D 49 43"]);
        assert_eq!(
            strip_ext(&shown, 0x2A, Protocol::Can11At500),
            l(&["758100B62F1873839", "758213232312D4943"])
        );
        // stripped by the adapter: a first frame's PCI comes first, and a consecutive frame 2A is not mistaken for it
        let stripped = l(&["758 10 0B 62 F1 87 38 39 32", "758 2A 32 31 2D 49 43"]);
        assert_eq!(strip_ext(&stripped, 0x2A, Protocol::Can11At500), stripped);
        let a = parse_lines_ext(
            &strip_ext(&shown, 0x2A, Protocol::Can11At500),
            Protocol::Can11At500,
        )
        .unwrap();
        assert_eq!(
            a[0].data,
            [0x62, 0xF1, 0x87, 0x38, 0x39, 0x32, 0x32, 0x31, 0x2D, 0x49, 0x43]
        );
    }
    use super::*;
    use crate::sim::SimCar;

    fn lines(s: &[&str]) -> Vec<String> {
        s.iter().map(|l| l.to_string()).collect()
    }

    #[test]
    fn can_answers_from_two_modules_and_a_long_message() {
        let a = parse_lines(
            &lines(&["7E8 06 41 00 BE 3E B8 13", "7E9 06 41 00 98 18 80 11"]),
            Protocol::Can11At500,
        )
        .unwrap();
        assert_eq!(a.len(), 2);
        assert_eq!(
            (a[0].module(), a[1].module()),
            ("engine (ECM/PCM)", "transmission (TCM)")
        );
        assert_eq!(a[0].data, vec![0x41, 0x00, 0xBE, 0x3E, 0xB8, 0x13]);
        // a VIN: 20 bytes in a first frame and two consecutive frames, padding dropped
        let vin = parse_lines(
            &lines(&[
                "7E8 10 14 49 02 01 31 41 42",
                "7E8 21 43 44 45 46 47 48 49",
                "7E8 22 4A 4B 4C 4D 4E 4F 50",
            ]),
            Protocol::Can11At500,
        )
        .unwrap();
        assert_eq!(vin.len(), 1);
        assert_eq!(vin[0].data.len(), 0x14);
        assert_eq!(&vin[0].data[..3], &[0x49, 0x02, 0x01]);
        assert_eq!(vin[0].data.last(), Some(&0x50));
        // no spaces (ATS0) reads the same; 29-bit headers
        let a = parse_lines(&lines(&["18DAF110034110AB"]), Protocol::Can29At500).unwrap();
        assert_eq!(
            (a[0].from.as_str(), a[0].data.clone(), a[0].module()),
            ("18DAF110", vec![0x41, 0x10, 0xAB], "engine (ECM/PCM)")
        );
    }

    /// CAN lines from 7E8 carrying `payload` as ISO-TP frames (sequence numbers as given by `seq`, or the right ones).
    fn isotp(payload: &[u8], seq: Option<&[u8]>) -> Vec<String> {
        let hex = |b: &[u8]| {
            b.iter()
                .map(|x| format!("{x:02X}"))
                .collect::<Vec<_>>()
                .join(" ")
        };
        let mut out = vec![format!(
            "7E8 {:02X} {:02X} {}",
            0x10 | (payload.len() >> 8) as u8,
            payload.len() as u8,
            hex(&payload[..6])
        )];
        for (i, c) in payload[6..].chunks(7).enumerate() {
            let n = seq.map_or(((i + 1) & 0x0F) as u8, |s| s[i]);
            let mut f = c.to_vec();
            f.resize(7, 0xAA);
            out.push(format!("7E8 {:02X} {}", 0x20 | n, hex(&f)));
        }
        out
    }

    #[test]
    fn long_answers_come_back_whole_or_not_at_all() {
        let p40: Vec<u8> = (0..40).collect();
        let a = parse_lines(&isotp(&p40, None), Protocol::Can11At500).unwrap();
        assert_eq!(a[0].data, p40, "40 bytes over 6 frames, padding dropped");
        let p120: Vec<u8> = (0..120).collect();
        let lines = isotp(&p120, None);
        assert!(lines.len() > 16, "the sequence wraps past 15");
        assert_eq!(
            parse_lines(&lines, Protocol::Can11At500).unwrap()[0].data,
            p120
        );
        let err = |l: Vec<String>| {
            parse_lines(&l, Protocol::Can11At500)
                .unwrap_err()
                .to_string()
        };
        // a lost frame, a repeated one, the last one missing
        let mut lost = isotp(&p40, None);
        lost.remove(2);
        assert!(err(lost).contains("frame was lost"));
        assert!(err(isotp(&p40, Some(&[1, 1, 2, 3, 4]))).contains("lost or repeated"));
        let mut short = isotp(&p40, None);
        short.pop();
        assert!(err(short).contains("message of 40 bytes ended after 34"));
        // lengths classic CAN cannot carry
        assert!(err(lines_of(&["7E8 10 00 62 1F 01 00 00 00"])).contains("longer than classic"));
        assert!(err(lines_of(&["7E8 10 05 62 1F 01 00 00 00"])).contains("single frame's"));
        assert!(err(lines_of(&["7E8 09 62 1F 01 00 00 00 00"])).contains("single frame of 9"));
        assert!(err(lines_of(&["7E8 10 14 49 02"])).contains("6 data bytes"));
        // two first frames from one sender
        let mut two = isotp(&p40, None);
        two.insert(2, two[0].clone());
        assert!(err(two).contains("before the last one ended"));
        // two senders interleaved are still fine
        let mut both = isotp(&p40, None);
        let other: Vec<String> = both.iter().map(|l| l.replacen("7E8", "7E9", 1)).collect();
        both = both
            .into_iter()
            .zip(other)
            .flat_map(|(a, b)| [a, b])
            .collect();
        let a = parse_lines(&both, Protocol::Can11At500).unwrap();
        assert_eq!((a.len(), &a[0].data, &a[1].data), (2, &p40, &p40));
    }

    fn lines_of(s: &[&str]) -> Vec<String> {
        lines(s)
    }

    #[test]
    fn a_broadcast_drops_only_the_sender_whose_message_does_not_add_up() {
        // 7E8's VIN whole, 7E9's missing a consecutive frame (a cheap adapter dropped it)
        let vin: Vec<u8> = [0x49, 0x02, 0x01]
            .into_iter()
            .chain(b"1ABCDEFGHJKLMNPRS".iter().copied())
            .collect();
        let good = isotp(&vin, None);
        let mut broken: Vec<String> = good.iter().map(|l| l.replacen("7E8", "7E9", 1)).collect();
        broken.remove(1);
        // interleaved as they come off the bus: 7E8's first frame, 7E9's, then the rest
        let mut window = vec![good[0].clone(), broken[0].clone()];
        window.extend(good[1..].iter().cloned());
        window.extend(broken[1..].iter().cloned());
        window.push("7EA 03 41 0D 00".into());
        // asked of one module, any message that does not add up is an error
        assert!(parse_lines(&window, Protocol::Can11At500).is_err());
        // a broadcast keeps the others' answers, and names the one left out
        let (answers, dropped) = parse_broadcast(&window, Protocol::Can11At500).unwrap();
        let from: Vec<&str> = answers.iter().map(|a| a.from.as_str()).collect();
        assert_eq!(from, vec!["7E8", "7EA"]);
        assert_eq!(answers[0].data, vin);
        assert_eq!(dropped.len(), 1);
        assert_eq!(dropped[0].0, "7E9");
        assert!(dropped[0].1.contains("frame was lost"), "{dropped:?}");
        // a restarted message, and one that ends early, are left out the same way
        let mut restart = isotp(&vin, None);
        restart.insert(1, "7E9 10 14 49 02 01 31 41 42".into());
        restart.insert(2, "7E9 10 14 49 02 01 31 41 42".into());
        let (a, d) = parse_broadcast(&restart, Protocol::Can11At500).unwrap();
        assert_eq!((a.len(), d[0].0.as_str()), (1, "7E9"));
        assert!(d[0].1.contains("before the last one ended"));
        let mut early = isotp(&vin, None);
        early.push("7E9 10 14 49 02 01 31 41 42".into());
        let (a, d) = parse_broadcast(&early, Protocol::Can11At500).unwrap();
        assert_eq!(
            (a.len(), d[0].1.as_str()),
            (1, "7E9 message of 20 bytes ended after 6")
        );
        // nothing whole at all is still an error, and a line that is not a frame fails the window
        assert!(parse_broadcast(&lines_of(&["7E9 21 00 00"]), Protocol::Can11At500).is_err());
        assert!(parse_broadcast(
            &lines_of(&["7E8 06 41 00 BE 3E B8 13", "hello"]),
            Protocol::Can11At500
        )
        .is_err());
    }

    #[test]
    fn a_sender_left_out_is_noted_once_a_connection() {
        let mut elm = Elm::connect(Box::new(SimCar::new())).unwrap();
        assert!(
            elm.take_dropped().is_empty(),
            "a whole broadcast drops no one"
        );
        let lost = || vec![("7E9".to_string(), "a frame was lost".to_string())];
        elm.keep_dropped(&[0x01, 0x0C], lost());
        // a loop of broadcasts (live values): the same sender for the same reason is noted once
        elm.keep_dropped(&[0x01, 0x0C], lost());
        assert_eq!(elm.dropped, lost(), "the last broadcast's");
        let notes = elm.take_dropped();
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(
            notes[0].starts_with("7E9's answer to 01 0C") && notes[0].contains("a frame was lost"),
            "{}",
            notes[0]
        );
        assert!(elm.take_dropped().is_empty(), "taken");
        elm.keep_dropped(&[0x01, 0x0C], lost());
        assert!(elm.take_dropped().is_empty(), "noted already");
        // another reason is another note; a whole broadcast clears `dropped` but not the notes
        elm.keep_dropped(&[0x09, 0x02], vec![("7E9".into(), "ended early".into())]);
        elm.request(&[0x01, 0x0C]).unwrap();
        assert!(elm.dropped.is_empty());
        assert_eq!(elm.take_dropped().len(), 1);
    }

    #[test]
    fn k_line_answers_drop_the_checksum() {
        let a = parse_lines(&lines(&["48 6B 10 41 0C 1A F8 C2"]), Protocol::Iso9141).unwrap();
        assert_eq!(
            (a[0].from.as_str(), a[0].data.clone()),
            ("486B10", vec![0x41, 0x0C, 0x1A, 0xF8])
        );
    }

    #[test]
    fn garbage_is_an_error_not_a_reading() {
        for bad in [
            &["7E8 06 41"][..],
            &["hello there"],
            &["7E8 21 00 00"],
            &["7E8 6"],
        ] {
            assert!(
                parse_lines(&lines(bad), Protocol::Can11At500).is_err(),
                "{bad:?}"
            );
        }
        assert!(matches!(
            check_errors(&lines(&["NO DATA"])),
            Err(ObdError::NoData)
        ));
        assert!(matches!(
            check_errors(&lines(&["CAN ERROR"])),
            Err(ObdError::Adapter(_))
        ));
        assert!(matches!(
            check_errors(&lines(&["UNABLE TO CONNECT"])),
            Err(ObdError::NoConnection(_))
        ));
    }

    /// ICA-236: setting an adapter's stored protocol back to automatic sends exactly `ATSP00` once, beside the setup's own
    /// adapter commands, and nothing that reaches a vehicle (no request, no other protocol command); the answer is given as
    /// the adapter gave it, the simulated adapter said to be a stand-in. One that does not know the command answers "?",
    /// and that is what is said. A CAN interface, an SLCAN adapter, a J2534 cable and a capture played back are refused
    /// before anything is opened.
    #[test]
    fn the_stored_protocol_is_set_back_with_atsp00_and_nothing_else() {
        use super::{
            adapter_on, erase_stored_protocol, protocol_reset_refused, ERASE_STORED_PROTOCOL,
        };
        use crate::sim::recording::Recorder;
        let (port, sent) = Recorder::new(SimCar::new().with_stn());
        let r = erase_stored_protocol(adapter_on(Box::new(port)).unwrap(), None).unwrap();
        assert_eq!(r.answer, ["OK"]);
        assert!(r.taken());
        assert_eq!(r.stn.as_deref(), Some("STN2255 v5.10.3"));
        let log = sent.lock().unwrap().clone();
        assert_eq!(ERASE_STORED_PROTOCOL, "ATSP00");
        assert_eq!(
            log.iter().filter(|l| *l == "ATSP00\r").count(),
            1,
            "{log:?}"
        );
        assert_eq!(log.last().map(String::as_str), Some("ATSP00\r"), "{log:?}");
        for l in &log {
            let c = l.trim_end_matches('\r');
            assert!(
                c.starts_with("AT") || c.starts_with("ST"),
                "only adapter commands, no request onto the bus: {log:?}"
            );
            assert!(
                c == "ATSP00" || !(c.starts_with("ATSP") || c.starts_with("ATTP")),
                "no other protocol command: {log:?}"
            );
        }
        assert!(!log.iter().any(|l| l == "ACKED"), "{log:?}");
        // an adapter without the command says "?", and that is the answer given
        let (mut port, _) = Recorder::new(SimCar::new());
        port.unknown = Some("ATSP00");
        let r = erase_stored_protocol(adapter_on(Box::new(port)).unwrap(), None).unwrap();
        assert_eq!(
            (r.answer.as_slice(), r.taken()),
            (&["?".to_string()][..], false)
        );
        // nothing but an ELM327 or STN adapter (or the simulated one) is sent it
        for spec in [
            "can0",
            "slcan:/dev/ttyACM0",
            "openport",
            "mongoose:/dev/ttyACM0",
            "sim:j2534",
        ] {
            let t = crate::port::Target::parse(spec).unwrap();
            let why = protocol_reset_refused(&t).unwrap();
            assert!(
                why.contains("not an ELM327 or STN adapter"),
                "{spec}: {why}"
            );
            assert_eq!(super::reset_stored_protocol(&t).unwrap_err(), why);
        }
        let replay = crate::port::Target::parse("replay:/nonexistent/capture.txt").unwrap();
        assert!(protocol_reset_refused(&replay)
            .unwrap()
            .contains("capture played back"));
        for spec in [
            "sim",
            "/dev/ttyUSB0",
            "bt:00:11:22:33:44:55",
            "tcp:127.0.0.1:35000",
        ] {
            let t = crate::port::Target::parse(spec).unwrap();
            assert!(protocol_reset_refused(&t).is_none(), "{spec}");
        }
        // through the target: the simulated adapter, a stand-in
        let r = super::reset_stored_protocol(&crate::port::Target::parse("sim").unwrap()).unwrap();
        assert!(r.taken(), "{r:?}");
        assert_eq!(r.stand_in, Some(crate::link::StandIn::Sim));
    }

    #[test]
    fn long_requests_go_as_stpx_on_an_obdlink_only() {
        use crate::sim::recording::Recorder;
        use crate::sim::FORD_VIN;
        // four identifiers in one read: nine bytes, more than a CAN frame carries
        let req = [0x22, 0xF1, 0x87, 0xF1, 0x88, 0xF1, 0x89, 0xF1, 0x90];
        let (port, sent) = Recorder::new(SimCar::ford(true));
        let mut elm = Elm::connect(Box::new(port)).unwrap();
        sent.lock().unwrap().clear();
        let a = elm.request_to(0x7E0, 0x7E8, &req).unwrap();
        let d = &a[0].data;
        assert_eq!(&d[..3], &[0x62, 0xF1, 0x87]);
        let text = String::from_utf8_lossy(d);
        assert!(
            text.contains("ICARUS-FORD-PCM") && text.contains(FORD_VIN),
            "{text}"
        );
        let log = sent.lock().unwrap().clone();
        let stpx = log
            .iter()
            .position(|l| l == "STPX H:7E0,D:22F187F188F189F190,R:1\r");
        let sh = log.iter().position(|l| l == "ATSH7E0\r");
        assert!(sh.is_some() && stpx > sh, "{log:?}");
        assert!(!log.iter().any(|l| l == "22F187F188F189F190\r"), "{log:?}");
        assert_eq!(
            stn_long_request(0x18DA_30F1, &[0x22, 0xF1, 0x87]),
            "STPX H:18DA30F1,D:22F187,R:1"
        );
        // a plain ELM327 sends single frames only: refused before anything is sent
        let (port, sent) = Recorder::new(SimCar::ford(false));
        let mut elm = Elm::connect(Box::new(port)).unwrap();
        sent.lock().unwrap().clear();
        let e = elm.request_to(0x7E0, 0x7E8, &req).unwrap_err().to_string();
        assert!(e.contains("STN") && e.contains("9 bytes"), "{e}");
        assert!(sent.lock().unwrap().is_empty());
        assert!(elm
            .request(&[0x01, 0x0C, 0x0D, 0x05, 0x0B, 0x0F, 0x11, 0x04])
            .is_err());
        // the Read-Only backstop holds for long requests too: a write to a switched vehicle never reaches STPX
        crate::lock::switch_for_test(&[FORD_VIN]);
        let (port, sent) = Recorder::new(SimCar::ford(true));
        let mut elm = Elm::connect(Box::new(port)).unwrap();
        sent.lock().unwrap().clear();
        let write = [0x2E, 0xF1, 0x90, 0x31, 0x46, 0x41, 0x49, 0x43, 0x41];
        let e = elm.request_to(0x7E0, 0x7E8, &write).unwrap_err();
        assert!(matches!(e, ObdError::ReadOnly(_)), "{e}");
        let log = sent.lock().unwrap().clone();
        assert!(!log.iter().any(|l| l.starts_with("STPX")), "{log:?}");
        crate::lock::switch_for_test(&[]);
    }

    #[test]
    fn connects_to_the_simulated_car() {
        let mut elm = Elm::connect(Box::new(SimCar::new())).unwrap();
        assert_eq!(elm.protocol, Protocol::Can11At500);
        assert!(elm.id.contains("ELM327"));
        assert_eq!(elm.voltage, Some(12.6));
        let a = elm.request(&[0x01, 0x0C]).unwrap();
        assert_eq!(a[0].data[..2], [0x41, 0x0C]);
        assert!(matches!(elm.request(&[0x01, 0x99]), Err(ObdError::NoData)));
    }

    /// The reply a rigged adapter gives a command, None to let the simulated adapter answer it.
    pub(crate) type Rig = dyn FnMut(&str) -> Option<String> + Send;

    /// The simulated adapter with some commands answered otherwise (`rig`: the reply for a command, None to let the
    /// simulated adapter answer it); every command is logged.
    pub(crate) struct Rigged {
        car: SimCar,
        rig: Box<Rig>,
        log: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        reply: Vec<u8>,
    }

    impl Port for Rigged {
        fn send(&mut self, data: &[u8]) -> io::Result<()> {
            let cmd = String::from_utf8_lossy(data).trim().to_string();
            if !cmd.is_empty() {
                self.log.lock().unwrap().push(cmd.clone());
                if let Some(r) = (self.rig)(&cmd) {
                    self.reply = format!("{r}\r\r>").into_bytes();
                    return Ok(());
                }
            }
            self.car.send(data)
        }
        fn recv(&mut self, buf: &mut [u8], timeout: Duration) -> io::Result<usize> {
            if !self.reply.is_empty() {
                let n = self.reply.len().min(buf.len());
                buf[..n].copy_from_slice(&self.reply[..n]);
                self.reply.drain(..n);
                return Ok(n);
            }
            self.car.recv(buf, timeout)
        }
    }

    /// `car` rigged by `rig`, with the log of every command sent to it.
    pub(crate) fn rigged(
        car: SimCar,
        rig: impl FnMut(&str) -> Option<String> + Send + 'static,
    ) -> (Box<Rigged>, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let port = Rigged {
            car,
            rig: Box::new(rig),
            log: log.clone(),
            reply: Vec::new(),
        };
        (Box::new(port), log)
    }

    /// The protocol commands in a log (ATSP, ATTP).
    fn protocol_commands(log: &std::sync::Mutex<Vec<String>>) -> Vec<String> {
        log.lock()
            .unwrap()
            .iter()
            .filter(|c| c.starts_with("ATSP") || c.starts_with("ATTP"))
            .cloned()
            .collect()
    }

    /// What `commands` of the sent log are protocol commands or closings (ATSP, ATTP, ATPC), in order, without the
    /// carriage return.
    fn protocol_log(sent: &std::sync::Mutex<Vec<String>>) -> Vec<String> {
        sent.lock()
            .unwrap()
            .iter()
            .map(|c| c.trim().to_string())
            .filter(|c| c.starts_with("ATSP") || c.starts_with("ATTP") || c == "ATPC")
            .collect()
    }

    /// ICA-171: a vehicle older than CAN that the automatic search misses is found by trying the protocols its record or
    /// profile allows, one by one with `ATTP` (never `ATSP n`) and `ATPC` between; nothing answering says so.
    #[test]
    fn an_older_vehicle_the_search_misses_is_found_by_the_fallback() {
        use crate::sim::recording::Recorder;
        // the plain connection, as before: the search alone, which misses it
        let (port, sent) = Recorder::new(SimCar::pre_can_hidden_from_search(3));
        let err = Elm::connect(Box::new(port)).map(|_| ()).unwrap_err();
        assert!(
            err.to_string()
                .contains("the adapter answers, but no vehicle does"),
            "{err}"
        );
        assert_eq!(protocol_log(&sent), ["ATSP0"]);
        // the record or profile says it is older than CAN
        let (port, sent) = Recorder::new(SimCar::pre_can_hidden_from_search(3));
        let elm = Elm::connect_hinted(Box::new(port), &ProtocolHint::pre_can()).unwrap();
        assert_eq!(elm.protocol, Protocol::Iso9141);
        assert_eq!(
            protocol_log(&sent),
            ["ATSP0", "ATPC", "ATTP5", "ATPC", "ATTP4", "ATPC", "ATTP3"]
        );
        // nothing but the search's ATSP0 ever sets a protocol
        assert!(protocol_log(&sent)
            .iter()
            .all(|c| !c.starts_with("ATSP") || c == "ATSP0"));
        // a vehicle on none of them: every allowed protocol tried, the search put back, and the adapter's word for it
        let car = SimCar::pre_can_hidden_from_search(3);
        let (port, sent) = Recorder::new(car);
        let hint = ProtocolHint {
            last: None,
            allowed: vec![5, 4],
        };
        let err = Elm::connect_hinted(Box::new(port), &hint)
            .map(|_| ())
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("the adapter answers, but no vehicle does"),
            "{err}"
        );
        assert_eq!(
            protocol_log(&sent),
            ["ATSP0", "ATPC", "ATTP5", "ATPC", "ATTP4", "ATPC", "ATSP0"]
        );
    }

    /// ICA-171: a second connection to the same vehicle starts with the protocol that answered the first, kept in its
    /// record in the garage folder, and finds it at once.
    #[test]
    fn a_second_connection_starts_with_the_remembered_protocol() {
        use crate::sim::recording::Recorder;
        let (port, _) = Recorder::new(SimCar::pre_can_hidden_from_search(4));
        let first = Elm::connect_hinted(Box::new(port), &ProtocolHint::pre_can()).unwrap();
        assert_eq!(first.protocol, Protocol::Kwp5Baud);
        // what the session writes into the vehicle's record, as `record::merge` does with the protocol's description
        let file = crate::test_home().join("record-ica171.json");
        let _ = std::fs::remove_file(&file);
        let outcome = crate::record::Outcome {
            tx: 0x7E0,
            ext: None,
            request: vec![0x01, 0x00],
            got: crate::record::Got::Data(6),
            sum: None,
        };
        crate::record::merge_in(&file, &[outcome], "sim", first.protocol.describe(), 1).unwrap();
        let record = crate::record::load_in(&file);
        let _ = std::fs::remove_file(&file);
        assert_eq!(record.last_protocol, Some(4));
        let hint = record.hint();
        assert_eq!(hint.last, Some(4));
        // the second connection: ATTP4 first, and the search not needed at all
        let (port, sent) = Recorder::new(SimCar::pre_can_hidden_from_search(4));
        let second = Elm::connect_hinted(Box::new(port), &hint).unwrap();
        assert_eq!(second.protocol, Protocol::Kwp5Baud);
        assert_eq!(protocol_log(&sent), ["ATTP4"]);
        // the vehicle changed its protocol (another adapter, a repair): the remembered one fails, the search comes next
        let (port, sent) = Recorder::new(SimCar::pre_can(3));
        let third = Elm::connect_hinted(Box::new(port), &hint).unwrap();
        assert_eq!(third.protocol, Protocol::Iso9141);
        assert_eq!(protocol_log(&sent), ["ATTP4", "ATPC", "ATSP0"]);
    }

    /// ICA-171: with a record saying CAN, 11-bit, 500 kbit/s, the fallback never sends ATSP8 or ATSP9 (the wrong rate on
    /// a 500 kbit/s bus, ICA-107) nor a K-line or J1850 protocol (pin 7 of such a vehicle may be a switched line): the
    /// remembered protocol first, then the search, and nothing else when neither answers.
    #[test]
    fn a_vehicle_known_to_be_on_can_is_never_tried_on_another_rate_or_the_k_line() {
        use crate::sim::recording::Recorder;
        let hint = ProtocolHint::remembered(6);
        assert_eq!((hint.last, hint.allowed.is_empty()), (Some(6), true));
        let hint_from_record = crate::record::Record {
            last_protocol: Some(6),
            ..Default::default()
        }
        .hint();
        assert_eq!(hint_from_record, hint);
        // found: the remembered protocol alone
        let (port, sent) = Recorder::new(SimCar::new());
        let elm = Elm::connect_hinted(Box::new(port), &hint).unwrap();
        assert_eq!(elm.protocol, Protocol::Can11At500);
        assert_eq!(protocol_log(&sent), ["ATTP6"]);
        // not found (nothing on the bus answers): the search, then the adapter's word; no other protocol
        let (port, sent) = Recorder::new(SimCar::pre_can_hidden_from_search(3));
        let err = Elm::connect_hinted(Box::new(port), &hint)
            .map(|_| ())
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("the adapter answers, but no vehicle does"),
            "{err}"
        );
        let log = protocol_log(&sent);
        assert_eq!(log, ["ATTP6", "ATPC", "ATSP0"]);
        for n in 1..=9u8 {
            for cmd in [format!("ATSP{n}"), format!("ATTP{n}")] {
                if cmd != "ATTP6" {
                    assert!(!log.contains(&cmd), "{cmd} was sent: {log:?}");
                }
            }
        }
        // a hint with an older vehicle's protocols is the only one that lists any
        assert_eq!(ProtocolHint::default().allowed, Vec::<u8>::new());
        assert!(ProtocolHint::remembered(3).allowed.iter().all(|n| *n <= 5));
        for can in [6u8, 7, 8, 9] {
            assert!(ProtocolHint::remembered(can).allowed.is_empty());
        }
    }

    /// ICA-171: a hinted connect that finds nothing on 01 00 still gets the OBD-over-UDS probe (22 F400) where the caller
    /// reads such a vehicle, as a plain connect does; one that does not read it says the adapter's word.
    #[test]
    fn a_hinted_connect_still_probes_obd_over_uds() {
        let hint = ProtocolHint::remembered(6);
        let elm = Elm::connect_hinted_with(
            Box::new(SimCar::on_uds_obd()),
            Reset::Full,
            Search::AlsoUds,
            &hint,
        )
        .unwrap();
        assert!(elm.protocol.is_can());
        let err = Elm::connect_hinted_with(
            Box::new(SimCar::on_uds_obd()),
            Reset::Full,
            Search::ObdIi,
            &hint,
        )
        .map(|_| ())
        .unwrap_err()
        .to_string();
        assert!(err.contains("no vehicle does"), "{err}");
    }

    /// ICA-238: the adapter's memory function is never turned on or off (`MEMORY_COMMANDS`): not at a connection, a
    /// search for OBD over UDS with its tries (ATTP6, ATTP7), a bus watch, a bench check, the switch to Ford's MS-CAN and
    /// back (`STN_UNVERIFIED.main_bus`, ATTP6), or the stored protocol set back (`icarus doctor --reset-protocol`,
    /// ATSP00). Whether an OBDLink keeps ATM0 in its memory is not known, so it is not sent.
    #[test]
    fn the_memory_function_is_never_changed() {
        let never = |log: &std::sync::Mutex<Vec<String>>, what: &str| {
            let l = log.lock().unwrap();
            assert!(l.iter().any(|c| c == "ATZ"), "{what}: {l:?}");
            assert!(
                l.iter().all(|c| !MEMORY_COMMANDS.contains(&c.as_str())),
                "{what}: {l:?}"
            );
        };
        let (port, log) = rigged(SimCar::new(), |_| None);
        Elm::connect(port).unwrap();
        never(&log, "connect");
        let (port, log) = rigged(SimCar::on_uds_obd(), |_| None);
        Elm::connect_or_uds(port).unwrap();
        assert_eq!(protocol_commands(&log), ["ATSP0", "ATTP6"]);
        never(&log, "OBD over UDS");
        let (port, log) = rigged(SimCar::new(), |_| None);
        Elm::listen(port, 6).unwrap();
        assert_eq!(protocol_commands(&log), ["ATTP6"]);
        never(&log, "listen");
        let (port, log) = rigged(SimCar::new(), |_| None);
        Elm::bench(port).unwrap();
        assert_eq!(protocol_commands(&log), ["ATTP6"]);
        never(&log, "bench");
        // an OBDLink on a Ford: to the medium-speed CAN and back to the main bus
        let (port, log) = rigged(SimCar::ford(true), |_| None);
        let mut elm = Elm::connect(port).unwrap();
        elm.set_bus(Bus::MsCan).unwrap();
        elm.set_bus(Bus::Main).unwrap();
        assert!(log
            .lock()
            .unwrap()
            .iter()
            .any(|c| c == STN_UNVERIFIED.ms_can));
        assert_eq!(protocol_commands(&log), ["ATSP0", STN_UNVERIFIED.main_bus]);
        never(&log, "MS-CAN and back");
        // the stored protocol set back, as the doctor does it
        let (port, log) = rigged(SimCar::new(), |_| None);
        let r = erase_stored_protocol(adapter_on(port).unwrap(), None).unwrap();
        assert!(r.taken());
        assert_eq!(protocol_commands(&log), [ERASE_STORED_PROTOCOL]);
        never(&log, "reset-protocol");
    }

    /// ICA-188: a vehicle that answers 01 00 connects as before, with nothing else sent onto the bus and OBD over UDS
    /// off. One on OBD over UDS (nothing answers 01 00, the search ends in UNABLE TO CONNECT) is found only when the
    /// caller asks (`connect_or_uds`): 22 F400 on protocol 6, tried (ATTP6) and never set (ATSP6, which an ELM327
    /// writes into its memory), then 01 00 again to confirm, and it connects with OBD on UDS on. Asked without it
    /// (`connect`, every automatic connection), the error says such a vehicle answers the commands that read it.
    #[test]
    fn a_vehicle_on_obd_over_uds_is_found_only_when_asked_and_confirmed() {
        let mut elm = Elm::connect_or_uds(Box::new(SimCar::new())).unwrap();
        let sent: Vec<Vec<u8>> = elm.take_sent().into_iter().map(|s| s.2).collect();
        assert_eq!(sent, [vec![0x01, 0x00]]);
        assert!(!elm.obd_on_uds);
        let (port, log) = rigged(SimCar::on_uds_obd(), |_| None);
        let mut elm = Elm::connect_or_uds(port).unwrap();
        let sent: Vec<Vec<u8>> = elm.take_sent().into_iter().map(|s| s.2).collect();
        assert_eq!(
            sent,
            [vec![0x01, 0x00], vec![0x22, 0xF4, 0x00], vec![0x01, 0x00]]
        );
        assert_eq!(protocol_commands(&log), ["ATSP0", "ATTP6"]);
        assert!(elm.obd_on_uds);
        assert_eq!(elm.protocol, Protocol::Can11At500);
        let a = elm.request(&[0x22, 0xF4, 0x0C]).unwrap();
        assert_eq!(a[0].data[..3], [0x62, 0xF4, 0x0C]);
        let (port, log) = rigged(SimCar::on_uds_obd(), |_| None);
        let err = Elm::connect(port).err().unwrap();
        assert!(
            err.to_string().contains(
                "the adapter answers, but no vehicle does (a newer vehicle on OBD over UDS answers `icarus obd info` / `codes` / \
                 `live`)"
            ),
            "{err}"
        );
        assert_eq!(protocol_commands(&log), ["ATSP0"], "nothing tried");
    }

    /// ICA-188 review: one answer does not make OBD on UDS. A module still starting at key-on misses the first search,
    /// and an engine computer that also answers 22 F400 then answers 01 00 when it is asked again: it is an OBD-II
    /// vehicle on that protocol, with OBD on UDS off.
    #[test]
    fn an_obd_ii_vehicle_that_missed_the_first_search_stays_one() {
        let mut first = true;
        let (port, log) = rigged(SimCar::new(), move |cmd| match cmd {
            "0100" if first => {
                first = false;
                Some("SEARCHING...\rUNABLE TO CONNECT".into())
            }
            "22F400" => Some("7E8 06 62 F4 00 BE 3F A8 13".into()),
            _ => None,
        });
        let elm = Elm::connect_or_uds(port).unwrap();
        assert!(!elm.obd_on_uds);
        assert_eq!(elm.protocol, Protocol::Can11At500);
        assert_eq!(protocol_commands(&log), ["ATSP0", "ATTP6"]);
    }

    /// ICA-188 review: with nothing there, each protocol is only tried, any refusal or error counts as not found, the
    /// search is set back (asked once more after a STOPPED) and the error is the search's own; a search that saw
    /// errors on the bus tries nothing at 500 kbit/s and says why; a set-back the adapter does not take is said.
    #[test]
    fn a_probe_that_finds_nothing_sets_the_search_back_and_never_sets_a_protocol() {
        let (port, log) = rigged(SimCar::new(), |cmd| match cmd {
            "ATTP6" => Some("?".into()),
            c if c.bytes().all(|b| b.is_ascii_hexdigit()) => {
                Some("SEARCHING...\rUNABLE TO CONNECT".into())
            }
            _ => None,
        });
        let err = Elm::connect_or_uds(port).err().unwrap();
        assert!(matches!(err, ObdError::NoConnection(_)), "{err}");
        assert!(!err.to_string().contains("did not take"), "{err}");
        assert_eq!(
            protocol_commands(&log),
            ["ATSP0", "ATTP6", "ATTP7", "ATSP0"]
        );
        // the set-back cut short by a late answer (STOPPED) is asked again
        let mut setbacks = 0;
        let (port, log) = rigged(SimCar::new(), move |cmd| match cmd {
            "ATSP0" => {
                setbacks += 1;
                (setbacks == 2).then(|| "STOPPED".to_string())
            }
            c if c.bytes().all(|b| b.is_ascii_hexdigit()) => {
                Some("SEARCHING...\rUNABLE TO CONNECT".into())
            }
            _ => None,
        });
        let err = Elm::connect_or_uds(port).err().unwrap();
        assert!(!err.to_string().contains("did not take"), "{err}");
        assert_eq!(
            protocol_commands(&log),
            ["ATSP0", "ATTP6", "ATTP7", "ATSP0", "ATSP0"]
        );
        // a set-back the adapter never takes
        let mut setbacks = 0;
        let (port, _) = rigged(SimCar::new(), move |cmd| match cmd {
            "ATSP0" => {
                setbacks += 1;
                (setbacks > 1).then(|| "?".to_string())
            }
            c if c.bytes().all(|b| b.is_ascii_hexdigit()) => {
                Some("SEARCHING...\rUNABLE TO CONNECT".into())
            }
            _ => None,
        });
        let err = Elm::connect_or_uds(port).err().unwrap();
        assert!(err.to_string().contains("did not take ATSP0"), "{err}");
        // errors on the bus during the search: nothing tried at 500 kbit/s
        let (port, log) = rigged(SimCar::new(), |cmd| {
            (cmd == "0100").then(|| "SEARCHING...\rUNABLE TO CONNECT\rERR94".to_string())
        });
        let err = Elm::connect_or_uds(port).err().unwrap();
        assert!(
            err.to_string()
                .contains("reported errors on the bus while it searched"),
            "{err}"
        );
        assert_eq!(protocol_commands(&log), ["ATSP0"]);
        // whatever happened, no protocol was ever set: only ATSP0
        for c in protocol_commands(&log) {
            assert!(!c.starts_with("ATSP") || c == "ATSP0", "{c}");
        }
    }

    /// The simulated adapter, refusing (`?`) each command put in `balk` once; every command is logged.
    struct Balk {
        car: SimCar,
        balk: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        log: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        reply: Vec<u8>,
    }

    impl Port for Balk {
        fn send(&mut self, data: &[u8]) -> io::Result<()> {
            let cmd = String::from_utf8_lossy(data).trim().to_string();
            if !cmd.is_empty() {
                self.log.lock().unwrap().push(cmd.clone());
                let mut balk = self.balk.lock().unwrap();
                if let Some(i) = balk.iter().position(|b| *b == cmd) {
                    balk.remove(i);
                    self.reply = b"?\r\r>".to_vec();
                    return Ok(());
                }
            }
            self.car.send(data)
        }
        fn recv(&mut self, buf: &mut [u8], timeout: Duration) -> io::Result<usize> {
            if !self.reply.is_empty() {
                let n = self.reply.len().min(buf.len());
                buf[..n].copy_from_slice(&self.reply[..n]);
                self.reply.drain(..n);
                return Ok(n);
            }
            self.car.recv(buf, timeout)
        }
    }

    /// Review of ICA-218: a header switch refused halfway (ATSH701 taken, ATCRA709 not; or the way back to the broadcast)
    /// leaves the target unknown, so the next request to the module asked before says its header again and is answered by
    /// that module, not by the one the adapter was left pointing at.
    #[test]
    fn a_header_switch_refused_halfway_is_said_again() {
        let balk = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut elm = Elm::connect(Box::new(Balk {
            car: SimCar::new(),
            balk: balk.clone(),
            log: log.clone(),
            reply: Vec::new(),
        }))
        .unwrap();
        let engine = |e: &mut Elm| e.request_to(0x700, 0x708, &[0x22, 0x1F, 0x01]);
        assert_eq!(engine(&mut elm).unwrap()[0].from, "708");
        balk.lock().unwrap().push("ATCRA709".into());
        assert!(elm.request_to(0x701, 0x709, &[0x22, 0x1F, 0x11]).is_err());
        log.lock().unwrap().clear();
        let a = engine(&mut elm).unwrap();
        assert!(
            log.lock().unwrap().iter().any(|c| c == "ATSH700"),
            "the header said again: {:?}",
            log.lock().unwrap()
        );
        assert_eq!(a[0].from, "708");
        assert_eq!(a[0].data[..3], [0x62, 0x1F, 0x01]);
        // the way back to every module refused halfway: the module's header is said again too
        balk.lock().unwrap().push("ATCRA".into());
        assert!(elm.request(&[0x01, 0x0C]).is_err());
        log.lock().unwrap().clear();
        assert_eq!(engine(&mut elm).unwrap()[0].from, "708");
        assert!(
            log.lock().unwrap().iter().any(|c| c == "ATSH700"),
            "{:?}",
            log.lock().unwrap()
        );
        assert!(balk.lock().unwrap().is_empty(), "both refusals were met");
    }

    /// A port that keeps every command sent through it.
    struct Kept {
        car: SimCar,
        log: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    }

    impl crate::port::Port for Kept {
        fn send(&mut self, data: &[u8]) -> std::io::Result<()> {
            let cmd = String::from_utf8_lossy(data).trim().to_uppercase();
            if !cmd.is_empty() {
                self.log.lock().unwrap().push(cmd);
            }
            self.car.send(data)
        }
        fn recv(&mut self, buf: &mut [u8], timeout: Duration) -> std::io::Result<usize> {
            self.car.recv(buf, timeout)
        }
    }

    type Log = std::sync::Arc<std::sync::Mutex<Vec<String>>>;

    fn kept(car: SimCar) -> (Elm, Log) {
        let log = Log::default();
        let elm = Elm::connect(Box::new(Kept {
            car,
            log: log.clone(),
        }))
        .unwrap();
        log.lock().unwrap().clear();
        (elm, log)
    }

    /// The requests (not the adapter's own commands) in `log`, which is emptied.
    fn requests(log: &Log) -> Vec<String> {
        std::mem::take(&mut *log.lock().unwrap())
            .into_iter()
            .filter(|c| c.bytes().all(|b| b.is_ascii_hexdigit()))
            .collect()
    }

    /// ICA-118, the response-count digit on the simulated adapter: off unless asked for (the requests are as they always
    /// were); on, a standard read carries the number of frames its answer takes (one for one value, three for the six
    /// below), and reads the same values; where two modules answered the connection's first request it never goes out.
    #[test]
    fn the_response_count_digit_goes_out_only_where_one_module_answers() {
        use crate::j1979;
        let six = [0x0C, 0x0D, 0x04, 0x06, 0x07, 0x0E];
        // 41, then 0C and two bytes, then five values of one byte each: 14 bytes, a first frame of 6 and two more
        assert_eq!(j1979::frames_for(&six), 3);
        assert_eq!(j1979::frames_for(&[0x0C]), 1);
        assert_eq!(
            j1979::frames_for(&[0x0C, 0x0D]),
            1,
            "41 0C xx xx 0D xx: 6 bytes"
        );
        assert_eq!(j1979::frames_for(&[0x0C, 0x0D, 0x04]), 2, "8 bytes");
        assert_eq!(j1979::frames_for(&[0x78]), 2, "a 9-byte value");
        assert_eq!(j1979::frames_for(&[]), 0);
        assert_eq!(
            j1979::frames_for(&[0x0C, 0xFE]),
            0,
            "a length not known: no count"
        );
        let read = |e: &mut Elm| -> Vec<(u8, usize)> {
            j1979::read_many(e, &six)
                .unwrap()
                .into_iter()
                .map(|(p, r)| (p, r.len()))
                .collect()
        };
        let (mut elm, log) = kept(SimCar::new().engine_only());
        assert_eq!(elm.counting(), "off");
        let plain = read(&mut elm);
        assert!(plain.iter().all(|v| v.1 == 1), "{plain:?}");
        assert_eq!(requests(&log), ["010C0D0406070E"]);
        elm.count_responses(true);
        elm.take_sent();
        assert_eq!(read(&mut elm), plain, "the same values with the digit");
        assert_eq!(j1979::read(&mut elm, 0x0C).unwrap().len(), 1);
        assert_eq!(requests(&log), ["010C0D0406070E3", "010C1"]);
        assert_eq!(elm.counting(), "on (2 requests carried it)");
        // what went onto the bus is the request: the digit stays in the adapter
        let sent: Vec<Vec<u8>> = elm.take_sent().into_iter().map(|s| s.2).collect();
        assert_eq!(sent, [[&[0x01][..], &six].concat(), vec![0x01, 0x0C]]);
        assert!(elm.take_dropped().is_empty());
        // off again: as before
        elm.count_responses(false);
        read(&mut elm);
        assert_eq!(requests(&log), ["010C0D0406070E"]);
        // the engine and the transmission both answered 0100: the count would cut one of them short
        let (mut elm, log) = kept(SimCar::new());
        elm.count_responses(true);
        assert_eq!(j1979::read(&mut elm, 0x0D).unwrap().len(), 2);
        assert_eq!(requests(&log), ["010D"]);
        assert!(
            elm.counting().contains("more than one module answered"),
            "{}",
            elm.counting()
        );
    }

    /// ICA-118, the digit's fallback: a request that fails with it is asked again at once without it, so its answer is
    /// not lost; three such in a row turn it off for the connection, which is said once. A clone that answers the digit
    /// `?`, and a count that cuts a long answer short.
    #[test]
    fn the_response_count_digit_falls_back_and_turns_itself_off() {
        use crate::j1979;
        let (mut elm, log) = kept(SimCar::new().engine_only().not_counting());
        elm.count_responses(true);
        for _ in 0..3 {
            assert_eq!(j1979::read(&mut elm, 0x0C).unwrap().len(), 1);
        }
        assert_eq!(
            requests(&log),
            ["010C1", "010C", "010C1", "010C", "010C1", "010C"]
        );
        assert!(
            elm.counting().starts_with(
                "turned off: 3 requests in a row failed with it (the last: the adapter said: ?)"
            ),
            "{}",
            elm.counting()
        );
        assert!(elm.counting().ends_with("(3 requests carried it)"));
        let notes = elm.take_dropped();
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(
            notes[0].starts_with("The response-count digit was turned off for this connection"),
            "{notes:?}"
        );
        assert_eq!(j1979::read(&mut elm, 0x0C).unwrap().len(), 1);
        assert_eq!(requests(&log), ["010C"], "off: no digit any more");
        assert!(elm.take_dropped().is_empty(), "said once");

        // a count too small: the adapter prompts after the first frame of three, which does not add up; asked again
        // without the digit the answer is whole
        let (mut elm, log) = kept(SimCar::new().engine_only());
        elm.count_responses(true);
        let long = [0x01, 0x0C, 0x0D, 0x04, 0x06, 0x07, 0x0E];
        let whole = |e: &mut Elm| {
            let a = e.request_counted(&long, 1).unwrap();
            assert_eq!((a.len(), a[0].data.len()), (1, 14), "{a:?}");
        };
        whole(&mut elm);
        whole(&mut elm);
        assert_eq!(
            requests(&log),
            [
                "010C0D0406070E1",
                "010C0D0406070E",
                "010C0D0406070E1",
                "010C0D0406070E"
            ]
        );
        // one that works in between: the run of failures starts again
        elm.request_counted(&[0x01, 0x0C], 1).unwrap();
        whole(&mut elm);
        whole(&mut elm);
        assert!(elm.counting().starts_with("on ("), "{}", elm.counting());
        whole(&mut elm);
        assert!(
            elm.counting()
                .starts_with("turned off: 3 requests in a row failed with it"),
            "{}",
            elm.counting()
        );
        requests(&log);
        whole(&mut elm);
        assert_eq!(requests(&log), ["010C0D0406070E"]);
        // nothing a count can do with: asked as ever
        let (mut elm, log) = kept(SimCar::new().engine_only());
        elm.count_responses(true);
        elm.request_counted(&[0x01, 0x0C], 0).unwrap();
        elm.request_counted(&[0x01, 0x0C], 16).unwrap();
        assert_eq!(requests(&log), ["010C", "010C"]);
        // only a service 01 read carries it, whatever the caller says: the VIN (09 02) and the codes (03) go as ever
        elm.request_counted(&[0x09, 0x02], 3).unwrap();
        elm.request_counted(&[0x03], 1).unwrap();
        assert_eq!(requests(&log), ["0902", "03"]);
        assert_eq!(elm.counting(), "on (0 requests carried it)");
        assert_eq!(elm.take_asked_again(), 0);
    }

    /// ICA-305: BMW's modules begin their answers with the tester's address (F1), not their own: the adapter is told so, the
    /// flow control keeps the module's, and going between 750.40 and 6F1.40 sets it again though the byte sent is the same.
    #[test]
    fn a_bmw_engine_is_read_over_an_adapter() {
        use crate::sim::recording::Recorder;
        let (port, sent) = Recorder::new(SimCar::bmw());
        let mut elm = Elm::connect(Box::new(port)).unwrap();
        crate::sim::reads_as_a_bmw(&mut elm);
        let mut ask = |ext: u8, tx: u32, rx: u32| {
            sent.lock().unwrap().clear();
            elm.set_ext(Some(ext));
            let a = elm.request_to(tx, rx, &[0x22, 0xF1, 0x87]);
            (a, sent.lock().unwrap().join(" ").replace('\r', ""))
        };
        let (_, log) = ask(0x40, 0x750, 0x758);
        assert!(log.contains("ATTA40"), "{log}");
        let (a, log) = ask(0x40, 0x6F1, 0x640);
        assert!(a.unwrap()[0].data.ends_with(b"ICARUS-BMW-FEM"));
        assert!(
            log.contains("ATCEA40 ATTAF1") && log.contains("ATFCSD40300000"),
            "{log}"
        );
        let (_, log) = ask(0x40, 0x750, 0x758);
        assert!(log.contains("ATTA40"), "{log}");
    }
}
