//! A simulated vehicle behind a simulated ELM327 adapter (`--adapter sim`): for trying Icarus without a vehicle, and for the
//! tests. It speaks like a real adapter (echo, headers, spaces, the `>` prompt, ISO-TP frames on CAN 11-bit at 500 kbit/s)
//! and Toyota-like modules (engine, transmission, ABS, airbags, cluster). Its VIN, 5TFICARUSSIM00001, starts like a US-built
//! Toyota truck's but cannot be a real one (real VINs never use I, O or Q).
//!
//! Two other makes' layouts, for the tests (`SimCar::honda`, `SimCar::gm`): a Honda-like vehicle on 29-bit CAN, its modules
//! at 18DAxxF1 answering from 18DAF1xx, and a GM-like one on 11-bit CAN whose transmission answers at 7EA and whose body
//! modules take requests at 24x and answer at 64x. Their module addresses beyond OBD-II's own are made up for the
//! simulation, in each make's published form, and are in no vehicle profile.

use crate::port::Port;
use icarus_core::moddata::capture::{answer_ext, BMW_TESTER};
use std::collections::VecDeque;
use std::io;
use std::time::Duration;

pub const VIN: &str = "5TFICARUSSIM00001";

/// Whether a simulated engine runs now (`SimCar::with_engine`).
pub type Engine = std::sync::Arc<dyn Fn() -> bool + Send + Sync>;

/// The seconds a replayed drive has run (`SimCar::replaying`): the time since the adapter was opened for
/// `sim:replay=FILE`, a count of its own in a test.
pub type Clock = std::sync::Arc<dyn Fn() -> f64 + Send + Sync>;

/// The most that is read of a drive recording to replay.
pub const MAX_DRIVE_BYTES: u64 = 64 << 20;

/// A recorded drive the simulated engine answers from (`sim:replay=FILE`): the recording's columns that are OBD-II
/// values the simulated engine offers, each row holding the last value read by then.
struct DriveReplay {
    /// Each row's seconds since the first, never going back.
    t: Vec<f64>,
    /// (PID, its value at each row; None until the recording first has one).
    values: Vec<(u8, Vec<Option<f64>>)>,
    clock: Clock,
}

impl DriveReplay {
    /// From a recording's text (`drivelog::series`): a column is taken when its name is one of the simulated
    /// engine's values as a recording names it (`"Engine speed [rpm]"`); module values, GPS and every other column are
    /// left alone. An empty cell, or one that is not a number, holds the value before it.
    fn new(text: &str, clock: Clock) -> Result<DriveReplay, String> {
        let s = crate::drivelog::series(text)?;
        let start = s.t.iter().copied().find(|t| t.is_finite()).unwrap_or(0.0);
        let mut last = 0.0f64;
        let t =
            s.t.iter()
                .map(|t| {
                    if t.is_finite() {
                        last = last.max(t - start);
                    }
                    last
                })
                .collect();
        let mut values = Vec::new();
        for pid in ENGINE_PIDS.iter().filter_map(|p| crate::j1979::pid(*p)) {
            let name = format!("{} [{}]", pid.name, pid.unit);
            let Some(col) = s.names.iter().position(|n| *n == name) else {
                continue;
            };
            let mut held = None;
            let rows = s.cols[col]
                .iter()
                .map(|v| {
                    held = v.filter(|x| x.is_finite()).or(held);
                    held
                })
                .collect();
            values.push((pid.pid, rows));
        }
        if values.is_empty() {
            return Err(
                "none of its columns is a live value the simulated engine answers (a drive recording names them \
                 as \"Engine speed [rpm]\", \"Vehicle speed [km/h]\")"
                    .into(),
            );
        }
        Ok(DriveReplay { t, values, clock })
    }

    /// The recording's value of `pid` now: the row whose time the clock has reached, the last row once the drive is
    /// over. None for a value the recording does not have (yet).
    fn value(&self, pid: u8) -> Option<f64> {
        let rows = &self.values.iter().find(|v| v.0 == pid)?.1;
        let now = (self.clock)();
        let row = self.t.partition_point(|t| *t <= now).max(1) - 1;
        rows.get(row).copied().flatten()
    }
}

/// `sim:drive`'s engine: off until this many seconds after the program's first `sim:drive` adapter, running until the
/// second, then off.
pub const DRIVE: [f64; 2] = [6.0, 36.0];

/// One bus for every simulated adapter in this program (ICA-80): a simulated adapter that answers a request puts the request
/// and its answers on it as CAN frames, and one watching the bus (monitor mode) sees them besides the vehicle's own traffic,
/// as an adapter listening on a Y-splitter sees another tool's requests. (the next line's number, the last lines)
static SHARED: std::sync::Mutex<(u64, VecDeque<(u64, String)>)> =
    std::sync::Mutex::new((0, VecDeque::new()));
/// How many frames the shared bus keeps for its listeners.
const SHARED_KEEP: usize = 1024;

fn publish(lines: Vec<String>) {
    let mut g = SHARED.lock().unwrap_or_else(|p| p.into_inner());
    for l in lines {
        let n = g.0;
        g.0 += 1;
        g.1.push_back((n, l));
        if g.1.len() > SHARED_KEEP {
            g.1.pop_front();
        }
    }
}

/// The shared bus's frames from number `seen` on, and the number after them.
fn shared_since(seen: u64) -> (u64, Vec<String>) {
    let g = SHARED.lock().unwrap_or_else(|p| p.into_inner());
    (
        g.0,
        g.1.iter()
            .filter(|(n, _)| *n >= seen)
            .map(|(_, l)| l.clone())
            .collect(),
    )
}

/// The shared bus's next line number: a watch that starts now sees what comes after it.
fn shared_now() -> u64 {
    SHARED.lock().unwrap_or_else(|p| p.into_inner()).0
}

/// The J1939 truck's bus at tick `t` (5 ms each, as `bus_tick`), as an adapter on protocol A shows it with headers and
/// spaces: the 29-bit ID as four bytes, then the data.
fn j1939_tick(t: u64) -> Vec<String> {
    let line = |id: u32, d: &[u8]| {
        let mut b = id.to_be_bytes().to_vec();
        b.extend_from_slice(d);
        b.iter()
            .map(|x| format!("{x:02X}"))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let rpm = ((650.0 + 30.0 * (t as f64 * 0.05).sin()) * 8.0) as u16;
    let mut out = vec![line(
        0x0CF0_0400,
        &[
            0xF0,
            0x7D,
            0x7D,
            rpm as u8,
            (rpm >> 8) as u8,
            0x00,
            0xFF,
            0xFF,
        ],
    )];
    if t.is_multiple_of(20) {
        // ET1: 85 °C; CCVS1: standing still
        out.push(line(
            0x18FE_EE00,
            &[125, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF],
        ));
        out.push(line(
            0x18FE_F100,
            &[0xFF, 0x00, 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF],
        ));
    }
    if t.is_multiple_of(400) {
        // DM1 from the engine, amber lamp on: SPN 110 FMI 0 (3 times), SPN 3251 FMI 16, SPN 157 FMI 4 (twice); 14 bytes,
        // so a BAM: the announcement, then two packets
        out.push(line(0x1CEC_FF00, &[0x20, 14, 0, 2, 0xFF, 0xCA, 0xFE, 0x00]));
        out.push(line(
            0x1CEB_FF00,
            &[1, 0x04, 0xFF, 0x6E, 0x00, 0x00, 0x03, 0xB3],
        ));
        out.push(line(
            0x1CEB_FF00,
            &[2, 0x0C, 0x10, 0x01, 0x9D, 0x00, 0x04, 0x02],
        ));
        // the transmission: no active faults
        out.push(line(
            0x18FE_CA03,
            &[0x00, 0xFF, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xFF],
        ));
    }
    out
}

/// A message as the CAN frames it goes as (ISO-TP: a single frame, or a first frame and consecutive frames), each with its
/// ID and all 8 data bytes, as a bus monitor shows them before formatting.
fn bus_frames(id: u32, payload: &[u8]) -> Vec<String> {
    let idt = if id > 0x7FF {
        format!("{id:08X}")
    } else {
        format!("{id:03X}")
    };
    let line = |mut b: Vec<u8>| {
        b.resize(8, 0);
        format!(
            "{idt} {}",
            b.iter()
                .map(|x| format!("{x:02X}"))
                .collect::<Vec<_>>()
                .join(" ")
        )
    };
    if payload.len() <= 7 {
        return vec![line([&[payload.len() as u8][..], payload].concat())];
    }
    let mut out = vec![line(
        [
            &[
                0x10 | (payload.len() >> 8) as u8 & 0x0F,
                payload.len() as u8,
            ][..],
            &payload[..6],
        ]
        .concat(),
    )];
    for (i, chunk) in payload[6..].chunks(7).enumerate() {
        out.push(line([&[0x20 | ((i + 1) as u8 & 0x0F)][..], chunk].concat()));
    }
    out
}
/// The Honda-like simulation's VIN (Honda's JHM prefix; the I makes it no real VIN).
pub const HONDA_VIN: &str = "JHMICARUSSIM00002";
/// The BMW-like simulation's VIN (made up).
pub const BMW_VIN: &str = "WBAICARUSSIM00003";

/// The simulation's own key for the module at address `a` behind the gateway `g`: above any 11-bit ID.
fn behind(g: u32, a: u8) -> u32 {
    g << 8 | u32::from(a)
}
/// The GM-like simulation's VIN (Chevrolet's 1G1 prefix; the I makes it no real VIN).
pub const GM_VIN: &str = "1G1ICARUSSIM00003";
/// The Ford-like simulation's VIN (Ford's 1FA prefix; the I makes it no real VIN).
pub const FORD_VIN: &str = "1FAICARUSSIM00004";

/// The simulated Subaru's VIN (Subaru's JF2 prefix; the I makes it no real VIN).
pub const SUBARU_VIN: &str = "JF2ICARUSSIM00005";

/// Which maker's layout the simulated vehicle has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Make {
    Toyota,
    /// 29-bit CAN (ISO 15765-4 protocol 7): OBD-II's broadcast 18DB33F1, modules at 18DAxxF1.
    Honda,
    /// 11-bit CAN: the transmission at 7E2/7EA, body modules at 24x answering at 64x.
    Gm,
    /// 11-bit CAN, and body modules on the medium-speed CAN (pins 3 and 11) that an OBDLink switches to.
    Ford,
    /// 11-bit CAN: OBD-II as usual, and every module on the tester's 6F1 by its own address (`BMW_MODULES`, ICA-305).
    Bmw,
    /// A heavy-duty vehicle on J1939 (ICA-94): its modules broadcast parameter groups on 29-bit IDs, watched on protocol A;
    /// only `bus_tick` is its own (OBD-II requests are answered as for the Toyota-like vehicle).
    Truck,
}

/// The Ford-like simulation's modules: (request ID, on the medium-speed CAN). The engine and ABS on the main bus, a body
/// control module and an audio module on the medium-speed one, each answering only on its own bus.
pub const FORD_MODULES: &[(u32, bool)] =
    &[(0x7E0, false), (0x760, false), (0x726, true), (0x727, true)];

/// The BMW-like simulation's modules, by their address on 6F1: engine, transmission, airbags, key and body, gauges, head unit.
pub const BMW_MODULES: &[u8] = &[0x12, 0x18, 0x01, 0x40, 0x60, 0x63];

/// The Honda-like simulation's modules (29-bit request IDs): engine, transmission, stability assist (brakes), power
/// steering, gauges. Only the engine's and the transmission's addresses (10, 18) are OBD-II's usual ones.
pub const HONDA_MODULES: &[u32] = &[0x18DA10F1, 0x18DA18F1, 0x18DA28F1, 0x18DA30F1, 0x18DA60F1];
/// The GM-like simulation's modules: engine, transmission, and two body modules in the 24x range.
pub const GM_MODULES: &[(u32, u32)] = &[
    (0x7E0, 0x7E8),
    (0x7E2, 0x7EA),
    (0x241, 0x641),
    (0x243, 0x643),
];

pub struct SimCar {
    input: Vec<u8>,
    output: VecDeque<u8>,
    echo: bool,
    headers: bool,
    spaces: bool,
    tick: u32,
    /// Where requests go (ATSH): 7DF (18DB33F1 on 29-bit CAN) is OBD's broadcast to all modules, anything else one module.
    header: u32,
    /// The 29-bit header's priority byte (ATCP; 18 by default).
    priority: u32,
    /// Only answers from this ID are shown (ATCRA).
    filter: Option<u32>,
    /// Whose layout: Toyota's unless a test asks for another (`honda`, `gm`, `ford`).
    make: Make,
    /// On the medium-speed CAN (`STP53` on an STN chip; `ATSP` or `ATZ` goes back).
    ms: bool,
    /// The instrument cluster answers its first trouble-code request with "response pending" (7F 19 78).
    meter_busy: bool,
    /// The engine's UDS side (700) answers its first `22 1F02` with "response pending" (7F 22 78).
    data_busy: bool,
    /// A module that answers every data read (22) with "busy, repeat request" (7F 22 21): `busy_module`.
    busy_data: Option<u32>,
    /// The engine computer was reflashed (`reflashed`): another calibration and software number, and a software
    /// version it answers where it refused before.
    reflashed: bool,
    /// The engine runs (`sim`), or the ignition is on with the engine off (`sim:off`).
    engine_on: bool,
    /// The engine is revved up and down instead of idling (`revving`).
    revving: bool,
    /// Whether the engine runs, asked before each command (`with_engine`, `drive`): a drive's engine off, then running,
    /// then off again, for recording by itself (ICA-208).
    engine_from: Option<Engine>,
    /// The adapter's link dies after this many more commands (`dying_after`): unplugged, or a Bluetooth link lost.
    dies_in: Option<u32>,
    /// How many times `22 1F07` was answered: the brake pedal is pressed for its 30th to 59th answers and its 90th to
    /// 119th (as if someone pressed it twice), for naming by marks (`naming`).
    brake_reads: u32,
    /// Modules in the extended diagnostic session (10 03), which UDS output control needs.
    extended: std::collections::HashSet<u32>,
    /// (module, session) a module refuses with 7F 10 22 (`refusing_session`, ICA-189).
    session_refused: Vec<(u32, u8)>,
    /// Modules that enter the extended session on 10 03 but whose answer is lost (`opening_the_session_silently`).
    session_silent: Vec<u32>,
    /// Modules that answer 10 03 with another session echoed (50 01), entering none (`echoing_another_session`).
    session_misechoed: Vec<u32>,
    /// (module, identifier) a module refuses with 7F 22 31 inside the extended session (`refusing_in_session`).
    refused_in_session: Vec<(u32, u16)>,
    /// Modules whose data reads fail at the adapter (BUFFER FULL) once in the extended session (`failing_in_session`).
    failing_in_session: Vec<u32>,
    /// Outputs driven by a test: (module, identifier) -> control state.
    driven: std::collections::HashMap<(u32, u16), Vec<u8>>,
    /// Modules whose codes were cleared (OBD-II 04 clears the engine and transmission; UDS/KWP 14 one module).
    cleared: std::collections::HashSet<u32>,
    /// In monitor mode (ATMA/STMA): the bus tick, frames streamed until any byte arrives.
    monitoring: Option<u64>,
    /// The monitor's CAN filter (ATCF) and mask (ATCM): a watched frame shows when its ID matches the filter in the mask's bits;
    /// a mask of 0 shows every frame. ATCRA and ATZ put both back.
    cf: u32,
    cm: u32,
    /// The STN's pass filter (STFAP pattern, mask) for its own monitor, STMA (ATMA follows ATCF/ATCM); STFCP clears it.
    sf: u32,
    sm: u32,
    /// The monitor running is the STN's (STMA or STM).
    stma: bool,
    /// It is STM, which follows the STN's pass filter; STMA shows everything.
    stm_filtered: bool,
    /// Module settings (`sim::settings`): (module, identifier) -> value.
    settings: std::collections::HashMap<(u32, u16), Vec<u8>>,
    /// The cluster takes the next write to A002 (6E) but keeps it with these bits flipped: a module that does not keep
    /// what it is sent (`keeping_a002_flipped`).
    a002_flip: Option<u8>,
    /// Service routines started (module, routine), whose results are then ready (`sim::services`).
    routines: std::collections::HashSet<(u32, u16)>,
    /// CAN auto-formatting (ATCAF, on by default): requests get ISO-TP's length byte added, and in monitor mode a frame whose
    /// first byte is 01-07 is read as an ISO-TP single frame and cut to that length, as a real adapter does.
    caf: bool,
    /// Silent monitoring (ATCSM, on by default): off, a real adapter would acknowledge every frame it watches.
    csm: bool,
    /// The adapter has an STN chip (an OBDLink): it answers STI, and has its own CAN monitoring mode (STCMM).
    stn: bool,
    /// The fuel system in open loop (01 PID 03: 04, open loop for driving conditions), for the health check's trims.
    open_loop: bool,
    /// The STN chip's CAN monitoring mode (STCMM): 0 receive-only (its default), 1 a normal node that acknowledges frames.
    cmm: u8,
    /// Silent monitoring is off when the adapter starts and after every ATZ (ATCSM0, and STCMM1 on an STN chip), as another
    /// program could have left it: only Icarus asking for it can make the adapter watch silently.
    loud: bool,
    /// The adapter watched the bus while not silent: it would have acknowledged frames.
    pub acked: bool,
    /// The VIN it answers (`VIN`, unless a test gives another vehicle's).
    vin: String,
    /// VINs to answer in turn instead, one each OBD-II VIN request (the last one kept): a VIN that reads differently from
    /// one request to the next (`with_vins`).
    vins: Vec<String>,
    /// The extended address byte the adapter puts first in each frame (ATCEA hh), for the modules behind the gateway at
    /// 750 (Toyota's body module 40, the tire pressure module 2A), which answer from 758 with the same byte first.
    cea: Option<u8>,
    /// The tester address (ATTA hh): with ATCEA on, only the frames with this byte first are passed on.
    tester: u8,
    /// How long the adapter waits for an answer, in steps of 4 ms (ATST hh).
    wait: u8,
    /// The flow control it sends for a long answer, as given (ATFCSD, once ATFCSM1 says to use it).
    flow: (String, bool),
    /// While watching: the shared bus's next line this adapter has not shown yet.
    bus_seen: u64,
    /// A second adapter on the same bus (`sim:listen`): its watch also shows the shared bus.
    listener: bool,
    /// Modules a test adds (`with_module`): (request ID, answer ID), answering anywhere, not only at the request ID + 8.
    odd: Vec<(u32, u32)>,
    /// Messages other nodes send while a tester present is answered (`with_chatter`): (sender, message).
    chatter: Vec<(u32, Vec<u8>)>,
    /// As-built blocks a test gives modules (`with_block`): (request ID, the last identifier's low byte), DE00 on.
    blocks: Vec<(u32, u8)>,
    /// Messages other nodes send once, while the first tester present to a request ID is answered (`with_chatter_once`):
    /// (that request ID, sender, message).
    once: Vec<(u32, u32, Vec<u8>)>,
    /// The adapter takes a receive filter and mask, or an STN pass filter, and then shows no answer through them
    /// (`with_wide_filter_deaf`).
    wide_deaf: bool,
    /// Trouble codes a test gives a module in place of its own (`with_codes`): (request ID, the codes as it sends them).
    codes_for: Vec<(u32, Vec<u8>)>,
    /// The engine refuses every output test it is asked to start with this code (`refusing_outputs`), past Icarus's own
    /// checks: a condition only the module knows (not in Park, the engine running).
    outputs_refused: Option<u8>,
    /// Modules that support no status bits (`with_no_status_bits`): they answer `19 02` with availability 00 and every code.
    no_status_bits: Vec<u32>,
    /// The serial line between the adapter and the computer (`on_serial`), when modelled: its speed on each side, the
    /// adapter's transmit buffer while it watches, and a speed change under way. None: a link with no speed, which carries
    /// whatever the adapter says at once.
    serial: Option<SerialLine>,
    /// The bus is busy (`busy_bus`): eight more frames every tick, about 2000 frames a second in all.
    busy: bool,
    /// A plain ELM327 that knows `ATBRD` (`knowing_brd`); the default clone answers it `?`. An STN chip always knows it.
    brd: bool,
    /// The adapter answers a speed change OK and then stays where it was, saying nothing more (`lying_about_speed`).
    brd_lies: bool,
    /// The status bits a module supports (`with_availability`), where a test gives it fewer than all (FF).
    availability: Vec<(u32, u8)>,
    /// The OBD standard the engine says the vehicle meets (01 PID 1C): OBD-II as CARB defines it (01), unless a test gives
    /// another (`with_obd_standard`).
    obd_standard: u8,
    /// What the engine has counted since its codes were last cleared (`since_clear`): (km, warm-ups, engine minutes), given
    /// by 01 PIDs 31, 30 and 4E, with the check-engine light's own distance and time (21, 4D). None: the engine does not
    /// offer them, as the simulated vehicle did before ICA-174.
    since_clear: Option<(u16, u8, u16)>,
    /// OBD-II codes a test gives the engine in place of its own (`with_obd_codes`): (stored, pending), two bytes a code.
    obd_codes: Option<(Vec<u8>, Vec<u8>)>,
    /// A diesel engine with EGR (`diesel`, `sim:diesel`, ICA-96): commanded EGR 40 % against 25 % actual (01 PIDs 2C, 2D, 69),
    /// the EGR temperature (6B), two EGR results in Mode 06 (MID 31, one failing, one close to its
    /// limit), P0401 stored and P0404 pending.
    diesel: bool,
    /// The engine computer answers Subaru's SSM reads (`subaru`, `sim:subaru`, ICA-284), as `ssm::made_up` has them.
    ssm: bool,
    /// Its engine computer answers SSM on the K-line only (`subaru_kline`), and what the adapter has been set to for it.
    ssm_kline_only: bool,
    ssm_set: Vec<String>,
    /// The engine keeps no misfire tests among its on-board test results (`without_misfire_tests`): no MID A1-A7.
    no_misfire_tests: bool,
    /// The voltages the battery pin reads, one a measurement, the last one from then on (`with_battery`); empty: 12.6 V.
    battery: std::collections::VecDeque<f64>,
    /// Only the engine answers OBD-II's broadcasts (`engine_only`); by default the transmission answers some too.
    engine_only: bool,
    /// A clone that does not know the response-count digit after a request (`not_counting`) and answers it `?`.
    no_count: bool,
    /// A recorded drive the engine's live values come from (`replaying`); every other value is the simulation's own.
    replay: Option<DriveReplay>,
    /// A bench engine computer in place of the engine's (`bench`, `sim:bench`): it answers the engine's addresses and
    /// OBD-II's broadcast, and on the bench nothing else answers.
    bench: Option<crate::simecu::BenchEcu>,
    /// Modules that keep another VIN than the vehicle's at 22 F190 (`with_module_vin`): (request ID, that VIN).
    module_vins: Vec<(u32, String)>,
    /// The vehicle is on OBD over UDS (`on_uds_obd`, `sim:j1979-2`, ICA-188): its modules answer the reads SAE J1979-2
    /// has in place of OBD-II's services, and nothing to OBD-II's own.
    uds_obd: bool,
    /// The adapter searches for the protocol with the next request (ATSP0, and after ATZ), as an ELM327 does: on OBD
    /// over UDS a request nothing answers then ends in "UNABLE TO CONNECT".
    searching: bool,
    /// The protocol was chosen by the automatic search (ATSP0, ATTP A6..., and after ATZ), not set or tried alone
    /// (ATTP6): ATDPN answers with an "A" first, as an ELM327's automatic option stays on once its search has found the
    /// protocol.
    auto: bool,
    /// The memory function (ICA-238; the ELM327 data sheet's "M0 and M1"): on at power-up and after every reset, as an
    /// ELM327 with its pin 5 high (an OBDLink's default is on too), off after `ATM0` until the next reset or `ATM1`.
    memory: bool,
    /// The protocol kept in the adapter's memory as its default (its EEPROM): "0", the automatic search, from the
    /// factory; a number set by `ATSP n` whatever the memory function says, or tried by `ATTP n` and found valid with it
    /// on (an answer, on the protocol the simulated vehicle is on); "A" and a number when a search found that protocol
    /// with it on (the search stays on). `ATSP 0` (`A0`, `0A`) writes nothing; `ATSP 00` writes "0". A reset starts on
    /// it.
    stored: String,
    /// The protocol set or tried by its number, not by a search (None while searching): what a try found valid stores.
    tried: Option<String>,
    /// No answer yet since the protocol was set, tried or reset: the first answer is when it is found valid.
    unproven: bool,
    /// The adapter is on 29-bit CAN (protocol 7) though the vehicle's own OBD-II is on another (`ATTP7`, ICA-64): only
    /// the 29-bit modules a test added (`with_module`) answer then, and none of the 11-bit ones.
    on29: bool,
    /// A vehicle older than CAN (`pre_can`, ICA-11 and ICA-171): the protocol it is on (1 to 5, as ATDPN numbers it) and
    /// whether the adapter's automatic search finds it (`hidden_from_search`: an ELM327's search can miss a K-line or
    /// J1850 vehicle). Its modules answer as one engine computer, in the form that protocol has: header bytes, the data,
    /// a checksum byte, and service 06 in the form before CAN's (`legacy_06`).
    legacy: Option<(u8, bool)>,
    /// Modules that speak only GM's GMLAN (`with_gmlan_module`, ICA-65): (request ID, the codes as `A9 81` gives them).
    gmlan: Vec<(u32, Vec<u8>)>,
}

/// What the simulated adapter answers ATI (and ATZ).
const ELM_ID: &str = "ELM327 v1.5";
/// The tester address an adapter starts with (ELM327 data sheet, PP 06), and its wait for an answer (PP 03: 0.2 s, in
/// steps of 4 ms).
const TESTER: u8 = 0xF1;
const ADAPTER_WAIT: u8 = 0x32;
/// How long the modules behind the gateway take to answer, in ms: the longest my truck's tire module took (2026-12-23).
const GATEWAY_ANSWER_MS: u32 = 240;
/// What the simulated STN chip answers STI.
const STI: &str = "STN2255 v5.10.3";
/// What the simulated STN chip answers STDI (its device line).
pub(crate) const STDI: &str = "OBDLink MX+ r2.3 (simulated)";

/// How many bytes the simulated adapter's transmit buffer holds while it watches. Made up: the ELM327 datasheet gives the
/// ELM327's as 512 bytes, and I have no published size for the STN's; with this one the simulated EX on a busy bus stops
/// after about 180 frames at 115200, as the truck's did after about 200.
pub const SIM_BUFFER: usize = 4096;

/// How long the simulated adapter waits for the carriage return that confirms a new speed before it goes back to the old
/// one. A real adapter waits 75 ms (ATBRT/STBRT); the simulation waits longer so a busy test machine does not fail a
/// handshake made in the right order, which is what it checks.
const SIM_BRT: Duration = Duration::from_secs(1);

/// Speeds the simulated adapter can make: the usual ones up to 2 Mbaud.
const SIM_SPEEDS: [u32; 11] = [
    9_600, 19_200, 38_400, 57_600, 115_200, 230_400, 460_800, 500_000, 921_600, 1_000_000,
    2_000_000,
];

/// Whether protocol `p`, as an `ATSP`/`ATTP` command gives it, is protocol number `digit` (ICA-238): "6" is 6, and so
/// is "A6" (6 tried first, then a search); "A" alone is protocol A, J1939, not an empty number.
fn on_protocol(p: &str, digit: &str) -> bool {
    let n = match p.strip_prefix('A') {
        Some(rest) if rest.len() == 1 && rest.chars().all(|c| c.is_ascii_hexdigit()) => rest,
        _ => p,
    };
    n == digit
}

/// Two ends of a serial line understand each other when their speeds are within 3% (an ELM327's `ATBRD 23` makes
/// 114.3 kbps against the computer's 115200).
fn close(a: u32, b: u32) -> bool {
    a.abs_diff(b) as u64 * 100 <= a.max(b) as u64 * 3
}

/// The serial line between the simulated adapter and the computer (`SimCar::on_serial`).
struct SerialLine {
    /// The adapter's speed after power-on and after ATZ.
    power_on: u32,
    /// The adapter's speed now.
    adapter: u32,
    /// The computer's side (`Port::set_speed`).
    host: u32,
    /// What the adapter has to send while it watches, waiting for the line: it goes out at the adapter's speed, one
    /// tick's worth (5 ms) a tick, and when the bus brings more than the buffer holds the adapter stops with BUFFER FULL.
    buffer: VecDeque<u8>,
    /// A speed change under way (ATBRD/STBR): (the old speed, the new one, how far it has got).
    switch: Option<(u32, u32, Switching)>,
}

#[derive(Clone, Copy)]
enum Switching {
    /// OK said at the old speed, going out.
    Saying,
    /// The ID string sent at the new speed at this moment; waiting for the carriage return.
    Waiting(std::time::Instant),
}

/// What an older vehicle's engine answers service 06 (`SimCar::pre_can`; made up): the test IDs it has (a support map at
/// 00), and for each the results as the form before CAN has them, one message a result: `46 <TID> <TLT and CID> <value>
/// <limit>`, the test limit type in the top bit of the second byte (0 a maximum, 1 a minimum) and the component in the
/// others. Test 01 at components 01 and 02, test 05 at 01 (the oxygen sensors' switching).
fn legacy_06(tid: u8) -> Vec<Vec<u8>> {
    match tid {
        0x00 => vec![vec![0x46, 0x00, 0x88, 0x00, 0x00, 0x00]],
        0x01 => vec![
            vec![0x46, 0x01, 0x01, 0x01, 0x6A, 0x01, 0xC2],
            vec![0x46, 0x01, 0x02, 0x01, 0xD0, 0x01, 0xC2],
        ],
        0x05 => vec![vec![0x46, 0x05, 0x81, 0x00, 0x2A, 0x00, 0x20]],
        _ => vec![],
    }
}

/// The simulated engine's codes at 700 (UDS, `19 02 FF`): codes it can set, none failed (made up; ICA-207).
const SUPPORTED_ONLY_ENGINE: &[u8] = &[
    0x01, 0x00, 0x00, 0x50, // P0100 not tested since cleared, not tested this cycle
    0x01, 0x01, 0x00, 0x50, // P0101
    0x01, 0x10, 0x00, 0x10, // P0110 not tested since cleared
    0x01, 0x15, 0x00, 0x50, // P0115
    0x01, 0x20, 0x00, 0x40, // P0120 not tested this cycle
    0x03, 0x00, 0x00, 0x50, // P0300
];

/// The simulated transmission's codes at 701, likewise none failed.
const SUPPORTED_ONLY_TRANSMISSION: &[u8] = &[
    0x07, 0x05, 0x00, 0x50, // P0705
    0x07, 0x10, 0x00, 0x50, // P0710
    0x07, 0x15, 0x00, 0x10, // P0715
    0x07, 0x50, 0x00, 0x40, // P0750
];

/// A UDS service the simulated modules know: its identifier, the shortest request it takes (the identifier and, for a
/// service with sub-functions, the sub-function), its sub-functions (none: a service without them), and whether only the
/// extended session (10 03) takes it at all.
pub(crate) struct UdsService {
    pub(crate) sid: u8,
    pub(crate) min_len: usize,
    pub(crate) subs: &'static [u8],
    pub(crate) extended_only: bool,
}

/// The services every simulated UDS module takes (diagnostic session control, ECU reset, clearing and reading codes,
/// reading identifiers, routines, tester present); `module_takes` adds the ones a single module has.
const UDS_SERVICES: &[UdsService] = &[
    UdsService {
        sid: 0x10,
        min_len: 2,
        subs: &[0x01, 0x03],
        extended_only: false,
    },
    UdsService {
        sid: 0x11,
        min_len: 2,
        subs: &[0x01, 0x03],
        extended_only: false,
    },
    UdsService {
        sid: 0x14,
        min_len: 4,
        subs: &[],
        extended_only: false,
    },
    UdsService {
        sid: 0x19,
        min_len: 2,
        subs: &[0x02, 0x03, 0x04, 0x0A],
        extended_only: false,
    },
    UdsService {
        sid: 0x22,
        min_len: 3,
        subs: &[],
        extended_only: false,
    },
    UdsService {
        sid: 0x31,
        min_len: 4,
        subs: &[0x01, 0x02, 0x03],
        extended_only: false,
    },
    UdsService {
        sid: 0x3E,
        min_len: 2,
        subs: &[0x00],
        extended_only: false,
    },
];

/// The services one module has beside `UDS_SERVICES`, or has its own way: OBD-II's 01 at the engine, a local identifier
/// (21) and output control (2F) at 7E0, writing identifiers (2E, extended session only) at the cluster; and the main body
/// module behind the gateway (`NO_SNAPSHOTS`) reads its codes (19 02) but keeps no snapshot records, so it has neither
/// 19 03 nor 19 04 (ICA-176), and it does not list the codes it can set either (no 19 0A, ICA-125).
fn module_takes(tx: u32, engine: u32, sid: u8) -> Option<UdsService> {
    let (min_len, extended_only, subs): (usize, bool, &'static [u8]) = match sid {
        0x01 if tx == engine => (2, false, &[]),
        0x21 if tx == 0x7E0 => (2, false, &[]),
        0x2F if tx == 0x7E0 || tx == NO_SNAPSHOTS => (4, false, &[]),
        0x2E if tx == 0x7C0 || tx == NO_SNAPSHOTS => (4, true, &[]),
        0x19 if tx == NO_SNAPSHOTS => (2, false, &[0x02]),
        _ => return None,
    };
    Some(UdsService {
        sid,
        min_len,
        subs,
        extended_only,
    })
}

/// The simulated module that keeps no snapshot records: the main body module behind Toyota's gateway (750, address 40).
/// It refuses `19 03`, `19 04` and `19 0A` with "sub-function not supported" (12), as a module without them does.
pub const NO_SNAPSHOTS: u32 = 0x7_5040;

/// The service 09 info types the simulated engine answers (`SimCar::broadcast`): what its answer to info type 00 lists
/// (ICA-125).
const ENGINE_INFO: &[u8] = &[0x02, 0x04, 0x06, 0x08, 0x0A];
/// The simulated transmission's, likewise.
const TCM_INFO: &[u8] = &[0x04, 0x0A];

/// Two codes every simulated UDS module can set beside its own (`19 0A`, ICA-125; made up): U0100 and U0121, not tested.
const ALSO_SETTABLE: &[u8] = &[0xC1, 0x00, 0x00, 0x50, 0xC1, 0x21, 0x00, 0x50];

/// The local identifiers the simulated engine at 7E0 lists in its Toyota-style bit maps (`21 00`, `21 20`...; ICA-125).
/// Made up, as everything `local_id` answers is: no vehicle's identifiers or bytes.
const LOCAL_LISTED: &[u8] = &[0x03, 0x05, 0x25, 0xA7, 0xC2];

/// The simulated engine's answer to `21 <id>` at 7E0 (what follows `61 <id>`), or the code it refuses with (ICA-125).
///
/// The bit maps are four bytes numbered as OBD-II's PID maps are: the top bit of the first byte is the identifier after
/// the map's own, the lowest bit of the last byte the next map, 20 further on. 00, 20, 40, 60, 80, A0 and C0 form a
/// chain, each listing the `LOCAL_LISTED` identifiers in its range and, while a listed one lies further on, the next
/// map. C0 lists no next map, and E0 is not there.
///
/// Besides the listed identifiers, 04 answers though no map lists it, and 26 is there but kept behind security access
/// (33).
fn local_id(id: u8) -> Result<Vec<u8>, u8> {
    let chain_end = LOCAL_LISTED.iter().copied().max().unwrap_or(0);
    match id {
        base if base % 0x20 == 0 && (base == 0 || base < chain_end) => {
            let mut listed = LOCAL_LISTED.to_vec();
            if chain_end as u16 > base as u16 + 0x20 {
                listed.push(base + 0x20);
            }
            Ok(SimCar::bitmap(&listed, base).to_vec())
        }
        0x03 => Ok(vec![0x12, 0x34]),
        0x04 => Ok(vec![0x0A, 0x0B, 0x0C]),
        0x05 => Ok(vec![0x00]),
        0x25 => Ok(vec![0x01, 0x02, 0x03]),
        0x26 => Err(0x33),
        // idle speed control 30 % (x2), a status byte
        0xA7 => Ok(vec![60, 0x80]),
        0xC2 => Ok(vec![0x7F]),
        _ => Err(0x31),
    }
}

/// The simulated modules' snapshot records (UDS freeze frames, ICA-176; made up): what `19 04 <code> FF` gives after the
/// code and its status, for the module at `tx`. Each record is its number, how many identifiers it holds, then each
/// identifier and its data, with nothing between them to say where one ends.
///
/// The engine's UDS side (700) keeps two: record 01 with the long 1F01 (the one identifier its module-data file gives a
/// sample answer, and so a length), and record 02 with 1F01 again, an identifier no file has (1F30, three bytes) and
/// 1F06 after it. Every other module keeps one record of two identifiers no file has (1F40, 1F41).
fn snapshot_records(tx: u32) -> Vec<u8> {
    if tx != 0x700 {
        return vec![0x01, 0x02, 0x1F, 0x40, 0x21, 0x98, 0x1F, 0x41, 0x82];
    }
    // 1F01 as it is read (20 bytes): coolant and intake air (+40), engine speed (x4), road speed, knock correction
    // (signed, x2), battery (x10), the calibration tag and padding
    let long = |coolant: u8, air: u8, rpm: u16, kmh: u8, knock: i8, volts: u8| {
        let mut d = vec![0x1F, 0x01, coolant, air];
        d.extend((rpm * 4).to_be_bytes());
        d.extend([kmh, knock as u8, volts]);
        d.extend(b"ICARUS");
        d.extend([0u8; 7]);
        d
    };
    // record 01, when the code first set: 85 C, 20 C, 1,800 rpm, 60 km/h, no knock correction, 14.0 V
    let mut d = vec![0x01, 0x01];
    d.extend(long(125, 60, 1800, 60, 0, 140));
    // record 02, the latest: 90 C, 24 C, 2,150 rpm, 72 km/h, -1.0 degrees, 13.9 V; then 1F30 and 1F06
    d.extend([0x02, 0x03]);
    d.extend(long(130, 64, 2150, 72, -2, 139));
    d.extend([0x1F, 0x30, 0x12, 0x34, 0x56]);
    d.extend([0x1F, 0x06, 0x01, 0x10, 0xCC, 0x5A]);
    d
}

/// The bytes of the simulated engine's first snapshot record at 700 (`snapshot_records`): its number, its count, one
/// identifier of 20 bytes.
const FIRST_RECORD: usize = 2 + 2 + 20;

/// Services whose sub-function byte carries ISO 14229-1's "suppress positive response" bit (80): with it set, the module
/// does what it is asked and answers only a refusal.
pub(crate) const SUPPRESSIBLE: &[u8] = &[0x10, 0x11, 0x31, 0x3E];

/// How a simulated UDS module refuses `req` before it looks at what is asked, in ISO 14229-1's order of checks (its
/// general server response behaviour): the service unknown (11); not in the active session (7F); shorter than the service
/// takes (13); the sub-function unknown (12; 7E would be one known but not in this session, which none of these is);
/// the message's length wrong for that sub-function or service (13). Security access (33) never comes first: no simulated
/// service needs it. What a service checks after these, in ISO's order (its conditions 22, the request sequence 24, a
/// value out of range 31), is its own answer's. `req` has the suppress bit taken off its sub-function already.
pub(crate) fn iso_refusal(svc: Option<&UdsService>, req: &[u8], extended: bool) -> Option<u8> {
    let Some(svc) = svc else { return Some(0x11) };
    if svc.extended_only && !extended {
        return Some(0x7F);
    }
    if req.len() < svc.min_len {
        return Some(0x13);
    }
    if !svc.subs.is_empty() && !svc.subs.contains(&req[1]) {
        return Some(0x12);
    }
    let length_right = match (svc.sid, req.len()) {
        (0x10 | 0x11 | 0x3E, n) => n == 2,
        // 19 02 and its status mask; 19 03 and 19 0A alone; 19 04, the code's three bytes and the record number
        (0x19, n) => {
            n == match req[1] {
                0x03 | 0x0A => 2,
                0x04 => 6,
                _ => 3,
            }
        }
        (0x14, n) => n == 4,     // the group of codes, three bytes
        (0x22, n) => n % 2 == 1, // identifiers of two bytes each
        _ => true,
    };
    (!length_right).then_some(0x13)
}

impl Default for SimCar {
    fn default() -> Self {
        Self::new()
    }
}

const ENGINE_PIDS: &[u8] = &[
    0x01, 0x03, 0x04, 0x05, 0x06, 0x07, 0x0B, 0x0C, 0x0D, 0x0E, 0x0F, 0x10, 0x11, 0x14, 0x15, 0x1C,
    0x1F, 0x20, 0x2F, 0x33, 0x3C, 0x40, 0x41, 0x42, 0x44, 0x46, 0x49,
];
/// The values a vehicle that counts since its codes were cleared offers besides (`since_clear`): the check-engine
/// light's distance and time (21, 4D), warm-ups, distance and time since the clear (30, 31, 4E).
const SINCE_CLEAR_PIDS: &[u8] = &[0x21, 0x30, 0x31, 0x4D, 0x4E];
const TCM_PIDS: &[u8] = &[0x0D];

impl SimCar {
    pub fn new() -> SimCar {
        SimCar {
            input: Vec::new(),
            output: VecDeque::new(),
            echo: true,
            headers: false,
            spaces: true,
            tick: 0,
            header: 0x7DF,
            priority: 0x18,
            filter: None,
            make: Make::Toyota,
            ms: false,
            meter_busy: true,
            data_busy: true,
            busy_data: None,
            reflashed: false,
            engine_on: true,
            revving: false,
            engine_from: None,
            dies_in: None,
            brake_reads: 0,
            extended: Default::default(),
            session_refused: Vec::new(),
            session_silent: Vec::new(),
            session_misechoed: Vec::new(),
            refused_in_session: Vec::new(),
            failing_in_session: Vec::new(),
            driven: Default::default(),
            cleared: Default::default(),
            monitoring: None,
            cf: 0,
            cm: 0,
            sf: 0,
            sm: 0,
            stma: false,
            stm_filtered: false,
            routines: Default::default(),
            // A002: the auto door lock on (bit 0) and the interior light's short fade (bits 2-3: 01), the dome lamp
            // delay 0 s (bits 4-7); A003: the speed warning at 100 km/h (00 64); A004: the cabin temperature at start
            // 21.0 °C (42 half degrees)
            settings: [
                ((0x7C0, 0xA001), vec![0x01]),
                ((0x7C0, 0xA002), vec![0x05]),
                ((0x7C0, 0xA003), vec![0x00, 0x64]),
                ((0x7C0, 0xA004), vec![42]),
                ((0x7B0, 0x20), vec![0x00]),
                // the main body module's, behind the gateway (ICA-275): the dome light with the doors
                ((NO_SNAPSHOTS, 0xA101), vec![0x01]),
            ]
            .into_iter()
            .collect(),
            a002_flip: None,
            caf: true,
            csm: true,
            stn: false,
            open_loop: false,
            cmm: 0,
            loud: false,
            acked: false,
            vin: VIN.to_string(),
            vins: Vec::new(),
            cea: None,
            tester: TESTER,
            wait: ADAPTER_WAIT,
            flow: (String::new(), false),
            bus_seen: 0,
            listener: false,
            odd: Vec::new(),
            chatter: Vec::new(),
            blocks: Vec::new(),
            once: Vec::new(),
            wide_deaf: false,
            codes_for: Vec::new(),
            outputs_refused: None,
            no_status_bits: Vec::new(),
            serial: None,
            busy: false,
            brd: false,
            brd_lies: false,
            availability: Vec::new(),
            obd_standard: 0x01,
            since_clear: None,
            obd_codes: None,
            no_misfire_tests: false,
            diesel: false,
            ssm: false,
            ssm_kline_only: false,
            ssm_set: Vec::new(),
            battery: Default::default(),
            engine_only: false,
            no_count: false,
            replay: None,
            bench: None,
            module_vins: Vec::new(),
            uds_obd: false,
            searching: true,
            auto: true,
            memory: true,
            stored: "0".into(),
            tried: None,
            unproven: true,
            on29: false,
            gmlan: Vec::new(),
            legacy: None,
        }
    }

    /// The same vehicle on OBD over UDS (SAE J1979-2, `sim:j1979-2`, ICA-188): the engine and the transmission answer
    /// to every module at once only `22 F4xx` (the live values service 01 would give, the same bytes), `22 F8xx` (the
    /// vehicle information of service 09: VIN, calibration IDs, CVNs, names), and service 19's `42`, `55` and `56` of the
    /// emissions group (codes by status and severity, permanent codes, codes by readiness group), and nothing to OBD-II's
    /// own services, so an adapter searching for the protocol with `01 00` finds none. The modules' own addresses answer
    /// as `sim`'s do. The codes and readiness are made up (`uds_obd_broadcast`); the layouts are J1979-2's as I remember
    /// them, from memory and not from its text.
    pub fn on_uds_obd() -> SimCar {
        SimCar {
            uds_obd: true,
            ..SimCar::new()
        }
    }

    /// The same vehicle answering its OBD-II live values from a drive recording (`sim:replay=FILE`, ICA-127): `text`
    /// is the recording (Icarus's own CSV, `drive.rs`), and `clock` says how many seconds of it have gone by. Each
    /// value the recording has is answered from the row of that time, holding the last one read; everything the
    /// recording does not have (the VIN, codes, the modules, a value with no column) stays the simulation's own.
    pub fn replaying(self, text: &str, clock: Clock) -> Result<SimCar, String> {
        Ok(SimCar {
            replay: Some(DriveReplay::new(text, clock)?),
            ..self
        })
    }

    /// `replaying` the recording in the file at `path` (the file named, and no other), in the time since now.
    pub fn replaying_file(path: &std::path::Path) -> Result<SimCar, String> {
        let bytes = crate::replay::file_bytes(path, MAX_DRIVE_BYTES)?;
        let text =
            String::from_utf8(bytes).map_err(|_| "not a drive recording (not text)".to_string())?;
        let start = std::time::Instant::now();
        SimCar::new()
            .replaying(
                &text,
                std::sync::Arc::new(move || start.elapsed().as_secs_f64()),
            )
            .map_err(|why| format!("not a drive recording to replay: {why}"))
    }

    /// A bench engine computer (`sim:bench`, ICA-151, `simecu`): set up as `setup` says, the ignition on and no engine
    /// turning. In its `vehicle` variant the simulated vehicle's other modules answer around it.
    pub fn bench(setup: crate::simecu::Bench) -> SimCar {
        SimCar {
            stn: setup.obdlink,
            bench: Some(crate::simecu::BenchEcu::new(setup)),
            engine_on: false,
            ..SimCar::new()
        }
    }

    /// The bench ECM's fault state (`simecu::EcuState`), shared, so a test can do what an outside tool did to it
    /// (`EcuState::act`) after the car is handed to an adapter; None when this is no bench.
    pub fn bench_state(&self) -> Option<std::sync::Arc<std::sync::Mutex<crate::simecu::EcuState>>> {
        self.bench.as_ref().map(|b| b.state())
    }

    /// What an adapter measures at the OBD port's battery pin now (`ATRV`, a J2534 device's battery reading): the
    /// simulated vehicle's 12.6 V, or a bench's supply (`simecu::Supply`; None when the reading fails).
    pub(crate) fn battery_volts(&mut self) -> Option<f64> {
        match self.bench.as_mut() {
            Some(b) => b.measure(),
            None if self.battery.len() > 1 => self.battery.pop_front(),
            None => Some(self.battery.front().copied().unwrap_or(12.6)),
        }
    }

    /// A replayed drive's value of `pid` as the engine answers it (the bytes that read nearest to it), when the
    /// recording has one now.
    fn replayed(&self, pid: u8, like: &[u8]) -> Option<Vec<u8>> {
        let value = self.replay.as_ref()?.value(pid)?;
        crate::j1979::pid(pid)?.encode(value, like)
    }

    /// The same vehicle with the engine alone answering OBD-II's broadcasts (7DF), as on a vehicle whose transmission
    /// is the engine computer's own: one module's answer to every standard value.
    pub fn engine_only(self) -> SimCar {
        SimCar {
            engine_only: true,
            ..self
        }
    }

    /// The same adapter as a clone that does not know the response-count digit (`010C1`, ICA-118) and answers `?`.
    pub fn not_counting(self) -> SimCar {
        SimCar {
            no_count: true,
            ..self
        }
    }

    /// The same adapter on a serial line to the computer at `baud` (ICA-213), modelled: what it says while it watches goes
    /// out at the line's speed through its transmit buffer (`SIM_BUFFER`), BUFFER FULL ending the watch when the bus
    /// brings more; the port has a speed (`Port::speed`), which the adapter's speed change (`STBR` on an STN, `ATBRD` on an
    /// ELM327 that knows it) moves by the handshake the ELM327 datasheet gives; bytes sent or read while the two sides'
    /// speeds differ are garbage.
    pub fn on_serial(self, baud: u32) -> SimCar {
        SimCar {
            serial: Some(SerialLine {
                power_on: baud,
                adapter: baud,
                host: baud,
                buffer: VecDeque::new(),
                switch: None,
            }),
            ..self
        }
    }

    /// The same vehicle with a busy bus: eight more frames every tick (5 ms), about 2000 frames a second in all, some
    /// 56 kB/s as the adapter prints them: more than a 115200-baud line carries, less than 1 Mbaud.
    pub fn busy_bus(self) -> SimCar {
        SimCar { busy: true, ..self }
    }

    /// An OBDLink EX as on the truck (ICA-213): an STN chip on a serial line at 115200, watching a busy bus.
    pub fn obdlink_ex() -> SimCar {
        SimCar {
            stn: true,
            ..SimCar::new()
        }
        .on_serial(115_200)
        .busy_bus()
    }

    /// The same adapter as a plain ELM327 that knows `ATBRD` (v1.2 and later), not a clone that answers it `?`.
    pub fn knowing_brd(self) -> SimCar {
        SimCar { brd: true, ..self }
    }

    /// The same adapter answering a speed change OK and then staying at its speed, saying nothing more: the handshake is
    /// never finished.
    pub fn lying_about_speed(self) -> SimCar {
        SimCar {
            brd_lies: true,
            brd: true,
            ..self
        }
    }

    /// The same adapter on its serial line (`on_serial`), left at `baud` by a program that changed its speed and did not
    /// put it back (killed during a bus watch): its power-on speed stays what `on_serial` gave, which ATZ goes back to.
    #[cfg(test)]
    pub(crate) fn left_at(mut self, baud: u32) -> SimCar {
        if let Some(line) = self.serial.as_mut() {
            line.adapter = baud;
        }
        self
    }

    /// Both sides of the modelled serial line: (the adapter's speed, the computer's).
    #[cfg(test)]
    pub(crate) fn speeds(&self) -> Option<(u32, u32)> {
        self.serial.as_ref().map(|s| (s.adapter, s.host))
    }

    /// The protocol the simulated vehicle answers on, as ATDPN gives its number: 7 (29-bit CAN) for the Honda, else 6.
    fn protocol_digit(&self) -> &'static str {
        if let Some((n, _)) = self.legacy {
            return ["0", "1", "2", "3", "4", "5"][n as usize % 6];
        }
        if self.make == Make::Honda || self.on29 {
            "7"
        } else {
            "6"
        }
    }

    /// After a reset (ICA-238): the adapter starts on the protocol kept as its default, a search for "0" or "A" and a
    /// number, that protocol alone for a number, none of it found valid yet.
    fn start_on_stored(&mut self) {
        let s = &self.stored;
        self.searching = s == "0" || (s.len() == 2 && s.contains('A'));
        self.auto = self.searching;
        self.tried = (!self.searching).then(|| s.clone());
        self.unproven = true;
        self.on29 = !self.searching && on_protocol(s, "7");
    }

    /// A speed change asked for (`STBR`, `ATBRD`): to `baud`, if the adapter is on a modelled serial line and can make it.
    fn change_speed(&mut self, baud: Option<u32>) {
        let lies = self.brd_lies;
        let Some(line) = self.serial.as_mut() else {
            self.say(&["?".to_string()]);
            return;
        };
        match baud.filter(|b| SIM_SPEEDS.iter().any(|s| close(*s, *b))) {
            None => self.say(&["?".to_string()]),
            Some(to) => {
                // OK, with no prompt after it
                if !lies {
                    line.switch = Some((line.adapter, to, Switching::Saying));
                }
                self.output.extend(b"OK\r");
            }
        }
    }

    /// Moves a speed change on, after what was read: once the OK has gone out the adapter is at its new speed and sends
    /// its ID there; with no carriage return in its wait it goes back to the old speed and gives a prompt.
    fn speed_change_on(&mut self) {
        let id = if self.stn { STI } else { ELM_ID };
        let empty = self.output.is_empty();
        let Some(line) = self.serial.as_mut() else {
            return;
        };
        match line.switch {
            Some((from, to, Switching::Saying)) if empty => {
                line.adapter = to;
                line.switch = Some((from, to, Switching::Waiting(std::time::Instant::now())));
                self.output.extend(id.as_bytes());
                self.output.push_back(b'\r');
            }
            Some((from, _, Switching::Waiting(at))) if at.elapsed() > SIM_BRT => {
                line.adapter = from;
                line.switch = None;
                self.output.push_back(b'>');
            }
            _ => {}
        }
    }

    /// The Honda-like vehicle: OBD-II on 29-bit CAN, modules at 18DAxxF1 (`HONDA_MODULES`), the engine with P0171 and the
    /// stability assist with C0210.
    pub fn honda() -> SimCar {
        SimCar {
            make: Make::Honda,
            header: 0x18DB_33F1,
            vin: HONDA_VIN.to_string(),
            ..SimCar::new()
        }
    }

    /// The BMW-like vehicle: OBD-II on 11-bit CAN, and its modules on 6F1 (`BMW_MODULES`), the engine with P0171.
    pub fn bmw() -> SimCar {
        SimCar {
            make: Make::Bmw,
            vin: BMW_VIN.to_string(),
            ..SimCar::new()
        }
    }

    /// A vehicle older than CAN on protocol `n` (1 and 2 J1850, 3 ISO 9141-2, 4 and 5 KWP2000 on the K-line; ICA-11): one
    /// engine computer answering OBD-II's services in the form that protocol has, found by the adapter's automatic search
    /// as an ELM327 finds one. Service 06 gives its test results in the form before CAN's (`legacy_06`).
    pub fn pre_can(n: u8) -> SimCar {
        SimCar {
            legacy: Some((n.clamp(1, 5), false)),
            ..SimCar::new()
        }
    }

    /// `pre_can`, which the adapter's automatic search (`ATSP0`) does not find (ICA-171): only that protocol, tried by
    /// its number (`ATTP n`), brings an answer. The adapter says `UNABLE TO CONNECT` to everything else.
    pub fn pre_can_hidden_from_search(n: u8) -> SimCar {
        SimCar {
            legacy: Some((n.clamp(1, 5), true)),
            ..SimCar::new()
        }
    }

    /// The GM-like vehicle: 11-bit CAN, the transmission at 7E2 (answering at 7EA), body modules at 241 and 243 answering
    /// at 641 and 643 (`GM_MODULES`), the body control module with B1234.
    pub fn gm() -> SimCar {
        SimCar {
            make: Make::Gm,
            vin: GM_VIN.to_string(),
            ..SimCar::new()
        }
    }

    /// A diesel engine with EGR (`sim:diesel`, ICA-96): the EGR valve opens less than commanded, and the engine
    /// computer's EGR test and codes say so. Made-up values.
    pub fn diesel() -> SimCar {
        SimCar {
            diesel: true,
            obd_codes: Some((vec![0x04, 0x01], vec![0x04, 0x04])),
            ..SimCar::new()
        }
    }

    /// A turbo Subaru (`sim:subaru`, ICA-284): its engine computer answers SSM's reads; the rest is the Toyota-like
    /// vehicle. Made-up values.
    pub fn subaru() -> SimCar {
        SimCar {
            ssm: true,
            vin: SUBARU_VIN.to_string(),
            ..SimCar::new()
        }
    }

    /// `subaru` whose engine computer refuses SSM over CAN and answers it on the K-line.
    pub fn subaru_kline() -> SimCar {
        SimCar {
            ssm_kline_only: true,
            ..SimCar::subaru()
        }
    }

    /// An SSM request on the K-line, answered only with the adapter set as it must be: 4800 baud, no wake-up, no idle
    /// messages, long answers, the engine computer's header and the tester's address.
    fn ssm_line_answer(&self, req: &[u8]) -> Vec<String> {
        let set = ["ATIB48", "ATSW00", "ATBI", "ATAL", "ATSH8010F0", "ATSRF0"];
        let on3 = self.tried.as_deref() == Some("3");
        match req {
            [len, data @ ..]
                if on3
                    && self.ssm
                    && *len as usize == data.len()
                    && set.iter().all(|c| self.ssm_set.iter().any(|s| s == c)) =>
            {
                let p = crate::ssm::made_up::answer(data);
                let mut b = [&[0x80, 0xF0, 0x10, p.len() as u8][..], &p].concat();
                b.push(b.iter().fold(0u8, |s, x| s.wrapping_add(*x)));
                vec![b.iter().map(|x| format!("{x:02X}")).collect()]
            }
            _ => vec!["NO DATA".into()],
        }
    }

    /// The J1939 truck (`sim:j1939`): the engine (address 00) broadcasts its speed (EEC1), coolant temperature (ET1) and
    /// the vehicle speed (CCVS1), and every two seconds its active faults (DM1, three of them, so in a BAM transfer); the
    /// transmission (03) reports none. Made-up values, as public descriptions of J1939 lay them out.
    pub fn truck() -> SimCar {
        SimCar {
            make: Make::Truck,
            ..SimCar::new()
        }
    }

    /// The Ford-like vehicle (`FORD_MODULES`), behind an OBDLink (an STN chip, which switches to the medium-speed CAN)
    /// when `stn`, else behind a plain ELM327.
    pub fn ford(stn: bool) -> SimCar {
        SimCar {
            make: Make::Ford,
            stn,
            vin: FORD_VIN.to_string(),
            ..SimCar::new()
        }
    }

    /// OBD-II's broadcast ID on this vehicle's CAN.
    pub(crate) fn functional(&self) -> u32 {
        if self.make == Make::Honda {
            0x18DB_33F1
        } else {
            0x7DF
        }
    }

    /// The engine computer's request ID.
    fn engine(&self) -> u32 {
        if self.make == Make::Honda {
            0x18DA_10F1
        } else {
            0x7E0
        }
    }

    /// Where a module asked at `tx` answers from: a module a test added from its own answer ID, 29-bit 18DAxxF1 from
    /// 18DAF1xx, GM's body range 400 higher, else tx + 8.
    fn answer_id(&self, tx: u32) -> u32 {
        if let Some(&(_, rx)) = self.odd.iter().find(|o| o.0 == tx) {
            return rx;
        }
        match tx {
            t if t > 0x7FF => (t & 0xFFFF_0000) | ((t & 0xFF) << 8) | ((t >> 8) & 0xFF),
            t @ 0x240..=0x24F if self.make == Make::Gm => t + 0x400,
            t => t + 8,
        }
    }

    /// Where the module asked at `to` answers from, the gateway's modules included (750 from 758, BMW's 6F1 from 600 + the
    /// module's address).
    pub(crate) fn answer_id_of(&self, to: u32, ext: Option<u8>) -> u32 {
        match (self.gateway(), ext) {
            (Some(g), Some(a)) if g == to && self.make == Make::Bmw => 0x600 | u32::from(a),
            (Some(g), _) if g == to => g + 8,
            _ => self.answer_id(to),
        }
    }

    /// The answer ID of an OBD-II broadcast answer, from the Toyota-like layout's 7E8 (engine) and 7E9 (transmission).
    fn obd_answer_id(&self, from: &str) -> u32 {
        let id = u32::from_str_radix(from, 16).unwrap_or(0x7E8);
        match (self.make, id) {
            (Make::Honda, 0x7E8) => 0x18DA_F110,
            (Make::Honda, _) => 0x18DA_F118,
            (Make::Gm, 0x7E9) => 0x7EA,
            (_, id) => id,
        }
    }

    /// A header as the adapter prints it: three digits, or a 29-bit one's four bytes (spaced when spaces are on).
    fn header_text(&self, id: u32) -> String {
        if id <= 0x7FF {
            return format!("{id:03X}");
        }
        self.hex(&id.to_be_bytes())
    }

    /// The same vehicle answering these VINs in turn, one each OBD-II VIN request, the last one from then on ("" answers
    /// none): a VIN that reads differently from one request to the next (ICA-222 review: a bench make must not outlive the
    /// blank VIN it was kept for).
    pub fn with_vins(self, vins: &[&str]) -> SimCar {
        SimCar {
            vins: vins.iter().map(|v| v.to_string()).collect(),
            ..self
        }
    }

    /// The next VIN of `with_vins`, when it was given, for the VIN request being answered.
    fn next_vin(&mut self) {
        match self.vins.len() {
            0 => {}
            1 => self.vin = self.vins[0].clone(),
            _ => self.vin = self.vins.remove(0),
        }
    }

    /// The same vehicle answering another VIN: one that is not the simulated vehicle, for the read-only lock (`lock`), a
    /// donor ECM on the bench (ICA-192) and the window's tests of a connection to another vehicle (ICA-105).
    pub fn with_vin(self, vin: &str) -> SimCar {
        SimCar {
            vin: vin.to_string(),
            ..self
        }
    }

    /// The same vehicle with the module at `tx` keeping `vin` at 22 F190 (a made-up VIN in the tests): a module from
    /// another vehicle, a swapped or used one (ICA-178), or a blank one.
    pub fn with_module_vin(mut self, tx: u32, vin: &str) -> SimCar {
        self.module_vins.push((tx, vin.to_string()));
        self
    }

    /// The same vehicle with a used engine computer not yet given its VIN (ICA-178): the engine answers 09 02 and 22 F190
    /// with `donor` (a made-up VIN in the tests), at 7E0 and at its UDS side 700 alike, while the transmission's UDS
    /// side, the cluster and the airbag module keep the vehicle's own.
    pub fn with_donor_engine(self, donor: &str) -> SimCar {
        let own = self.vin.clone();
        let mut car = self.with_vin(donor).with_module_vin(0x700, donor);
        for tx in [0x701, 0x7C0, 0x780] {
            car = car.with_module_vin(tx, &own);
        }
        car
    }

    /// The same vehicle with its engine counting since its codes were last cleared (ICA-174): `km` driven, `warm_ups`
    /// engine warm-ups and `minutes` of engine running, which it gives as 01 PIDs 31, 30 and 4E (and offers in its PID
    /// maps), with the check-engine light's own distance and time (21 and 4D: 40 km and 55 minutes with the light on).
    /// Clearing its codes (04, engine off) puts every one of them back to zero, as on a vehicle.
    pub fn since_clear(self, km: u16, warm_ups: u8, minutes: u16) -> SimCar {
        SimCar {
            since_clear: Some((km, warm_ups, minutes)),
            ..self
        }
    }

    /// The same vehicle saying it meets OBD standard `value` (01 PID 1C).
    #[cfg(test)]
    pub(crate) fn with_obd_standard(self, value: u8) -> SimCar {
        SimCar {
            obd_standard: value,
            ..self
        }
    }

    /// The same vehicle with the engine giving these OBD-II codes in place of its own: `stored` (service 03) and
    /// `pending` (07), two bytes a code as it sends them.
    #[cfg(test)]
    pub(crate) fn with_obd_codes(self, stored: &[[u8; 2]], pending: &[[u8; 2]]) -> SimCar {
        SimCar {
            obd_codes: Some((stored.concat(), pending.concat())),
            ..self
        }
    }

    /// The same vehicle with no misfire tests among its on-board test results (service 06 without MIDs A1-A7).
    #[cfg(test)]
    pub(crate) fn without_misfire_tests(self) -> SimCar {
        SimCar {
            no_misfire_tests: true,
            ..self
        }
    }

    /// The same vehicle behind an adapter with an STN chip (an OBDLink).
    #[cfg(test)]
    pub(crate) fn with_stn(self) -> SimCar {
        SimCar { stn: true, ..self }
    }

    /// The same vehicle with its fuel system in open loop (the health check keeps no trims then).
    #[cfg(test)]
    pub(crate) fn in_open_loop(self) -> SimCar {
        SimCar {
            open_loop: true,
            ..self
        }
    }

    /// The same vehicle with one more module, at request ID `tx` answering from `rx` (not the request ID + 8, for the
    /// sweep: ICA-103): UDS, a part number, no codes.
    #[cfg(test)]
    pub(crate) fn with_module(mut self, tx: u32, rx: u32) -> SimCar {
        self.odd.push((tx, rx));
        self
    }

    /// The same vehicle with one more module that speaks only GMLAN (ICA-65), at request ID `tx` (answering at `tx` + 8): it
    /// gives its `codes` (three bytes each: the code's two and a status) to `A9 81` and its VIN to `1A 90`, and refuses
    /// UDS's and KWP2000's code requests and identity reads as "service not supported". Made up; no real module's address.
    #[cfg(test)]
    pub(crate) fn with_gmlan_module(mut self, tx: u32, codes: &[u8]) -> SimCar {
        self.gmlan.push((tx, codes.to_vec()));
        self
    }

    /// The same vehicle with another node sending `msg` from `from` while each tester present is answered (another tester's
    /// request, an answer to someone else): what a sweep's probe hears besides its module. An ELM327 shows it only through
    /// a wide receive filter (ATCF/ATCM or STFAP), as its automatic filter would not pass it.
    #[cfg(test)]
    pub(crate) fn with_chatter(mut self, from: u32, msg: &[u8]) -> SimCar {
        self.chatter.push((from, msg.to_vec()));
        self
    }

    /// The same vehicle with the module at `tx` giving `codes` (as it sends them: UDS 4 bytes a code, the status last) in
    /// place of its own. For tests, the window's and the command's too.
    pub fn with_codes(mut self, tx: u32, codes: &[u8]) -> SimCar {
        self.codes_for.push((tx, codes.to_vec()));
        self
    }

    /// The same vehicle with the module at `tx` supporting no status bits: `19 02` gets `59 02 00` and every code it has,
    /// whatever their status.
    #[cfg(test)]
    pub(crate) fn with_no_status_bits(mut self, tx: u32) -> SimCar {
        self.no_status_bits.push(tx);
        self
    }

    /// The same vehicle with the module at `tx` supporting only the status bits in `mask` (its availability mask, the
    /// third byte of `59 02`; every module supports all eight, FF, unless a test says otherwise).
    #[cfg(test)]
    pub(crate) fn with_availability(mut self, tx: u32, mask: u8) -> SimCar {
        self.availability.push((tx, mask));
        self
    }

    /// The same vehicle with the engine refusing every output test it is asked to start with negative response `code`.
    #[cfg(test)]
    pub(crate) fn refusing_outputs(self, code: u8) -> SimCar {
        SimCar {
            outputs_refused: Some(code),
            ..self
        }
    }

    /// The same vehicle with the module at `tx` keeping an as-built block, DE00 to DE`last` (read with 22 whatever else
    /// it speaks; made up).
    #[cfg(test)]
    pub(crate) fn with_block(mut self, tx: u32, last: u8) -> SimCar {
        self.blocks.push((tx, last));
        self
    }

    /// The same vehicle with another node sending `msg` from `from` once, while the first tester present to `tx` is answered
    /// (not again, so a sweep asking that sender once more hears nothing from it): a frame of another conversation that
    /// happens to fall in a probe's window. A filter shows it as it would any frame.
    #[cfg(test)]
    pub(crate) fn with_chatter_once(mut self, tx: u32, from: u32, msg: &[u8]) -> SimCar {
        self.once.push((tx, from, msg.to_vec()));
        self
    }

    /// The same vehicle behind an adapter that takes ATCF and ATCM (or STFAP) and then shows no answer through them, the
    /// worst an adapter whose filters do not work as Icarus understands them could do to a probe.
    #[cfg(test)]
    pub(crate) fn with_wide_filter_deaf(self) -> SimCar {
        SimCar {
            wide_deaf: true,
            ..self
        }
    }

    /// What other nodes send while a tester present to `tx` is answered (`with_chatter`, and `with_chatter_once`'s, which it
    /// gives once).
    pub(crate) fn chatter_at(&mut self, tx: u32) -> Vec<(u32, Vec<u8>)> {
        let mut out = self.chatter.clone();
        if let Some(i) = self.once.iter().position(|o| o.0 == tx) {
            let (_, from, msg) = self.once.remove(i);
            out.push((from, msg));
        }
        out
    }

    /// The receive filter a request's answers pass through when no single answer ID is set (ATCRA hhh): an STN chip's
    /// pass filter (STFAP) when it has one, else ATCF/ATCM; None, automatic.
    fn mask(&self) -> Option<(u32, u32)> {
        if self.stn && self.sm != 0 {
            Some((self.sf, self.sm))
        } else if self.cm != 0 {
            Some((self.cf, self.cm))
        } else {
            None
        }
    }

    /// An adapter whose silent monitoring is off (see `loud`), with an STN chip when `stn`.
    #[cfg(test)]
    pub(crate) fn loud(stn: bool) -> SimCar {
        SimCar {
            csm: false,
            cmm: 1,
            stn,
            loud: true,
            ..SimCar::new()
        }
    }

    /// A monitor-mode line as the adapter prints it: with auto-formatting on, a frame whose first byte is 01-07 is taken for
    /// an ISO-TP single frame and only that many bytes after it are shown.
    fn monitored(&self, line: &str) -> String {
        let toks: Vec<&str> = line.split_whitespace().collect();
        match toks.get(1).and_then(|t| u8::from_str_radix(t, 16).ok()) {
            Some(len @ 1..=7) if self.caf && toks.len() > 2 + len as usize => {
                toks[..2 + len as usize].join(" ")
            }
            _ => line.to_string(),
        }
    }

    /// Ignition on, engine off: what most actuator tests need.
    /// A second adapter on the same simulated bus (`sim:listen`, ICA-80): watching, it also shows what the other simulated
    /// adapters asked and were answered.
    pub fn listening() -> SimCar {
        SimCar {
            listener: true,
            ..SimCar::new()
        }
    }

    pub fn engine_off() -> SimCar {
        SimCar {
            engine_on: false,
            ..SimCar::new()
        }
    }

    /// The same vehicle with its battery at `volts`: one a measurement, the last one from then on (ICA-306).
    pub fn with_battery(self, volts: &[f64]) -> SimCar {
        SimCar {
            battery: volts.iter().copied().collect(),
            ..self
        }
    }

    /// The same vehicle with its engine revved up and down (800 to 2,800 rpm) instead of idling: engine speed moves
    /// enough to be matched by how it moves (`naming`).
    pub fn revving(self) -> SimCar {
        SimCar {
            revving: true,
            ..self
        }
    }

    /// The same vehicle with its engine running whenever `running` says so (asked before each command): a test switches it.
    pub fn with_engine(self, running: Engine) -> SimCar {
        SimCar {
            engine_from: Some(running),
            ..self
        }
    }

    /// The same vehicle with module `tx` busy for good: every data read (22) sent to it is answered "busy, repeat request"
    /// (7F 22 21), as a module working hard can (ICA-218 review: a recording must not wait on it).
    pub fn busy_module(self, tx: u32) -> SimCar {
        SimCar {
            busy_data: Some(tx),
            ..self
        }
    }

    /// The same vehicle after its engine computer was reflashed (ICA-229): another calibration ID and verification
    /// number (09 04, 09 06), another software number (22 F188), and a software version (22 F189) it answers where it
    /// refused it before. Made up.
    #[cfg(test)]
    pub(crate) fn reflashed(self) -> SimCar {
        SimCar {
            reflashed: true,
            ..self
        }
    }

    /// The same vehicle behind an adapter whose link dies after `commands` more commands: every send and receive fails
    /// from then on (ICA-112: the recording must go on once the adapter is opened again).
    pub fn dying_after(self, commands: u32) -> SimCar {
        SimCar {
            dies_in: Some(commands),
            ..self
        }
    }

    /// A short drive (`sim:drive`): ignition on with the engine off for the first `DRIVE[0]` seconds of the program, the
    /// engine running until `DRIVE[1]`, then off again (ignition still on). Every `sim:drive` adapter this program opens
    /// follows the same clock, so connecting again goes on where the drive was.
    pub fn drive() -> SimCar {
        static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        let start = *START.get_or_init(std::time::Instant::now);
        SimCar::new().with_engine(std::sync::Arc::new(move || {
            let s = start.elapsed().as_secs_f64();
            (DRIVE[0]..DRIVE[1]).contains(&s)
        }))
    }

    /// The same vehicle with a setting's identifier holding `value` to start (`settings`): the speed warning off
    /// (A003 00 00), say.
    pub fn with_setting(mut self, tx: u32, id: u16, value: &[u8]) -> SimCar {
        self.settings.insert((tx, id), value.to_vec());
        self
    }

    /// The same vehicle with module `tx` refusing the diagnostic session `session` (10 01 or 10 03) with 7F 10 22
    /// (ICA-189: a module that will not open the extended session, or will not go back to the default one).
    pub fn refusing_session(mut self, tx: u32, session: u8) -> SimCar {
        self.session_refused.push((tx, session));
        self
    }

    /// The same vehicle with module `tx` entering the extended session on 10 03 but its answer lost (no answer): a
    /// timeout after which the module is in the session all the same.
    pub fn opening_the_session_silently(mut self, tx: u32) -> SimCar {
        self.session_silent.push(tx);
        self
    }

    /// The same vehicle with module `tx` answering 10 03 with the default session echoed (50 01) and staying in it: an
    /// answer that is not the one asked for.
    pub fn echoing_another_session(mut self, tx: u32) -> SimCar {
        self.session_misechoed.push(tx);
        self
    }

    /// The same vehicle with module `tx` refusing `22 ident` with 7F 22 31 inside the extended session.
    pub fn refusing_in_session(mut self, tx: u32, ident: u16) -> SimCar {
        self.refused_in_session.push((tx, ident));
        self
    }

    /// The same vehicle behind an adapter that answers BUFFER FULL to every data read (22) to module `tx` once that
    /// module is in the extended session: an error in the middle of session reads.
    pub fn failing_in_session(mut self, tx: u32) -> SimCar {
        self.failing_in_session.push(tx);
        self
    }

    /// The cluster answers the next write to A002 as taken (6E), but keeps the value with `flip`'s bits flipped; later
    /// writes are kept as sent.
    pub fn keeping_a002_flipped(self, flip: u8) -> SimCar {
        SimCar {
            a002_flip: Some(flip),
            ..self
        }
    }

    fn say(&mut self, lines: &[String]) {
        for l in lines {
            self.output.extend(l.as_bytes());
            self.output.push_back(b'\r');
        }
        self.output.extend(b"\r>");
    }

    fn hex(&self, b: &[u8]) -> String {
        b.iter()
            .map(|x| format!("{x:02X}"))
            .collect::<Vec<_>>()
            .join(if self.spaces { " " } else { "" })
    }

    /// One module's message as the adapter would print it.
    /// A message from a module behind the gateway: ISO-TP frames with the module's address byte first (one byte less of
    /// data in each), as the adapter shows them with headers on.
    fn ext_frames(&self, header: &str, addr: u8, payload: &[u8]) -> Vec<String> {
        let sep = if self.spaces { " " } else { "" };
        let line = |f: Vec<u8>| format!("{header}{sep}{}", self.hex(&[&[addr][..], &f].concat()));
        if payload.len() <= 6 {
            return vec![line([&[payload.len() as u8][..], payload].concat())];
        }
        let mut out = vec![line(
            [
                &[0x10 | (payload.len() >> 8) as u8, payload.len() as u8][..],
                &payload[..5],
            ]
            .concat(),
        )];
        for (i, chunk) in payload[5..].chunks(6).enumerate() {
            out.push(line([&[0x20 | ((i + 1) as u8 & 0x0F)][..], chunk].concat()));
        }
        out
    }

    fn frames(&self, header: &str, payload: &[u8]) -> Vec<String> {
        let sep = if self.spaces { " " } else { "" };
        if payload.len() <= 7 {
            let mut f = vec![payload.len() as u8];
            f.extend_from_slice(payload);
            return vec![if self.headers {
                format!("{header}{sep}{}", self.hex(&f))
            } else {
                self.hex(payload)
            }];
        }
        let mut out = Vec::new();
        if !self.headers {
            out.push(format!("{:03X}", payload.len()));
        }
        let mut first = vec![0x10 | (payload.len() >> 8) as u8, payload.len() as u8];
        first.extend_from_slice(&payload[..6]);
        out.push(if self.headers {
            format!("{header}{sep}{}", self.hex(&first))
        } else {
            format!("0:{sep}{}", self.hex(&payload[..6]))
        });
        for (i, chunk) in payload[6..].chunks(7).enumerate() {
            let seq = (i + 1) as u8 & 0x0F;
            let mut cf = vec![0x20 | seq];
            cf.extend_from_slice(chunk);
            out.push(if self.headers {
                format!("{header}{sep}{}", self.hex(&cf))
            } else {
                format!("{:X}:{sep}{}", seq, self.hex(chunk))
            });
        }
        out
    }

    /// A service 01/09 support map: the four bytes after `base` listing `pids`.
    pub(crate) fn bitmap(pids: &[u8], base: u8) -> [u8; 4] {
        let mut m = [0u8; 4];
        for &p in pids {
            if p > base && (p as u16) <= base as u16 + 32 {
                let i = (p - base - 1) as usize;
                m[i / 8] |= 0x80 >> (i % 8);
            }
        }
        m
    }

    /// What the bus carries in one tick (5 ms): wheel speeds and an engine message every tick, a status message every 10, a
    /// door switch every 20 (it flips every 400), and every 400 ticks another tool changing a cluster setting and an ABS
    /// setting, then running a throttle test and an ABS pump test, for the analyser to learn.
    ///
    /// With a bench engine computer (`bench`), the engine message says 0 rpm and no tool talks to the engine's
    /// addresses (it answers no write); on the bench (`simecu::Variant::Bench`) the engine message is all there is.
    pub(crate) fn bus_tick(&self, t: u64) -> Vec<String> {
        if self.make == Make::Truck {
            return j1939_tick(t);
        }
        let mut out = Vec::new();
        let rpm = match self.bench {
            Some(_) => 0,
            None => (790.0 + 40.0 * (t as f64 * 0.05).sin()) as u16,
        };
        let engine = format!(
            "2C4 {:02X} {:02X} 00 1C 00 00 00 00",
            (rpm >> 8) as u8,
            rpm as u8
        );
        if self.bench.as_ref().is_some_and(|b| b.alone()) {
            return vec![engine];
        }
        out.push(format!("0B4 00 00 00 00 00 00 00 {:02X}", t as u8));
        out.push(engine);
        if self.busy {
            // a busy bus's other nodes, every tick
            for k in 0..8u32 {
                out.push(format!(
                    "{:03X} {k:02X} 00 {:02X} 00 00 00 00 {:02X}",
                    0x120 + 0x20 * k,
                    (t >> 3) as u8,
                    t as u8
                ));
            }
        }
        if t.is_multiple_of(10) {
            out.push("3B7 01 00 50 00 00".into());
        }
        if t.is_multiple_of(20) {
            out.push(format!(
                "610 20 00 {:02X} 00",
                if (t / 400).is_multiple_of(2) {
                    0x00
                } else {
                    0x08
                }
            ));
        }
        let step = t % 400;
        let script: &[&str] = &[
            "7C0 02 10 03",
            "7C8 06 50 03 00 32 01 F4",
            "7C0 03 22 A0 01",
            "7C8 04 62 A0 01 01",
            "7C0 04 2E A0 01 00",
            "7C8 03 6E A0 01",
            "7C0 02 10 01",
            "7C8 06 50 01 00 32 01 F4",
            "7B0 02 21 20",
            "7B8 03 61 20 00",
            "7B0 03 3B 20 01",
            "7B8 02 7B 20",
            "7E0 02 10 03",
            "7E8 06 50 03 00 32 01 F4",
            "7E0 05 2F F0 02 03 4C",
            "7E8 05 6F F0 02 03 4C",
            "7E0 05 2F F0 02 03 80",
            "7E8 05 6F F0 02 03 80",
            "7E0 04 2F F0 02 00",
            "7E8 04 6F F0 02 00",
            "7E0 02 10 01",
            "7E8 06 50 01 00 32 01 F4",
            "7B0 04 30 10 07 01",
            "7B8 03 70 10 07",
            "7B0 03 30 10 00",
            "7B8 03 70 10 00",
        ];
        if (100..100 + script.len() as u64 * 10).contains(&step) && (step - 100).is_multiple_of(10)
        {
            let line = script[((step - 100) / 10) as usize];
            if self.bench.is_none() || !line.starts_with("7E") {
                out.push(line.to_string());
            }
        }
        out
    }

    /// On-board test results (service 06): an oxygen sensor, the catalyst (passing, at 43 % of its limit), the evaporative
    /// system, and misfire counts for six cylinders, cylinder 3 misfiring a little.
    fn mode06(mid: u8, misfire: bool, diesel: bool) -> Option<Vec<u8>> {
        const ALL: &[u8] = &[
            0x01, 0x20, 0x21, 0x39, 0x40, 0x60, 0x80, 0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5, 0xA6,
            0xA7,
        ];
        // an engine that keeps no misfire tests here (`without_misfire_tests`): MIDs A1-A7 neither listed nor answered
        const NO_MISFIRE: &[u8] = &[0x01, 0x20, 0x21, 0x39];
        const DIESEL: &[u8] = &[0x01, 0x20, 0x21, 0x31, 0x39, 0x40, 0x60, 0x80, 0xA0];
        let mids = if diesel {
            DIESEL
        } else if misfire {
            ALL
        } else {
            NO_MISFIRE
        };
        if !mids.contains(&mid) && mid != 0x00 {
            return None;
        }
        let block = |tid: u8, uasid: u8, v: u16, lo: u16, hi: u16| {
            [
                &[mid, tid, uasid][..],
                &v.to_be_bytes(),
                &lo.to_be_bytes(),
                &hi.to_be_bytes(),
            ]
            .concat()
        };
        Some(match mid {
            0x00 | 0x20 | 0x40 | 0x60 | 0x80 | 0xA0 => {
                [&[mid][..], &Self::bitmap(mids, mid)].concat()
            }
            0x01 => [
                block(0x01, 0x0A, 0x0E10, 0x0E10, 0x0E10),
                block(0x05, 0x10, 70, 0, 150),
            ]
            .concat(),
            0x21 => block(0x80, 0x01, 0x0120, 0, 0x02A0),
            // the EGR test: one result far below its minimum, one close to its maximum
            0x31 => [
                block(0x80, 0x01, 0x0005, 0x0010, 0x0100),
                block(0x81, 0x01, 0x00F8, 0x0010, 0x0100),
            ]
            .concat(),
            0x39 => block(0x80, 0x01, 0, 0, 1),
            0xA1 => [
                block(0x0B, 0x24, 4, 0, 0xFFFF),
                block(0x0C, 0x24, 7, 0, 0xFFFF),
            ]
            .concat(),
            0xA2..=0xA7 => {
                let (avg, now) = if mid == 0xA4 { (3, 7) } else { (0, 0) };
                [
                    block(0x0B, 0x24, avg, 0, 0xFFFF),
                    block(0x0C, 0x24, now, 0, 0xFFFF),
                ]
                .concat()
            }
            _ => return None,
        })
    }

    /// The freeze frame stored with P0171: cruising at 72 km/h, warm, both trims adding fuel.
    fn frozen(pid: u8) -> Option<Vec<u8>> {
        const FROZEN: &[u8] = &[0x02, 0x04, 0x05, 0x06, 0x07, 0x0B, 0x0C, 0x0D, 0x0F, 0x11];
        Some(match pid {
            0x00 => Self::bitmap(FROZEN, 0).to_vec(),
            0x02 => vec![0x01, 0x71],
            0x04 => vec![77],
            0x05 => vec![90 + 40],
            0x06 => vec![128 + 10],
            0x07 => vec![128 + 16],
            0x0B => vec![48],
            0x0C => (2150u16 * 4).to_be_bytes().to_vec(),
            0x0D => vec![72],
            0x0F => vec![24 + 40],
            0x11 => vec![34],
            _ => return None,
        })
    }

    /// Engine speed now: idling around 790 rpm (revved, 800 to 2,800 rpm), rising and falling slowly over about 300
    /// requests (slow enough that values read in turn line up in time, as on a vehicle: `naming`); 0 with the engine off.
    fn engine_rpm(&self) -> f64 {
        let swing = (self.tick as f64 * 0.02).sin();
        if self.engine_on && self.revving {
            1800.0 + 1000.0 * swing
        } else if self.engine_on {
            790.0 + 40.0 * swing
        } else {
            0.0
        }
    }

    /// The engine's answer to a live value: a replayed drive's where it has one (`replaying`), else the simulation's.
    fn engine_pid(&self, pid: u8) -> Option<Vec<u8>> {
        let own = self.own_engine_pid(pid)?;
        Some(self.replayed(pid, &own).unwrap_or(own))
    }

    fn own_engine_pid(&self, pid: u8) -> Option<Vec<u8>> {
        let t = self.tick as f64;
        let rpm = self.engine_rpm();
        let r = (rpm * 4.0) as u16;
        if !self.engine_on {
            // key on, engine off: nothing turns; the throttle rests at ~15 % unless a test drives it
            match pid {
                0x04 | 0x0D => return Some(vec![0]),
                0x0C => return Some(vec![0, 0]),
                0x10 => return Some(vec![0, 0]),
                0x0B => return Some(vec![98]),
                0x42 => return Some(12_650u16.to_be_bytes().to_vec()),
                0x11 => {
                    return Some(vec![self
                        .driven
                        .get(&(0x7E0, 0xF002))
                        .and_then(|s| s.first().copied())
                        .unwrap_or(38)])
                }
                _ => {}
            }
        }
        let cleared = self.cleared.contains(&0x7E0);
        Some(match pid {
            0x00 | 0x20 | 0x40 | 0x60 if pid != 0x60 || self.diesel => {
                let mut offered = ENGINE_PIDS.to_vec();
                if self.diesel {
                    offered.extend([0x2C, 0x2D, 0x60, 0x69, 0x6B]);
                }
                if self.since_clear.is_some() {
                    offered.extend(SINCE_CLEAR_PIDS);
                }
                Self::bitmap(&offered, pid).to_vec()
            }
            // MIL on, 1 code, evaporative test not yet run; after a clear: light off, no codes, every test to run again
            0x01 if cleared => vec![0x00, 0x07, 0x65, 0x65],
            0x01 => vec![0x81, 0x07, 0x65, 0x04],
            0x1C => vec![self.obd_standard],
            // this drive cycle (laid out as 01): every monitor enabled, the catalyst's and the evaporative system's not
            // complete yet; after a clear, none of the others either
            0x41 if cleared => vec![0x00, 0x07, 0x65, 0x65],
            0x41 => vec![0x00, 0x07, 0x65, 0x05],
            // since the codes were cleared (`since_clear`): all zero again after a clear, as the light's own counters
            0x21 | 0x31 | 0x4D | 0x4E if self.since_clear.is_some() && cleared => vec![0, 0],
            0x30 if self.since_clear.is_some() && cleared => vec![0],
            0x21 if self.since_clear.is_some() => 40u16.to_be_bytes().to_vec(),
            0x4D if self.since_clear.is_some() => 55u16.to_be_bytes().to_vec(),
            0x30 => vec![self.since_clear?.1],
            0x31 => self.since_clear?.0.to_be_bytes().to_vec(),
            0x4E => self.since_clear?.2.to_be_bytes().to_vec(),
            0x03 if self.open_loop => vec![0x04, 0x00],
            0x03 => vec![0x02, 0x00],
            0x04 => vec![52],
            0x05 => vec![(88 + 40) as u8],
            0x06 => vec![(128.0 + 6.0 + 4.0 * (t * 1.3).sin()) as u8], // short trim adding fuel: it reads lean
            0x07 => vec![128 + 15], // long trim +11.7 %: the P0171 story
            0x0B => vec![31],
            0x0C => r.to_be_bytes().to_vec(),
            0x0D => vec![0],
            0x0E => vec![(2.0 * (12.0 + 64.0)) as u8],
            0x0F => vec![(31 + 40) as u8],
            0x10 => (380u16).to_be_bytes().to_vec(),
            0x11 => vec![37],
            0x14 => vec![
                (if self.tick.is_multiple_of(2) {
                    0.15
                } else {
                    0.78
                } * 200.0) as u8,
                0x86,
            ],
            0x15 => vec![(0.62 * 200.0) as u8, 0xFF],
            0x1F => ((self.tick * 2) as u16).to_be_bytes().to_vec(),
            0x2C if self.diesel => vec![102],
            0x2D if self.diesel => vec![80],
            // valve A reports commanded (40.0 %), actual (25.0 %) and error (-37.5 %)
            0x69 if self.diesel => vec![0x07, 0x66, 0x66, 0x40, 0x00, 0x50, 0x00, 0, 0, 0, 0, 0, 0],
            // bank 1 sensor 1 reads 180 degrees C
            0x6B if self.diesel => vec![0x01, 220, 0, 0, 0],
            0x2F => vec![160],
            0x33 => vec![86],
            0x3C => ((520 + 40) as u16 * 10).to_be_bytes().to_vec(),
            0x42 => (14_100u16).to_be_bytes().to_vec(),
            0x44 => (32_768u16).to_be_bytes().to_vec(),
            0x46 => vec![(18 + 40) as u8],
            0x49 => vec![0],
            _ => return None,
        })
    }

    /// An older vehicle's answer to a request (`pre_can`): "UNABLE TO CONNECT" where the adapter is not on its protocol
    /// (searching, when the search misses it), else one line a message: the header 48 6B 10, the data, a checksum byte.
    fn legacy_answer(&mut self, n: u8, hidden: bool, req: &[u8]) -> Vec<String> {
        let found = if self.searching {
            !hidden
        } else {
            // found by the search earlier (no number tried), or tried by the number it is on
            self.tried
                .as_deref()
                .is_none_or(|p| on_protocol(p, self.protocol_digit()))
        };
        if !found {
            return vec![
                if self.searching {
                    "SEARCHING...".into()
                } else {
                    "BUS INIT: ...ERROR".into()
                },
                "UNABLE TO CONNECT".into(),
            ];
        }
        let msgs: Vec<Vec<u8>> = match req {
            [0x06, tid] => legacy_06(*tid),
            _ => self
                .broadcast(req)
                .into_iter()
                .take(1)
                .map(|(_, p)| p)
                .collect(),
        };
        if msgs.is_empty() {
            return vec!["NO DATA".into()];
        }
        // the K-line's wake-up, shown before the first answer
        let mut out: Vec<String> = Vec::new();
        if n >= 3 && self.unproven {
            out.push("BUS INIT: OK".into());
        }
        out.extend(msgs.into_iter().map(|p| {
            let mut b = vec![0x48, 0x6B, 0x10];
            b.extend(p);
            let sum = b.iter().fold(0u8, |s, x| s.wrapping_add(*x));
            if self.headers {
                b.push(sum);
                self.hex(&b)
            } else {
                self.hex(&b[3..])
            }
        }));
        out
    }

    fn answer(&mut self, req: &[u8]) -> Vec<String> {
        self.tick += 1;
        if let Some((n, hidden)) = self.legacy {
            return self.legacy_answer(n, hidden, req);
        }
        if req.first() == Some(&0x22)
            && self.failing_in_session.contains(&self.header)
            && self.extended.contains(&self.header)
        {
            return vec!["BUFFER FULL".into()];
        }
        if self.gateway() == Some(self.header) {
            // the gateway: only a frame with a module's address byte reaches a module behind it
            let Some(a) = self.cea else {
                return vec!["NO DATA".into()];
            };
            let Some(p) = self.module(behind(self.header, a), req) else {
                return vec!["NO DATA".into()];
            };
            let from = self.answer_id_of(self.header, Some(a));
            if self.filter.is_some_and(|f| f != from) || !self.headers {
                return vec!["NO DATA".into()];
            }
            // as an OBDLink EX on my truck (2026-12-23): only frames with the tester address first come through, and the module
            // answers after up to 0.24 s, later than the adapter waits by itself
            let first = answer_ext(self.header, Some(a)).unwrap_or(a);
            if self.tester != first || u32::from(self.wait) * 4 < GATEWAY_ANSWER_MS {
                return vec!["NO DATA".into()];
            }
            let mut frames = self.ext_frames(&format!("{from:03X}"), first, &p);
            // a flow control without the module's address byte never reaches it: the rest of a long answer does not come
            if self.flow.1 && self.flow.0 != format!("{a:02X}300000") {
                frames.truncate(1);
            }
            return frames;
        }
        let mut msgs: Vec<(u32, Vec<u8>)> = if self.header == self.functional() {
            self.broadcast(req)
                .into_iter()
                .filter(|(h, _)| !self.engine_only || *h == "7E8")
                .map(|(h, p)| (self.obd_answer_id(h), p))
                .collect()
        } else {
            self.module(self.header, req)
                .map(|p| (self.answer_id(self.header), p))
                .into_iter()
                .collect()
        };
        // on the shared bus: the request and every answer (a filter only hides answers from this adapter, not from the bus)
        let mut on_bus = bus_frames(self.header, req);
        for (h, p) in &msgs {
            on_bus.extend(bus_frames(*h, p));
        }
        publish(on_bus);
        // other nodes heard through a wide filter while a tester present is answered (`with_chatter`), and once, through
        // whatever filter is set (`with_chatter_once`)
        if self.header != self.functional() && req.first() == Some(&0x3E) {
            if let Some(i) = self.once.iter().position(|o| o.0 == self.header) {
                let (_, from, msg) = self.once.remove(i);
                msgs.insert(0, (from, msg));
            }
            if self.filter.is_none() && self.mask().is_some() {
                msgs.splice(0..0, self.chatter.clone());
            }
        }
        match (self.filter, self.mask()) {
            (Some(f), _) => msgs.retain(|(h, _)| *h == f),
            (None, Some(_)) if self.wide_deaf => msgs.clear(),
            (None, Some((f, m))) => msgs.retain(|(h, _)| *h & m == f & m),
            (None, None) => {}
        }
        if msgs.is_empty() {
            return vec!["NO DATA".into()];
        }
        msgs.iter()
            .flat_map(|(h, p)| self.frames(&self.header_text(*h), p))
            .collect()
    }

    /// The answers to an OBD-II request to every module (7DF), for a simulated J2534 device: (answer ID, message).
    pub fn broadcast_answers(&mut self, req: &[u8]) -> Vec<(&'static str, Vec<u8>)> {
        self.tick += 1;
        self.broadcast(req)
    }

    /// One module's answers to a request sent to it alone, for a simulated J2534 device: a "response pending" (7F xx 78) is
    /// followed by the real answer, as a module does (the simulated ELM327 leaves asking again to its caller).
    pub fn module_answers(&mut self, tx: u32, req: &[u8]) -> Vec<Vec<u8>> {
        self.tick += 1;
        let Some(first) = self.module(tx, req) else {
            return vec![];
        };
        if first.len() >= 3 && first[0] == 0x7F && first[2] == 0x78 {
            return [vec![first], self.module(tx, req).into_iter().collect()].concat();
        }
        vec![first]
    }

    /// What the engine computer of a vehicle older than CAN (`pre_can`) answers to an OBD-II request, as the data bytes of
    /// its messages (service 06 gives one per result) (service 06 in the form before CAN's): for a simulated K-line (`kline::SimEcu`), which frames them
    /// itself. Empty where the computer has nothing to say, as an ELM327 would show NO DATA.
    pub fn legacy_payloads(&mut self, req: &[u8]) -> Vec<Vec<u8>> {
        self.tick += 1;
        match req {
            [0x06, tid] => legacy_06(*tid),
            _ => self
                .broadcast(req)
                .into_iter()
                .take(1)
                .map(|(_, p)| p)
                .collect(),
        }
    }

    /// The ELM327 protocol number of a pre-CAN car (`pre_can`): 1-2 J1850, 3 ISO 9141-2, 4-5 ISO 14230.
    pub fn legacy_protocol(&self) -> Option<u8> {
        self.legacy.map(|l| l.0)
    }

    /// The request ID whose modules take an address byte first in each frame (Toyota's 750, BMW's 6F1), on this layout.
    pub fn gateway(&self) -> Option<u32> {
        match self.make {
            Make::Toyota => Some(0x750),
            Make::Bmw => Some(BMW_TESTER),
            _ => None,
        }
    }

    /// Every message a request sent on CAN ID `to` (with the address byte `ext` first, for a module behind the gateway)
    /// brings back, for a simulated CAN interface: (answer ID, the address byte, message). OBD-II's broadcast is answered by
    /// every module that has an answer; a module that says "response pending" (7F xx 78) follows it with its answer.
    pub fn can_answers(
        &mut self,
        to: u32,
        ext: Option<u8>,
        req: &[u8],
    ) -> Vec<(u32, Option<u8>, Vec<u8>)> {
        self.tick += 1;
        if to == self.functional() && ext.is_none() {
            return self
                .broadcast(req)
                .into_iter()
                .map(|(h, p)| (self.obd_answer_id(h), None, p))
                .collect();
        }
        let (key, from) = match (self.gateway(), ext) {
            (Some(g), Some(a)) if g == to => (behind(g, a), self.answer_id_of(to, ext)),
            (_, None) => (to, self.answer_id(to)),
            _ => return vec![],
        };
        let Some(first) = self.module(key, req) else {
            return vec![];
        };
        let ext = answer_ext(to, ext);
        let mut out = vec![(from, ext, first.clone())];
        if first.len() >= 3 && first[0] == 0x7F && first[2] == 0x78 {
            out.extend(self.module(key, req).map(|p| (from, ext, p)));
        }
        out
    }

    /// One module's answer to a request sent to it alone: the engine and transmission speak UDS (the transmission refuses
    /// the code status mask FF and takes 2F), the ABS only KWP2000 (as many Toyota modules do), the airbag and instrument
    /// cluster UDS, the air conditioning only ISO 14230's `13` for its codes. A UDS module refuses in ISO 14229-1's order
    /// (`iso_refusal`, ICA-153) and answers nothing to a request with the suppress-positive bit that it carries out; a
    /// KWP2000 module refuses anything else as "not supported" (11). Silence where no module is.
    fn module(&mut self, tx: u32, req: &[u8]) -> Option<Vec<u8>> {
        if let Some(b) = self.bench.as_mut() {
            if b.owns(tx) {
                return b.module(tx, req);
            }
            if b.alone() {
                return None;
            }
        }
        if self.ssm
            && !self.ssm_kline_only
            && tx == 0x7E0
            && matches!(req.first(), Some(0xA0 | 0xA8 | 0xAA | 0xB0 | 0xB8))
        {
            return Some(crate::ssm::made_up::answer(req));
        }
        let refuse = |code: u8| Some(vec![0x7F, req[0], code]);
        if let Some((_, codes)) = self.gmlan.iter().find(|g| g.0 == tx && !self.ms) {
            // GMLAN only: tester present, `A9 81` (the codes: `E9 <count>` and three bytes each), `1A 90` (the VIN); UDS and
            // KWP2000's code requests are refused as "service not supported", everything else too
            return match req {
                [0x3E, 0x00] => Some(vec![0x7E, 0x00]),
                [0xA9, 0x81, _] => {
                    let shown: &[u8] = if self.cleared.contains(&tx) {
                        &[]
                    } else {
                        codes
                    };
                    Some([&[0xE9, (shown.len() / 3) as u8][..], shown].concat())
                }
                [0x1A, 0x90] => Some([&[0x5A, 0x90][..], self.vin.as_bytes()].concat()),
                _ => refuse(0x11),
            };
        }
        if self.busy_data == Some(tx) && req.first() == Some(&0x22) {
            return refuse(0x21);
        }
        let engine = self.engine();
        let ms = self.ms;
        // on 29-bit CAN under an 11-bit vehicle: only the 29-bit modules a test added are there; on the vehicle's own
        // protocol, those are not
        if self.on29 && self.make != Make::Honda && tx <= 0x7FF {
            return None;
        }
        if !self.on29
            && self.make != Make::Honda
            && tx > 0x7FF
            && self.odd.iter().any(|o| o.0 == tx)
        {
            return None;
        }
        if ms && self.make != Make::Ford {
            return None; // nothing of the other layouts is on a medium-speed CAN
        }
        let added = self.odd.iter().any(|o| o.0 == tx);
        let (part, uds, codes): (&[u8], bool, &[u8]) = match (self.make, tx) {
            _ if added && !ms => (b"ICARUS-ODD-ID", true, &[]),
            // the Ford-like layout (`FORD_MODULES`): each module answers on its own bus only
            (Make::Ford, 0x7E0) if !ms => (b"ICARUS-FORD-PCM", true, &[0x01, 0x71, 0x00, 0x09]),
            (Make::Ford, 0x760) if !ms => (b"ICARUS-FORD-ABS", true, &[]),
            (Make::Ford, 0x726) if ms => (b"ICARUS-FORD-BCM", true, &[0x93, 0x42, 0x00, 0x09]),
            (Make::Ford, 0x727) if ms => (b"ICARUS-FORD-ACM", true, &[]),
            (Make::Toyota, 0x7E0) => (b"89661-ICARUS", true, &[0x01, 0x71, 0x00, 0x09]),
            (Make::Toyota, 0x7E1) => (b"35010-ICARUS", true, &[]),
            // the engine and transmission computers' own diagnostic addresses (UDS), beside OBD-II's 7E0/7E1: as on a
            // real truck (ICA-207), `19 02 FF` lists every code each can set, none failed, only "not tested since codes
            // were cleared" (10) and "not tested this cycle" (40)
            (Make::Toyota, 0x700) => (b"89663-ICARUS", true, SUPPORTED_ONLY_ENGINE),
            (Make::Toyota, 0x701) => (b"89535-ICARUS", true, SUPPORTED_ONLY_TRANSMISSION),
            (Make::Toyota, 0x7B0) => (b"89540-ICARUS", false, &[0x52, 0x41, 0x60]),
            (Make::Toyota, 0x780) => (b"89170-ICARUS", true, &[]),
            (Make::Toyota, 0x7C0) => (b"83800-ICARUS", true, &[]),
            (Make::Toyota, 0x7C4) => (b"88650-ICARUS", false, &[0x94, 0x21]),
            // behind the gateway at 750 (keys above any 11-bit ID): the main body module (40), tire pressure (2A)
            (Make::Toyota, 0x7_5040) => (b"89221-ICARUS", true, &[0x92, 0x34, 0x00, 0x09]),
            (Make::Toyota, 0x7_502A) => (b"42607-ICARUS", true, &[]),
            // the BMW-like layout (`BMW_MODULES`), OBD-II's own two computers beside it
            (Make::Bmw, 0x7E0 | 0x6_F112) => (b"ICARUS-BMW-DME", true, &[0x01, 0x71, 0x00, 0x09]),
            (Make::Bmw, 0x7E1 | 0x6_F118) => (b"ICARUS-BMW-EGS", true, &[]),
            (Make::Bmw, 0x6_F101) => (b"ICARUS-BMW-ACSM", true, &[]),
            (Make::Bmw, 0x6_F140) => (b"ICARUS-BMW-FEM", true, &[]),
            (Make::Bmw, 0x6_F160) => (b"ICARUS-BMW-KOMBI", true, &[]),
            (Make::Bmw, 0x6_F163) => (b"ICARUS-NBTEVO", true, &[]),
            // the Honda-like layout (`HONDA_MODULES`): engine with P0171, stability assist with C0210
            (Make::Honda, 0x18DA_10F1) => (b"37820-ICARUS", true, &[0x01, 0x71, 0x00, 0x09]),
            (Make::Honda, 0x18DA_18F1) => (b"28100-ICARUS", true, &[]),
            (Make::Honda, 0x18DA_28F1) => (b"57100-ICARUS", true, &[0x42, 0x10, 0x00, 0x09]),
            (Make::Honda, 0x18DA_30F1) => (b"39980-ICARUS", true, &[]),
            (Make::Honda, 0x18DA_60F1) => (b"78100-ICARUS", true, &[]),
            // the GM-like layout (`GM_MODULES`): the body control module with B1234
            (Make::Gm, 0x7E0) => (b"ICARUS-GM-ECM", true, &[0x01, 0x71, 0x00, 0x09]),
            (Make::Gm, 0x7E2) => (b"ICARUS-GM-TCM", true, &[]),
            (Make::Gm, 0x241) => (b"ICARUS-GM-BCM", true, &[0x92, 0x34, 0x00, 0x09]),
            (Make::Gm, 0x243) => (b"ICARUS-GM-EBCM", true, &[]),
            _ => return None,
        };
        let given = self
            .codes_for
            .iter()
            .find(|c| c.0 == tx)
            .map(|c| c.1.clone());
        // what it can set stays what it was after a clear; what it has stored does not
        let can_set: &[u8] = given.as_deref().unwrap_or(codes);
        let codes: &[u8] = if self.cleared.contains(&tx) {
            &[]
        } else {
            can_set
        };
        if uds {
            let &sid = req.first()?;
            // the suppress-positive bit (ISO 14229-1, 80 in the sub-function): done as asked, and only a refusal answered
            if let [_, sub, ..] = req {
                if SUPPRESSIBLE.contains(&sid) && sub & 0x80 != 0 {
                    let mut plain = req.to_vec();
                    plain[1] &= 0x7F;
                    return self.module(tx, &plain).filter(|a| a.first() == Some(&0x7F));
                }
            }
            let own = module_takes(tx, engine, sid);
            // a module's own way with a service first (`module_takes`), then what every module takes
            let svc = own
                .as_ref()
                .or_else(|| UDS_SERVICES.iter().find(|s| s.sid == sid));
            if let Some(code) = iso_refusal(svc, req, self.extended.contains(&tx)) {
                return refuse(code);
            }
        }
        // several identifiers in one read (22 hi lo hi lo...: longer than a CAN frame from three on, STPX on an OBDLink):
        // one answer with each identifier the module has and its value, in the order asked
        if uds && req.len() > 3 && req[0] == 0x22 && req.len() % 2 == 1 {
            let mut out = vec![0x62];
            for d in req[1..].chunks(2) {
                if let Some(a) = self.module(tx, &[0x22, d[0], d[1]]) {
                    if a.first() == Some(&0x62) {
                        out.extend_from_slice(&a[1..]);
                    }
                }
            }
            return if out.len() > 1 {
                Some(out)
            } else {
                refuse(0x31)
            };
        }
        match (req, uds) {
            ([0x14, 0xFF, 0xFF, 0xFF], true) | ([0x14, 0xFF, 0x00], false) => {
                if self.engine_on {
                    return refuse(0x22);
                }
                self.cleared.insert(tx);
                Some(vec![0x54])
            }
            // another group of codes than all of them
            ([0x14, ..], true) => refuse(0x31),
            ([0x10, s @ (0x01 | 0x03)], true) => {
                if self.session_refused.contains(&(tx, *s)) {
                    return refuse(0x22);
                }
                if *s == 0x03 && self.session_silent.contains(&tx) {
                    self.extended.insert(tx);
                    return None;
                }
                if *s == 0x03 && self.session_misechoed.contains(&tx) {
                    return Some(vec![0x50, 0x01, 0x00, 0x32, 0x01, 0xF4]);
                }
                if *s == 0x03 {
                    self.extended.insert(tx);
                } else {
                    self.extended.remove(&tx);
                    self.driven.retain(|k, _| k.0 != tx); // leaving the session ends every output test
                }
                // with the session's timing, as ISO 14229-1 has it: P2 50 ms (00 32, in 1 ms) and P2* 5000 ms (01 F4, in
                // 10 ms)
                Some(vec![0x50, *s, 0x00, 0x32, 0x01, 0xF4])
            }
            // ECU reset (hard 01, soft 03): refused while the engine runs; a reset module is back in its default session
            ([0x11, r @ (0x01 | 0x03)], true) => {
                if self.engine_on {
                    return refuse(0x22);
                }
                self.extended.remove(&tx);
                self.driven.retain(|k, _| k.0 != tx);
                self.routines.retain(|k| k.0 != tx);
                Some(vec![0x51, *r])
            }
            // (the engine's outputs, and the main body module's horn relay behind the gateway: F101)
            ([0x2F, hi, lo, param, state @ ..], true) if tx == 0x7E0 || tx == NO_SNAPSHOTS => {
                let id = u16::from_be_bytes([*hi, *lo]);
                let own = if tx == 0x7E0 {
                    0xF001..=0xF004
                } else {
                    0xF101..=0xF101
                };
                if !own.contains(&id) {
                    return refuse(0x31);
                }
                if !self.extended.contains(&tx) {
                    return refuse(0x22);
                }
                if let Some(code) = self.outputs_refused.filter(|_| *param == 0x03) {
                    return refuse(code);
                }
                match param {
                    0x00 => {
                        self.driven.remove(&(tx, id));
                    }
                    0x03 if !state.is_empty() => {
                        self.driven.insert((tx, id), state.to_vec());
                    }
                    _ => return refuse(0x31),
                }
                Some([&[0x6F, *hi, *lo, *param][..], state].concat())
            }
            ([0x30, 0x10, param, state @ ..], false) if tx == 0x7B0 => {
                match param {
                    0x00 => {
                        self.driven.remove(&(tx, 0x10));
                    }
                    0x07 if !state.is_empty() => {
                        self.driven.insert((tx, 0x10), state.to_vec());
                    }
                    _ => return refuse(0x12),
                }
                Some(vec![0x70, 0x10, *param])
            }
            // service routines: the engine's throttle relearn (FF00: extended session, engine off; its result 02 when
            // asked for), the cluster's oil life reset (0203)
            ([0x31, 0x01, 0xFF, 0x00], true) if tx == 0x7E0 => {
                if !self.extended.contains(&tx) {
                    return refuse(0x7F);
                }
                if self.engine_on {
                    return refuse(0x22);
                }
                self.routines.insert((tx, 0xFF00));
                Some(vec![0x71, 0x01, 0xFF, 0x00, 0x01])
            }
            ([0x31, 0x03, 0xFF, 0x00], true) if tx == 0x7E0 => {
                if self.routines.contains(&(tx, 0xFF00)) {
                    Some(vec![0x71, 0x03, 0xFF, 0x00, 0x02])
                } else {
                    refuse(0x24)
                }
            }
            // the main body module's window relearn
            ([0x31, 0x01, 0x04, 0x05], true) if tx == NO_SNAPSHOTS => {
                Some(vec![0x71, 0x01, 0x04, 0x05, 0x00])
            }
            ([0x31, 0x01, 0x02, 0x03], true) if tx == 0x7C0 => {
                Some(vec![0x71, 0x01, 0x02, 0x03, 0x00])
            }
            ([0x31, ..], true) => refuse(0x31),
            // the BMW-like engine's coolant (tenths of a kelvin: 354.1), and a value longer than one frame; the airbag
            // module would answer the same read, so a test sees whether one was sent
            ([0x22, 0x43, 0x00], true) if matches!(tx, 0x6_F112 | 0x6_F101 | 0x6_F140) => {
                Some(vec![0x62, 0x43, 0x00, 0x0D, 0xD5])
            }
            ([0x22, 0x43, 0x01], true) if tx == 0x6_F112 => {
                Some([&[0x62, 0x43, 0x01][..], &(1..=20).collect::<Vec<u8>>()].concat())
            }
            ([0x3E, 0x00], true) => Some(vec![0x7E, 0x00]),
            ([0x3E, 0x00], false) => refuse(0x12),
            ([0x3E, 0x01], false) => Some(vec![0x7E]),
            ([0x01, pid], _) if tx == engine => self
                .engine_pid(*pid)
                .map(|d| [&[0x41, *pid][..], &d].concat()),
            ([0x19, 0x02, 0xFF], true) if tx == 0x7E1 => refuse(0x31),
            // snapshot records (UDS freeze frames, ICA-176): 19 03 lists one record (01; the engine's UDS side at 700 a
            // second, 02) for each code with a failure bit; 19 04 <code> <record or FF> gives them (`snapshot_records`)
            ([0x19, 0x03], true) => {
                let mut out = vec![0x59, 0x03];
                for c in codes
                    .chunks(4)
                    .filter(|c| c.len() == 4 && crate::uds::uds_failed(c[3]))
                {
                    for record in 1..=if tx == 0x700 { 2u8 } else { 1 } {
                        out.extend_from_slice(&[c[0], c[1], c[2], record]);
                    }
                }
                Some(out)
            }
            ([0x19, 0x04, a, b, ft, record], true) => {
                let Some(c) = codes.chunks(4).find(|c| {
                    c.len() == 4 && c[..3] == [*a, *b, *ft] && crate::uds::uds_failed(c[3])
                }) else {
                    return refuse(0x31);
                };
                let all = snapshot_records(tx);
                // the records one after another; one asked by its number is cut out of them
                let records: Vec<u8> = match *record {
                    0xFF => all,
                    0x01 if tx == 0x700 => all[..FIRST_RECORD].to_vec(),
                    0x02 if tx == 0x700 => all[FIRST_RECORD..].to_vec(),
                    0x01 => all,
                    _ => return refuse(0x31),
                };
                Some([&[0x59, 0x04, *a, *b, *ft, c[3]][..], &records].concat())
            }
            ([0x18, ..], false) if tx == 0x7C4 => refuse(0x11),
            ([0x13, ..], false) if tx == 0x7C4 => {
                Some([&[0x53, (codes.len() / 2) as u8][..], codes].concat())
            }
            // every code the module can set (19 0A, ICA-125; made up): the status bits it supports, then its own codes,
            // cleared or not, and the two every simulated module can set (`ALSO_SETTABLE`), each with its status now in
            // those bits (not tested, once cleared)
            ([0x19, 0x0A], true) => {
                if tx == 0x7C0 && self.meter_busy {
                    self.meter_busy = false;
                    return refuse(0x78);
                }
                let available = if self.no_status_bits.contains(&tx) {
                    0x00
                } else {
                    self.availability
                        .iter()
                        .find(|a| a.0 == tx)
                        .map_or(0xFF, |a| a.1)
                };
                let cleared = self.cleared.contains(&tx);
                let mut out = vec![0x59, 0x0A, available];
                for c in can_set
                    .chunks(4)
                    .filter(|c| c.len() == 4)
                    .chain(ALSO_SETTABLE.chunks(4))
                {
                    let status = if cleared { 0x50 } else { c[3] };
                    out.extend_from_slice(&[c[0], c[1], c[2], status & available]);
                }
                Some(out)
            }
            ([0x19, 0x02, mask], true) => {
                if tx == 0x7C0 && self.meter_busy {
                    self.meter_busy = false;
                    return refuse(0x78);
                }
                // a module that supports no status bits (`with_no_status_bits`): availability 00, every code it has
                if self.no_status_bits.contains(&tx) {
                    return Some([&[0x59, 0x02, 0x00][..], codes].concat());
                }
                // as ISO 14229-1 has a module answer: its own availability mask (the status bits it supports, not the
                // mask asked with), then each code whose status, in the bits it supports, shares one with the mask
                let available = self
                    .availability
                    .iter()
                    .find(|a| a.0 == tx)
                    .map_or(0xFF, |a| a.1);
                let mut out = vec![0x59, 0x02, available];
                for c in codes.chunks(4).filter(|c| c.len() == 4) {
                    let status = c[3] & available;
                    if status & mask != 0 {
                        out.extend_from_slice(&[c[0], c[1], c[2], status]);
                    }
                }
                Some(out)
            }
            ([0x18, ..], false) => Some([&[0x58, (codes.len() / 3) as u8][..], codes].concat()),
            // settings: the cluster's chime (UDS, changed only in the extended session), the ABS module's buzzer (KWP2000,
            // changed only with the engine off)
            ([0x22, 0xA0, lo @ 0x01..=0x04], true) if tx == 0x7C0 => {
                let id = u16::from_be_bytes([0xA0, *lo]);
                Some([&[0x62, 0xA0, *lo][..], &self.settings[&(tx, id)]].concat())
            }
            ([0x22, 0xA1, 0x01], true) if tx == NO_SNAPSHOTS => {
                Some([&[0x62, 0xA1, 0x01][..], &self.settings[&(tx, 0xA101)]].concat())
            }
            ([0x2E, 0xA1, 0x01, v @ ..], true) if tx == NO_SNAPSHOTS => {
                if v.len() != 1 {
                    return refuse(0x13);
                }
                self.settings.insert((tx, 0xA101), v.to_vec());
                Some(vec![0x6E, 0xA1, 0x01])
            }
            // A001 takes 00 or 01; A002 any byte (three settings share it); A003 two bytes, 30-180 km/h; A004 one
            // byte, 16-32 °C in half degrees
            ([0x2E, hi, lo, v @ ..], true) if tx == 0x7C0 => {
                let id = u16::from_be_bytes([*hi, *lo]);
                if !(0xA001..=0xA004).contains(&id) {
                    return refuse(0x31);
                }
                if !self.extended.contains(&tx) {
                    return refuse(0x7F);
                }
                let len = if id == 0xA003 { 2 } else { 1 };
                if v.len() != len {
                    return refuse(0x13);
                }
                let out_of_range = match id {
                    0xA001 => v[0] > 1,
                    // 00 00 is "off", as the module keeps it from the factory, outside the range a driver sets
                    0xA003 => !matches!(u16::from_be_bytes([v[0], v[1]]), 0 | 30..=180),
                    0xA004 => !(32..=64).contains(&v[0]),
                    _ => false,
                };
                if out_of_range {
                    return refuse(0x31);
                }
                if len == 2 {
                    self.settings.insert((tx, id), v.to_vec());
                    return Some(vec![0x6E, *hi, *lo]);
                }
                let flip = if id == 0xA002 {
                    self.a002_flip.take().unwrap_or(0)
                } else {
                    0
                };
                self.settings.insert((tx, id), vec![v[0] ^ flip]);
                Some(vec![0x6E, *hi, *lo])
            }
            ([0x21, 0x20], false) if tx == 0x7B0 => {
                Some([&[0x61, 0x20][..], &self.settings[&(tx, 0x20)]].concat())
            }
            ([0x3B, 0x20, v @ ..], false) if tx == 0x7B0 => {
                if self.engine_on {
                    return refuse(0x22);
                }
                if v.len() != 1 {
                    return refuse(0x13);
                }
                self.settings.insert((tx, 0x20), v.to_vec());
                Some(vec![0x7B, 0x20])
            }
            // module data (`moddata`, the built-in set in data/sim): made-up identifiers
            ([0x22, 0x1F, 0x01], true) if tx == 0x700 => {
                let rpm = if self.engine_on { 700u16 * 4 } else { 0 };
                let mut d = vec![0x62, 0x1F, 0x01];
                // coolant 90 °C, intake air 30 °C (+40), engine speed (x4), road speed 0 km/h, knock correction -2.0°
                // (signed, x2), battery 14.1 V (x10), then a calibration tag and padding the definition leaves unnamed
                d.extend([130, 70]);
                d.extend(rpm.to_be_bytes());
                d.extend([0, (-4i8) as u8, if self.engine_on { 141 } else { 125 }]);
                d.extend(b"ICARUS");
                d.extend([0u8; 7]);
                Some(d)
            }
            // an identifier no definition names (as a capture leaves it): a constant, engine speed (x 2, high byte first),
            // another constant
            ([0x22, 0x1F, 0x06], true) if tx == 0x700 => {
                let raw = (self.engine_rpm() * 2.0) as u16;
                Some([&[0x62, 0x1F, 0x06, 0x01][..], &raw.to_be_bytes(), &[0x5A]].concat())
            }
            // another identifier no definition names: a constant, the brake pedal switch (bit 0), another constant
            ([0x22, 0x1F, 0x07], true) if tx == 0x700 => {
                self.brake_reads += 1;
                let pressed = matches!(self.brake_reads, 30..=59 | 90..=119);
                Some(vec![0x62, 0x1F, 0x07, 0x00, 0x40 | pressed as u8, 0x10])
            }
            // identifiers behind the extended session (ICA-189; the sim set's 1F05 says needs_session = "10 03"): refused
            // in the default session with 7F 22 7F, as a European module does, and answered inside it
            ([0x22, 0x1F, lo @ (0x05 | 0x0B)], true) if tx == 0x700 => {
                if !self.extended.contains(&tx) {
                    return refuse(0x7F);
                }
                if self
                    .refused_in_session
                    .contains(&(tx, u16::from_be_bytes([0x1F, *lo])))
                {
                    return refuse(0x31);
                }
                Some(vec![0x62, 0x1F, *lo, 0x2A])
            }
            ([0x22, 0x1F, 0x02], true) if tx == 0x700 => {
                if self.data_busy {
                    self.data_busy = false;
                    return refuse(0x78);
                }
                // short-term and long-term fuel trim, bank 1 ((x - 128) / 1.28 %)
                Some(vec![0x62, 0x1F, 0x02, 131, 115])
            }
            ([0x22, 0x1F, 0x11], true) if tx == 0x701 => {
                // fluid temperature 82 °C (+40), output shaft 1000 rpm, gear 3, lock-up on (bit 0 of the last byte)
                Some(vec![0x62, 0x1F, 0x11, 122, 0x03, 0xE8, 3, 0x01])
            }
            ([0x22, 0x1F, 0x21], true) if tx == 0x780 => {
                // a data answer at the airbag module, which the module-data gates must never let a request reach
                Some(vec![0x62, 0x1F, 0x21, 0x00])
            }
            // KWP2000-style local identifiers on the OBD-II address, with Toyota-style bit maps of them (`local_id`)
            ([0x21, id], true) if tx == 0x7E0 => match local_id(*id) {
                Ok(d) => Some([&[0x61, *id][..], &d].concat()),
                Err(code) => refuse(code),
            },
            ([0x21, ..], true) => refuse(0x31),
            ([0x22, 0xF1, 0x87], true) => Some([&[0x62, 0xF1, 0x87][..], part].concat()),
            // the tire pressure module behind the gateway: each tire's position (1-4), then pressures in 0.1 psi steps
            ([0x22, 0x20, 0x21], true) if tx == 0x7_502A => {
                Some(vec![0x62, 0x20, 0x21, 1, 2, 3, 4, 0x01, 0x5E, 0x01, 0x60])
            }
            ([0x22, 0xF1, 0x88], true) if tx == engine && self.reflashed => {
                Some([&[0x62, 0xF1, 0x88][..], b"ICARUS-SW-0002"].concat())
            }
            ([0x22, 0xF1, 0x88], true) => {
                Some([&[0x62, 0xF1, 0x88][..], b"ICARUS-SW-0001"].concat())
            }
            ([0x22, 0xF1, 0x89], true) if tx == engine && self.reflashed => {
                Some([&[0x62, 0xF1, 0x89][..], b"2.0"].concat())
            }
            ([0x22, 0xF1, 0x90], true) if self.module_vins.iter().any(|v| v.0 == tx) => {
                let kept = self
                    .module_vins
                    .iter()
                    .find(|v| v.0 == tx)
                    .map(|v| v.1.as_bytes());
                Some([&[0x62, 0xF1, 0x90][..], kept.unwrap_or_default()].concat())
            }
            ([0x22, 0xF1, 0x90], true) if tx == engine => {
                Some([&[0x62, 0xF1, 0x90][..], self.vin.as_bytes()].concat())
            }
            // the cluster's as-built block (Ford's configuration identifiers DE00-DE02, made up)
            ([0x22, 0xDE, n @ 0..=2], true) if tx == 0x7C0 => {
                Some(vec![0x62, 0xDE, *n, 0x2A, *n, 0x14, 0x07])
            }
            // a block a test gave the module (`with_block`)
            ([0x22, 0xDE, n], _) if self.blocks.iter().any(|b| b.0 == tx && *n <= b.1) => {
                Some(vec![0x62, 0xDE, *n, 0xB0, *n])
            }
            // more of the cluster's identification block (F180-F1FF; ICA-125, made up): a version it gives, a maker's
            // identifier that holds the vehicle's VIN, and an identifier it has but keeps behind security access
            ([0x22, 0xF1, 0x95], true) if tx == 0x7C0 => Some(vec![0x62, 0xF1, 0x95, 0x02, 0x07]),
            ([0x22, 0xF1, 0xA0], true) if tx == 0x7C0 => {
                Some([&[0x62, 0xF1, 0xA0][..], self.vin.as_bytes()].concat())
            }
            ([0x22, 0xF1, 0xA2], true) if tx == 0x7C0 => refuse(0x33),
            ([0x22, ..], true) => refuse(0x31),
            _ => refuse(0x11),
        }
    }

    /// The transmission's vehicle speed (its one live value): standing still, or a replayed drive's speed.
    fn tcm_speed(&self) -> u8 {
        self.replayed(0x0D, &[0]).map_or(0, |b| b[0])
    }

    /// Answers to OBD's broadcast (7DF), from every module that has one.
    fn broadcast(&mut self, req: &[u8]) -> Vec<(&'static str, Vec<u8>)> {
        let mut msgs: Vec<(&'static str, Vec<u8>)> = Vec::new();
        if self.ms {
            return msgs; // OBD-II is on the main bus only
        }
        if let Some(b) = self.bench.as_mut() {
            return b.broadcast(req);
        }
        if self.uds_obd {
            return self.uds_obd_broadcast(req);
        }
        match req {
            [0x01, pids @ ..] if pids.len() > 1 => {
                // several PIDs (CAN, up to six): one answer per module with each PID it has, in the order asked
                let mut engine = vec![0x41];
                for p in pids {
                    if let Some(d) = self.engine_pid(*p) {
                        engine.push(*p);
                        engine.extend(d);
                    }
                }
                if engine.len() > 1 {
                    msgs.push(("7E8", engine));
                }
                let tcm: Vec<u8> = pids
                    .iter()
                    .filter(|p| TCM_PIDS.contains(p))
                    .flat_map(|p| [*p, self.tcm_speed()])
                    .collect();
                if !tcm.is_empty() {
                    msgs.push(("7E9", [&[0x41][..], &tcm].concat()));
                }
            }
            [0x01, pid] => {
                if let Some(d) = self.engine_pid(*pid) {
                    msgs.push(("7E8", [&[0x41, *pid][..], &d].concat()));
                }
                if *pid == 0x00 || TCM_PIDS.contains(pid) {
                    let d = if *pid == 0x00 {
                        Self::bitmap(TCM_PIDS, 0).to_vec()
                    } else {
                        vec![self.tcm_speed()]
                    };
                    msgs.push(("7E9", [&[0x41, *pid][..], &d].concat()));
                }
            }
            [0x03] => {
                msgs.push((
                    "7E8",
                    match &self.obd_codes {
                        _ if self.cleared.contains(&0x7E0) => vec![0x43, 0x00],
                        Some((stored, _)) => {
                            [&[0x43, (stored.len() / 2) as u8][..], stored].concat()
                        }
                        None => vec![0x43, 0x01, 0x01, 0x71],
                    },
                ));
                msgs.push(("7E9", vec![0x43, 0x00]));
            }
            [0x04] => {
                for (id, module) in [("7E8", 0x7E0), ("7E9", 0x7E1)] {
                    if self.engine_on {
                        msgs.push((id, vec![0x7F, 0x04, 0x22]));
                    } else {
                        self.cleared.insert(module);
                        msgs.push((id, vec![0x44]));
                    }
                }
            }
            [0x02, pid, 0x00] if !self.cleared.contains(&0x7E0) => {
                if let Some(d) = Self::frozen(*pid) {
                    msgs.push(("7E8", [&[0x42, *pid, 0x00][..], &d].concat()));
                }
            }
            [0x06, mid] => {
                if let Some(d) = Self::mode06(*mid, !self.no_misfire_tests, self.diesel) {
                    msgs.push(("7E8", [&[0x46][..], &d].concat()));
                }
            }
            [0x07] => msgs.push((
                "7E8",
                match &self.obd_codes {
                    Some((_, pending)) if !self.cleared.contains(&0x7E0) => {
                        [&[0x47, (pending.len() / 2) as u8][..], pending].concat()
                    }
                    _ => vec![0x47, 0x00],
                },
            )),
            [0x0A] => msgs.push(("7E8", vec![0x4A, 0x00])),
            // the info types each answers below, as a bit map numbered like the PID maps (ICA-125)
            [0x09, 0x00] => {
                for (id, info) in [("7E8", ENGINE_INFO), ("7E9", TCM_INFO)] {
                    msgs.push((id, [&[0x49, 0x00][..], &Self::bitmap(info, 0)].concat()));
                }
            }
            [0x09, 0x02] => {
                self.next_vin();
                msgs.push((
                    "7E8",
                    [&[0x49, 0x02, 0x01][..], self.vin.as_bytes()].concat(),
                ))
            }
            [0x09, 0x04] => {
                let engine: &[u8] = if self.reflashed {
                    b"ICARUS-SIM-CAL02"
                } else {
                    b"ICARUS-SIM-CAL01"
                };
                msgs.push(("7E8", [&[0x49, 0x04, 0x01][..], engine].concat()));
                msgs.push((
                    "7E9",
                    [&[0x49, 0x04, 0x01][..], b"ICARUS-SIM-TCM01"].concat(),
                ));
            }
            [0x09, 0x06] if self.reflashed => {
                msgs.push(("7E8", vec![0x49, 0x06, 0x01, 0x20, 0x00, 0x00, 0x02]))
            }
            [0x09, 0x06] => msgs.push(("7E8", vec![0x49, 0x06, 0x01, 0x1C, 0xA5, 0x0F, 0x3E])),
            // in-use performance tracking (ICA-173), 20 counters: the conditions met and the ignition cycles, then each
            // monitor's completions and conditions (catalyst, oxygen sensor, EGR/VVT, secondary air, evaporative system,
            // secondary oxygen sensor; no bank 2 and no secondary air on this engine)
            [0x09, 0x08] => {
                let counters: [u16; 20] = [
                    1105, 1482, 612, 1105, 0, 0, 980, 1105, 0, 0, 842, 1105, 0, 0, 96, 310, 955,
                    1105, 0, 0,
                ];
                let mut d = vec![0x49, 0x08, counters.len() as u8];
                d.extend(counters.iter().flat_map(|c| c.to_be_bytes()));
                msgs.push(("7E8", d));
            }
            [0x09, 0x0A] => {
                msgs.push((
                    "7E8",
                    [&[0x49, 0x0A, 0x01][..], b"ECM\0-EngineControl\0"].concat(),
                ));
                msgs.push((
                    "7E9",
                    [&[0x49, 0x0A, 0x01][..], b"TCM\0-TransmisCtrl\0\0"].concat(),
                ));
            }
            _ => {}
        }
        msgs
    }

    /// Answers to a request to every module on OBD over UDS (`on_uds_obd`). Made up: the engine has P0171 stored, with
    /// the check-engine light asked for and permanent, and P0128 pending with failure type 1C; by readiness group, misfire,
    /// the fuel system and the oxygen sensor complete, the catalyst and the evaporative system not complete since the
    /// clear nor this drive cycle (a test not completed since the clear has not completed this cycle either); it has no
    /// secondary air. The transmission gives its speed, calibration ID and name. A request a module does not take is not
    /// answered, as a module says nothing of what it does not support to a request sent to every module.
    fn uds_obd_broadcast(&mut self, req: &[u8]) -> Vec<(&'static str, Vec<u8>)> {
        // status bytes (ISO 14229-1): confirmed and failing with the light asked for; pending; not completed since the
        // clear and this drive cycle; completed
        const STORED: u8 = 0xAF;
        const PENDING: u8 = 0x24;
        const NOT_RUN: u8 = 0x50;
        const DONE: u8 = 0x00;
        let engine_codes: &[([u8; 3], u8)] =
            &[([0x01, 0x71, 0x00], STORED), ([0x01, 0x28, 0x1C], PENDING)];
        let group: &[(u8, [u8; 3], u8)] = &[
            (0x01, [0x03, 0x00, 0x00], DONE),
            (0x02, [0x01, 0x71, 0x00], STORED),
            (0x04, [0x04, 0x20, 0x00], NOT_RUN),
            (0x06, [0x04, 0x42, 0x00], NOT_RUN),
            (0x09, [0x01, 0x30, 0x00], DONE),
        ];
        let records = |list: &mut Vec<u8>, codes: &mut dyn Iterator<Item = ([u8; 3], u8)>| {
            for (c, s) in codes {
                list.extend(c);
                list.push(s);
            }
        };
        let mut msgs = Vec::new();
        match req {
            [0x22, dids @ ..] if !dids.is_empty() && dids.len() % 2 == 0 => {
                for (id, engine) in [("7E8", true), ("7E9", false)] {
                    let mut d = vec![0x62];
                    for did in dids.chunks(2) {
                        let data = match (did[0], did[1], engine) {
                            (0xF4, pid, true) => self.engine_pid(pid),
                            (0xF4, 0x00, false) => Some(Self::bitmap(TCM_PIDS, 0).to_vec()),
                            (0xF4, pid, false) if TCM_PIDS.contains(&pid) => {
                                Some(vec![self.tcm_speed()])
                            }
                            (0xF8, 0x02, true) => Some(self.vin.as_bytes().to_vec()),
                            (0xF8, 0x04, true) => Some(b"ICARUS-SIM-CAL01".to_vec()),
                            (0xF8, 0x04, false) => Some(b"ICARUS-SIM-TCM01".to_vec()),
                            (0xF8, 0x06, true) => Some(vec![0x1C, 0xA5, 0x0F, 0x3E]),
                            (0xF8, 0x0A, true) => Some(b"ECM\0-EngineControl\0".to_vec()),
                            (0xF8, 0x0A, false) => Some(b"TCM\0-TransmisCtrl\0\0".to_vec()),
                            _ => None,
                        };
                        if let Some(data) = data {
                            d.extend(did);
                            d.extend(data);
                        }
                    }
                    if d.len() > 1 {
                        msgs.push((id, d));
                    }
                }
            }
            // codes by status and severity: each code its severity (none given, 00), three bytes and its status
            [0x19, 0x42, 0x33, mask, _] => {
                let mut d = vec![0x59, 0x42, 0x33, 0xFF, 0xE0, 0x04];
                for (c, s) in engine_codes.iter().filter(|(_, s)| s & mask != 0) {
                    d.push(0x00);
                    d.extend(c);
                    d.push(*s);
                }
                msgs.push(("7E8", d));
                msgs.push(("7E9", vec![0x59, 0x42, 0x33, 0xFF, 0xE0, 0x04]));
            }
            [0x19, 0x55, 0x33] => {
                let mut d = vec![0x59, 0x55, 0x33, 0xFF, 0x04];
                records(&mut d, &mut engine_codes.iter().take(1).copied());
                msgs.push(("7E8", d));
            }
            [0x19, 0x56, 0x33, g] => {
                let mut d = vec![0x59, 0x56, 0x33, 0xFF, 0x04, *g];
                records(
                    &mut d,
                    &mut group
                        .iter()
                        .filter(|(id, _, _)| id == g)
                        .map(|(_, c, s)| (*c, *s)),
                );
                msgs.push(("7E8", d));
            }
            _ => {}
        }
        msgs
    }

    fn handle(&mut self, cmd: &str) {
        if let Some(running) = &self.engine_from {
            self.engine_on = running();
        }
        let raw = cmd.trim();
        if self.echo {
            self.output.extend(raw.as_bytes());
            self.output.push_back(b'\r');
        }
        let c: String = raw
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
            .to_uppercase();
        let ok = vec!["OK".to_string()];
        let reply: Vec<String> = match c.as_str() {
            "ATZ" | "ATWS" => {
                (self.echo, self.headers, self.spaces) = (true, false, true);
                (self.caf, self.csm, self.cmm) = (true, !self.loud, u8::from(self.loud));
                (self.header, self.filter, self.priority) = (self.functional(), None, 0x18);
                (self.cea, self.tester, self.wait) = (None, TESTER, ADAPTER_WAIT);
                self.flow = (String::new(), false);
                self.ms = false;
                // memory on again (pin 5 high), and the protocol kept as the default taken up
                self.memory = true;
                self.start_on_stored();
                // a full reset puts the serial speed back too (the ELM327 datasheet: a speed set by AT BRD lasts until
                // AT Z; the warm start AT WS keeps it)
                if let Some(line) = self.serial.as_mut().filter(|_| c == "ATZ") {
                    (line.adapter, line.switch) = (line.power_on, None);
                }
                vec!["".into(), ELM_ID.into()]
            }
            "ATI" => vec![ELM_ID.into()],
            // the memory function on or off (ICA-238): Icarus never sends either (`elm::MEMORY_COMMANDS`)
            "ATM0" | "ATM1" => {
                self.memory = c.ends_with('1');
                ok
            }
            _ if c.starts_with("STBR") && !c.starts_with("STBRT") && self.stn => {
                self.change_speed(c[4..].parse().ok());
                return;
            }
            _ if c.starts_with("ATBRD") && (self.stn || self.brd) => {
                let div = u32::from_str_radix(&c[5..], 16).ok().filter(|d| *d > 0);
                self.change_speed(div.map(|d| 4_000_000 / d));
                return;
            }
            "ATE0" | "ATE1" => {
                self.echo = c.ends_with('1');
                ok
            }
            "ATH0" | "ATH1" => {
                self.headers = c.ends_with('1');
                ok
            }
            "ATS0" | "ATS1" => {
                self.spaces = c.ends_with('1');
                ok
            }
            // the protocol it is on: "A" first when the automatic search chose it (ATSP0; still so once the search has
            // found it), the number alone after a protocol was set or tried by itself (ATTP6)
            "ATDPN" => {
                vec![format!(
                    "{}{}",
                    if self.auto { "A" } else { "" },
                    self.protocol_digit()
                )]
            }
            "ATMA" | "STMA" | "STM" => {
                if c != "ATMA" && !self.stn {
                    self.say(&["?".to_string()]);
                    return;
                }
                self.monitoring = Some(0);
                self.bus_seen = shared_now();
                self.stma = c != "ATMA";
                self.stm_filtered = c == "STM";
                self.acked |= !self.csm || (self.stn && self.cmm != 0);
                return;
            }
            "STI" if self.stn => vec![STI.into()],
            "STDI" if self.stn => vec![STDI.into()],
            // ATCRA's answer ID stays until ATCRA alone clears it, whatever is said of the pass filters or the filter and
            // mask after it: whether a real ELM327 or STN lets those replace it is not known here, so the simulated
            // adapter takes the case that needs Icarus to clear it (`Elm::probe`)
            "STFCP" if self.stn => {
                (self.sf, self.sm) = (0, 0);
                ok
            }
            _ if c.starts_with("STFAP") && self.stn => {
                let parts: Vec<Option<u32>> = c[5..]
                    .split(',')
                    .map(|p| u32::from_str_radix(p.trim(), 16).ok())
                    .collect();
                match parts.as_slice() {
                    [Some(f), Some(m)] => {
                        (self.sf, self.sm) = (*f, *m);
                        ok
                    }
                    _ => vec!["?".into()],
                }
            }
            "STCMM0" | "STCMM1" if self.stn => {
                self.cmm = u8::from(c.ends_with('1'));
                ok
            }
            // the medium-speed CAN (ISO 15765, 11-bit, 125 kbit/s on pins 3 and 11); ATSP goes back to the main bus
            "STP53" if self.stn => {
                self.ms = true;
                ok
            }
            // one long request, split into frames by the adapter: STPX H:header,D:data[,R:answers]
            _ if c.starts_with("STPX") && self.stn => {
                let field = |k: &str| {
                    c[4..]
                        .split(',')
                        .find_map(|f| f.strip_prefix(k).map(str::to_string))
                };
                let req = field("D:").filter(|d| d.len() % 2 == 0).and_then(|d| {
                    (0..d.len())
                        .step_by(2)
                        .map(|i| u8::from_str_radix(&d[i..i + 2], 16).ok())
                        .collect::<Option<Vec<u8>>>()
                });
                match (
                    field("H:").and_then(|h| u32::from_str_radix(&h, 16).ok()),
                    req,
                ) {
                    (Some(h), Some(req)) if !req.is_empty() => {
                        let kept = std::mem::replace(&mut self.header, h);
                        let r = self.answer(&req);
                        self.header = kept;
                        r
                    }
                    _ => vec!["?".into()],
                }
            }
            "ATCAF0" | "ATCAF1" => {
                self.caf = c.ends_with('1');
                ok
            }
            "ATCSM0" | "ATCSM1" => {
                self.csm = c.ends_with('1');
                ok
            }
            // three digits for 11-bit IDs, eight for 29-bit; ATCRA's one answer ID, when set, still goes first (above)
            _ if c.starts_with("ATCF")
                && matches!(c.len(), 7 | 12)
                && u32::from_str_radix(&c[4..], 16).is_ok() =>
            {
                self.cf = u32::from_str_radix(&c[4..], 16).unwrap_or(0);
                ok
            }
            _ if c.starts_with("ATCM")
                && matches!(c.len(), 7 | 12)
                && u32::from_str_radix(&c[4..], 16).is_ok() =>
            {
                self.cm = u32::from_str_radix(&c[4..], 16).unwrap_or(0);
                ok
            }
            "ATCRA" => {
                (self.cf, self.cm) = (0, 0);
                self.filter = None;
                ok
            }
            "ATCEA" => {
                self.cea = None;
                ok
            }
            _ if c.starts_with("ATTA") && c.len() == 6 => match u8::from_str_radix(&c[4..], 16) {
                Ok(a) => {
                    self.tester = a;
                    ok
                }
                Err(_) => vec!["?".into()],
            },
            _ if c.starts_with("ATST") && c.len() == 6 => match u8::from_str_radix(&c[4..], 16) {
                Ok(w) => {
                    self.wait = if w == 0 { ADAPTER_WAIT } else { w };
                    ok
                }
                Err(_) => vec!["?".into()],
            },
            // Subaru's K-line (`Elm::ssm_kline`) and the way back from it
            "ATIB48" | "ATSW00" | "ATBI" | "ATAL" | "ATSH8010F0" | "ATSRF0" => {
                self.ssm_set.push(c.to_string());
                ok
            }
            "ATIB10" | "ATSW92" | "ATNL" | "ATAR" => {
                let undone = match &c[..4] {
                    "ATNL" => "ATAL",
                    "ATAR" => "ATSR",
                    k => k,
                };
                self.ssm_set
                    .retain(|s| !s.starts_with(undone) && s != "ATBI" && s != "ATSH8010F0");
                ok
            }
            _ if c.starts_with("ATCEA") && c.len() == 7 => match u8::from_str_radix(&c[5..], 16) {
                Ok(a) => {
                    self.cea = Some(a);
                    ok
                }
                Err(_) => vec!["?".into()],
            },
            // 11-bit CAN: ATSH and ATCRA take three digits; 29-bit: ATSH the header's lower three bytes (under ATCP's
            // priority byte), ATCRA all four
            _ if c.starts_with("ATSH") || c.starts_with("ATCRA") => {
                let sh = c.starts_with("ATSH");
                let digits = &c[if sh { 4 } else { 5 }..];
                let wide = self.make == Make::Honda || self.on29;
                match (u32::from_str_radix(digits, 16), digits.len(), wide, sh) {
                    (Ok(id), 3, false, true) => {
                        self.header = id;
                        ok
                    }
                    (Ok(id), 3, false, false) => {
                        self.filter = Some(id);
                        ok
                    }
                    (Ok(id), 6, true, true) => {
                        self.header = self.priority << 24 | id;
                        ok
                    }
                    (Ok(id), 8, true, false) if id <= 0x1FFF_FFFF => {
                        self.filter = Some(id);
                        ok
                    }
                    _ => vec!["?".into()],
                }
            }
            _ if c.starts_with("ATCP") && c.len() == 6 => match u32::from_str_radix(&c[4..], 16) {
                Ok(p) if p <= 0x1F => {
                    self.priority = p;
                    // the header's other bytes stay; its priority follows
                    self.header = p << 24 | (self.header & 0xFF_FFFF);
                    ok
                }
                _ => vec!["?".into()],
            },
            _ if c.starts_with("ATFCSH") => ok,
            _ if c.starts_with("ATFCSD") => {
                self.flow.0 = c[6..].to_string();
                ok
            }
            _ if c.starts_with("ATFCSM") => {
                self.flow.1 = c == "ATFCSM1";
                ok
            }
            "ATRV" => vec![match self.battery_volts() {
                Some(v) => format!("{v:.1}V"),
                None => "?".into(),
            }],
            // set a protocol (ATSP, written as the default whatever the memory function says) or try one (ATTP, no
            // write of its own; stored once found valid with the memory function on): both put the adapter on an
            // OBD-II protocol, the main bus. 0 is the automatic search (00 too: ATSP00 writes it as the stored
            // protocol), and A before or after a protocol a search that tries that one first; A alone is protocol A,
            // J1939
            _ if c.starts_with("ATSP") || c.starts_with("ATTP") => {
                let p = &c[4..];
                self.ms = false;
                self.searching = matches!(p, "0" | "00")
                    || (p.len() == 2 && (p.starts_with('A') || p.ends_with('A')));
                self.auto = self.searching;
                self.tried = (!self.searching).then(|| p.to_string());
                self.unproven = true;
                self.on29 = !self.searching && on_protocol(p, "7");
                if c.starts_with("ATSP") {
                    match p {
                        // since the ELM327's v1.3 these set the search without writing it
                        "0" | "A0" | "0A" => {}
                        "00" => self.stored = "0".into(),
                        _ if self.searching => self.stored = format!("A{}", p.replace('A', "")),
                        _ => self.stored = p.to_string(),
                    }
                }
                ok
            }
            // closes the protocol: the next request starts it again (between one protocol tried and the next)
            "ATPC" => ok,
            _ if c.starts_with("ATL") || c.starts_with("ATST") || c.starts_with("ATAT") => ok,
            _ if c.starts_with("AT") || c.starts_with("ST") => vec!["?".into()],
            _ if c.len() >= 2
                && c.chars().all(|ch| ch.is_ascii_hexdigit())
                && (c.len().is_multiple_of(2) || !self.no_count) =>
            {
                // an odd digit after the bytes is the response count (the ELM327 datasheet's "number of responses"):
                // the adapter prompts after that many lines instead of waiting for more
                let count = (!c.len().is_multiple_of(2))
                    .then(|| usize::from_str_radix(&c[c.len() - 1..], 16).unwrap_or(0));
                let req: Vec<u8> = (0..c.len() - 1)
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&c[i..i + 2], 16).unwrap())
                    .collect();
                let mut lines = if self.ssm_set.iter().any(|s| s == "ATIB48") {
                    self.ssm_line_answer(&req)
                } else if self.caf && req.len() > if self.cea.is_some() { 6 } else { 7 } {
                    // more than one CAN frame carries: an ELM327 sends single frames only
                    vec!["?".into()]
                } else if self.caf {
                    self.answer(&req)
                } else {
                    // auto-formatting off: the bytes go out as the whole frame, so the first is read as ISO-TP's length
                    match req.first().map(|&b| b as usize) {
                        Some(len @ 1..=7) if req.len() > len => self.answer(&req[1..1 + len]),
                        _ => vec!["NO DATA".into()],
                    }
                };
                if let Some(n) = count.filter(|n| *n > 0) {
                    lines.truncate(n);
                }
                // a search that finds no module answering on any protocol (OBD over UDS answers no 01 00)
                if self.uds_obd && self.searching && lines == ["NO DATA"] {
                    lines = vec!["SEARCHING...".into(), "UNABLE TO CONNECT".into()];
                } else if lines != ["NO DATA"]
                    && lines != ["?"]
                    && !lines.iter().any(|l| l == "UNABLE TO CONNECT")
                {
                    // an answer: the search found its protocol and keeps it
                    self.searching = false;
                    // the protocol found valid: with the memory function on it becomes the default (ICA-238). A try
                    // is found valid only on the protocol the simulated vehicle is on (the simulation answers on any,
                    // which a real vehicle would not: a Honda tried on 6 stores nothing)
                    if std::mem::take(&mut self.unproven) && self.memory {
                        match &self.tried {
                            Some(p) if on_protocol(p, self.protocol_digit()) => {
                                self.stored = p.clone()
                            }
                            Some(_) => {}
                            None => self.stored = format!("A{}", self.protocol_digit()),
                        }
                    }
                }
                lines
            }
            _ => vec!["?".into()],
        };
        self.say(&reply);
    }
}

impl Port for SimCar {
    fn send(&mut self, data: &[u8]) -> io::Result<()> {
        if self.dies_in == Some(0) {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "the simulated adapter's link is gone",
            ));
        }
        if let Some(n) = self.dies_in.as_mut() {
            *n -= 1;
        }
        let watching = self.monitoring.is_some();
        if let Some(line) = self.serial.as_mut() {
            if !data.is_empty() && watching {
                // what the adapter had waiting goes out before it stops
                self.output.append(&mut line.buffer);
            }
            if let Some((from, to, phase)) = line.switch {
                if !data.is_empty() {
                    // only a carriage return at the new speed, in the adapter's wait, keeps it
                    let confirmed = matches!(phase, Switching::Waiting(_))
                        && close(line.host, to)
                        && data[0] == b'\r';
                    line.switch = None;
                    if confirmed {
                        self.say(&["OK".to_string()]);
                    } else {
                        line.adapter = from;
                        self.output.push_back(b'>');
                    }
                }
                return Ok(());
            }
            if !close(line.host, line.adapter) {
                // garbage at the adapter's speed: it ends a watch, and is no command
                if watching {
                    self.monitoring = None;
                    self.output.extend(b"STOPPED\r\r>");
                }
                return Ok(());
            }
        }
        if self.monitoring.is_some() && !data.is_empty() {
            // any character ends monitor mode
            self.monitoring = None;
            self.output.extend(b"STOPPED\r\r>");
            return Ok(());
        }
        for &b in data {
            if b == b'\r' {
                let cmd = String::from_utf8_lossy(&std::mem::take(&mut self.input)).to_string();
                self.handle(&cmd);
            } else if b != b'\n' {
                self.input.push(b);
            }
        }
        Ok(())
    }

    fn recv(&mut self, buf: &mut [u8], _timeout: Duration) -> io::Result<usize> {
        if self.dies_in == Some(0) && self.output.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "the simulated adapter's link is gone",
            ));
        }
        if let Some(t) = self.monitoring {
            if self.output.len() < 4096 || self.serial.is_some() {
                std::thread::sleep(Duration::from_millis(5));
                // the vehicle's own traffic, then what other simulated adapters asked and were answered since the last tick
                let (next, shared) = if self.listener {
                    shared_since(self.bus_seen)
                } else {
                    (self.bus_seen, vec![])
                };
                self.bus_seen = next;
                for line in self.bus_tick(t).into_iter().chain(shared) {
                    let id = line
                        .split_whitespace()
                        .next()
                        .and_then(|i| u32::from_str_radix(i, 16).ok());
                    let (f, m) = match (self.stma, self.stm_filtered) {
                        (true, true) => (self.sf, self.sm),
                        (true, false) => (0, 0),
                        (false, _) => (self.cf, self.cm),
                    };
                    if m != 0 && id.is_some_and(|i| i & m != f & m) {
                        continue;
                    }
                    let line = self.monitored(&line);
                    match self.serial.as_mut() {
                        // into the transmit buffer, unless it is full: then the watch ends there
                        Some(s) if s.buffer.len() + line.len() + 1 > SIM_BUFFER => {
                            s.buffer.extend(b"BUFFER FULL\r\r>");
                            self.monitoring = None;
                            break;
                        }
                        Some(s) => {
                            s.buffer.extend(line.as_bytes());
                            s.buffer.push_back(b'\r');
                        }
                        None => {
                            self.output.extend(line.as_bytes());
                            self.output.push_back(b'\r');
                        }
                    }
                }
                if self.monitoring.is_some() {
                    self.monitoring = Some(t + 1);
                }
            }
        }
        let mut clean = true;
        if let Some(s) = self.serial.as_mut() {
            // one tick's worth of the line: a byte is ten bits (8N1)
            let n = ((s.adapter / 2000) as usize).max(1).min(s.buffer.len());
            self.output.extend(s.buffer.drain(..n));
            clean = close(s.host, s.adapter);
        }
        let n = buf.len().min(self.output.len());
        for (i, b) in self.output.drain(..n).enumerate() {
            // read at another speed than it was sent at, a byte is garbage
            buf[i] = if clean { b } else { 0xFE };
        }
        self.speed_change_on();
        Ok(n)
    }

    fn speed(&self) -> Option<u32> {
        self.serial.as_ref().map(|s| s.host)
    }

    fn set_speed(&mut self, baud: u32) -> io::Result<()> {
        match self.serial.as_mut() {
            Some(s) => {
                s.host = baud;
                Ok(())
            }
            None => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "the simulated adapter's link has no serial speed",
            )),
        }
    }

    /// The simulation reaches no vehicle, so it counts as wired, as `Target::wired` says of `sim`.
    fn wired(&self) -> bool {
        true
    }

    fn stand_in(&self) -> Option<crate::link::StandIn> {
        Some(crate::link::StandIn::Sim)
    }

    /// The `bench` variant of `sim:bench`: the engine computer alone on its bus.
    fn bench_ecu(&self) -> bool {
        self.bench.as_ref().is_some_and(|b| b.alone())
    }
}

#[cfg(test)]
mod replay_tests {
    use super::*;
    use crate::elm::Elm;
    use crate::j1979;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;

    /// A drive recording written for these tests, as `icarus record` writes one (`#` lines, `time_s`, a column a
    /// value): made-up values. The second row has no speed and a coolant temperature that is not a number; the module
    /// value and its raw answer are no OBD-II values.
    const DRIVE: &str = "\
# adapter: made up for the tests
# began: 2026-01-01 10:00:00
time_s,\"Engine speed [rpm]\",\"Vehicle speed [km/h]\",\"Coolant temperature [\u{b0}C]\",\"Made-up module value [x]\",\"700 22 1F01 answer [hex]\"
10.00,1500.00,40.00,80.00,7,621F0101
11.00,2500.00,,NaN,7,621F0102
12.00,,90.00,85.00,7,621F0103
13.50,3000.25,120.00,,7,
";

    /// The simulated vehicle on the recording, with the seconds of it gone by counted by the test.
    fn drive(text: &str) -> (Elm, Arc<AtomicU64>) {
        let tenths = Arc::new(AtomicU64::new(0));
        let clock = tenths.clone();
        let car = SimCar::new()
            .replaying(
                text,
                Arc::new(move || clock.load(Ordering::SeqCst) as f64 / 10.0),
            )
            .unwrap();
        (Elm::connect(Box::new(car)).unwrap(), tenths)
    }

    fn value(elm: &mut Elm, pid: u8) -> f64 {
        j1979::read(elm, pid)
            .unwrap()
            .into_iter()
            .find(|r| r.from == "7E8")
            .unwrap()
            .value
    }

    /// ICA-127: `sim:replay=FILE`: engine speed and vehicle speed come from the recording's rows in order, by the
    /// time gone by (counted from the recording's first row, by a clock the test counts); an empty cell or one that is
    /// not a number holds the value before it; after the last row the last values stay; the transmission gives the
    /// same speed; and a value the recording has no column for is the simulation's own.
    #[test]
    fn a_replayed_drive_answers_rpm_and_speed_in_row_order_holding_the_last_value() {
        let (mut elm, tenths) = drive(DRIVE);
        let mut rows = Vec::new();
        for at in [0, 5, 10, 15, 20, 34, 35, 9000] {
            tenths.store(at, Ordering::SeqCst);
            rows.push((
                value(&mut elm, 0x0C),
                value(&mut elm, 0x0D),
                value(&mut elm, 0x05),
            ));
        }
        assert_eq!(
            rows,
            [
                (1500.0, 40.0, 80.0),
                (1500.0, 40.0, 80.0),
                (2500.0, 40.0, 80.0),
                (2500.0, 40.0, 80.0),
                (2500.0, 90.0, 85.0),
                (2500.0, 90.0, 85.0),
                (3000.25, 120.0, 85.0),
                (3000.25, 120.0, 85.0),
            ]
        );
        let speeds: Vec<(String, f64)> = j1979::read(&mut elm, 0x0D)
            .unwrap()
            .into_iter()
            .map(|r| (r.from, r.value))
            .collect();
        assert_eq!(
            speeds,
            [("7E8".to_string(), 120.0), ("7E9".to_string(), 120.0)]
        );
        // no column for the manifold pressure: the simulation's own 31 kPa; and the VIN and the rest are the simulation's
        assert_eq!(value(&mut elm, 0x0B), 31.0);
        assert_eq!(j1979::vin(&mut elm).unwrap().as_deref(), Some(VIN));
        // several values in one request, as a recording asks them
        let many = elm.request(&[0x01, 0x0C, 0x0D, 0x05]).unwrap();
        assert_eq!(many[0].data, [0x41, 0x0C, 0x2E, 0xE1, 0x0D, 120, 0x05, 125]);
    }

    /// ICA-127: a recording whose first rows have no value for a column leaves the simulation's own value there until
    /// the recording has one; a file with no column the simulated engine answers, or with no readings, is refused in
    /// words, and so is a file that is not one (a folder, a missing file, bytes that are not text).
    #[test]
    fn a_recording_with_nothing_to_replay_is_refused_in_words() {
        let late = "time_s,\"Vehicle speed [km/h]\"\n0,\n5,33\n";
        let (mut elm, tenths) = drive(late);
        assert_eq!(value(&mut elm, 0x0D), 0.0);
        tenths.store(50, Ordering::SeqCst);
        assert_eq!(value(&mut elm, 0x0D), 33.0);
        let refused = |text: &str| {
            SimCar::new()
                .replaying(text, Arc::new(|| 0.0))
                .err()
                .unwrap()
        };
        assert!(
            refused("time_s,\"Made-up module value [x]\"\n0,1\n").contains("none of its columns")
        );
        assert!(refused("time_s,\"Engine speed [rpm]\"\n").contains("no readings"));
        assert!(refused("").contains("empty"));
        assert!(refused(">ATZ\nELM327\n").contains("no readings"));
        let dir = crate::TestDir::new("sim-replay");
        assert!(SimCar::replaying_file(&dir)
            .err()
            .unwrap()
            .contains("not a file"));
        assert!(SimCar::replaying_file(&dir.join("missing.csv")).is_err());
        let binary = dir.join("binary.csv");
        std::fs::write(&binary, [0xFF, 0xFE, 0x00, 0x80]).unwrap();
        assert!(SimCar::replaying_file(&binary)
            .err()
            .unwrap()
            .contains("not a drive recording"));
        let good = dir.join("drive.csv");
        std::fs::write(&good, DRIVE).unwrap();
        let mut elm = Elm::connect(Box::new(SimCar::replaying_file(&good).unwrap())).unwrap();
        // the first row, whatever the wall clock says by now: the next row is ten seconds of the recording away
        assert_eq!(value(&mut elm, 0x0D), 40.0);
    }
}

/// What every link's test asks the simulated BMW (`SimCar::bmw`, ICA-305): the engine's coolant, a value longer than one
/// frame, another module, one that is not there, and OBD-II as on any vehicle.
#[cfg(test)]
pub(crate) fn reads_as_a_bmw(l: &mut dyn crate::link::Link) {
    let mut read = |a: u8, req: &[u8]| {
        crate::uds::at(l, Some(a), |l| {
            l.request_to(BMW_TESTER, 0x600 | u32::from(a), req)
        })
    };
    let coolant = read(0x12, &[0x22, 0x43, 0x00]).unwrap();
    assert_eq!(coolant[0].data, [0x62, 0x43, 0x00, 0x0D, 0xD5]);
    assert_eq!(coolant[0].from, "612");
    let long = read(0x12, &[0x22, 0x43, 0x01]).unwrap();
    assert_eq!(long[0].data.len(), 23, "whole: {long:?}");
    assert_eq!(long[0].data[22], 20);
    let other = read(0x18, &[0x22, 0xF1, 0x87]).unwrap();
    assert!(other[0].data.ends_with(b"ICARUS-BMW-EGS"), "{other:?}");
    assert!(read(0x5D, &[0x22, 0xF1, 0x87]).map_or(true, |a| a.is_empty()));
    assert_eq!(crate::j1979::vin(l).unwrap().as_deref(), Some(BMW_VIN));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::Elm;
    use crate::j1979;

    #[test]
    fn talks_like_an_adapter() {
        let mut s = SimCar::new();
        s.send(b"ATI\r").unwrap();
        let mut b = [0u8; 64];
        let n = s.recv(&mut b, Duration::ZERO).unwrap();
        assert_eq!(&b[..n], b"ATI\rELM327 v1.5\r\r>", "echo on until ATE0");
        // without headers a long message comes in the adapter's numbered-line form
        s.send(b"ATE0\r0902\r").unwrap();
        let n = s.recv(&mut [0u8; 512], Duration::ZERO).unwrap();
        assert!(n > 0);
    }

    /// ATDPN as an ELM327 answers it: "A6" while the automatic search chose the protocol, before and after the search
    /// has found it (the automatic option stays on), "6" after the protocol was tried by itself (ATTP6), and "A6" again
    /// after ATSP0 or a reset. ICA-238: the try is made with the memory function off (ATM0), so the reset goes back to
    /// the search; with it on, a try found valid is what the reset starts on.
    #[test]
    fn atdpn_keeps_the_a_after_an_automatic_search() {
        let mut s = SimCar::new();
        let dpn = |s: &mut SimCar, before: &str| {
            s.send(format!("ATE0\r{before}ATDPN\r").as_bytes()).unwrap();
            let mut b = [0u8; 512];
            let n = s.recv(&mut b, Duration::ZERO).unwrap();
            let text = String::from_utf8_lossy(&b[..n]).into_owned();
            text.split(['\r', '>'])
                .rfind(|l| !l.is_empty())
                .unwrap()
                .to_string()
        };
        assert_eq!(dpn(&mut s, ""), "A6");
        assert_eq!(dpn(&mut s, "ATSP0\r0100\r"), "A6", "the search found it");
        assert_eq!(dpn(&mut s, "ATM0\rATTP6\r"), "6");
        assert_eq!(dpn(&mut s, "0100\r"), "6");
        assert_eq!(dpn(&mut s, "ATSP0\r"), "A6");
        assert_eq!(dpn(&mut s, "ATTP6\rATZ\rATE0\r"), "A6");
        // memory on again after the reset: the try found valid is stored, and the next reset starts on it
        assert_eq!(dpn(&mut s, "ATTP6\r0100\rATZ\rATE0\r"), "6");
        assert_eq!(dpn(&mut s, "ATSP00\rATZ\rATE0\r"), "A6");
    }

    /// ICA-238: the memory function as the ELM327 data sheet gives it ("M0 and M1", "TP h", "SP h", "SP 00"). On from
    /// the start and after every reset; a protocol tried with ATTP is stored as the default only once an answer shows it
    /// valid and only with memory on; ATSP with a number stores it whatever the memory function says; ATSP0 writes
    /// nothing, ATSP00 writes the search; a search found valid with memory on is stored as "A" and its number.
    #[test]
    fn a_tried_protocol_is_stored_only_with_memory_on() {
        let mut s = SimCar::new();
        let send = |s: &mut SimCar, cmds: &str| {
            s.send(format!("ATE0\r{cmds}").as_bytes()).unwrap();
            let mut b = [0u8; 4096];
            while s.recv(&mut b, Duration::ZERO).unwrap() > 0 {}
        };
        assert!(s.memory, "on from the start");
        assert_eq!(s.stored, "0", "the automatic search, from the factory");
        // memory off: a try found valid is not stored
        send(&mut s, "ATM0\rATTP6\r0100\r");
        assert!(!s.memory);
        assert_eq!(s.stored, "0");
        // the reset turns memory back on; a try is not stored until it is found valid
        send(&mut s, "ATZ\rATTP6\r");
        assert!(s.memory);
        assert_eq!(s.stored, "0", "tried, not yet found valid");
        send(&mut s, "0100\r");
        assert_eq!(s.stored, "6", "found valid with memory on");
        // ATSP0 writes nothing; ATSP00 writes the search
        send(&mut s, "ATSP0\r");
        assert_eq!(s.stored, "6");
        send(&mut s, "ATSP00\r");
        assert_eq!(s.stored, "0");
        // ATSP with a number is written at once, memory off or not
        send(&mut s, "ATM0\rATSP7\r");
        assert_eq!(s.stored, "7");
        // memory turned on again by ATM1: the search found valid is stored with the search kept on
        send(&mut s, "ATSP00\rATM1\rATSP0\r0100\r");
        assert_eq!(s.stored, "A6");
        // only the first answer after a try counts: memory turned on after it stores nothing
        send(&mut s, "ATSP00\rATM0\rATTP6\r0100\rATM1\r0100\r");
        assert_eq!(s.stored, "0");
        // a try is found valid only on the vehicle's own protocol: the Honda is on 7 (29-bit CAN), so a try of 6 that
        // the simulation answers all the same stores nothing, and a try of 7 is stored
        let mut honda = SimCar::honda();
        send(&mut honda, "ATTP6\r0100\r");
        assert_eq!(honda.stored, "0", "not the vehicle's protocol");
        send(&mut honda, "ATTP7\r0100\r");
        assert_eq!(honda.stored, "7");
        // J1939's protocol A is not an empty number: tried and answered, it is not the vehicle's 6 and stores nothing
        let mut s = SimCar::new();
        send(&mut s, "ATTPA\r0100\r");
        assert_eq!(s.stored, "0", "protocol A is not 6");
    }

    /// ICA-238 review: a protocol as a command gives it is a number only after a leading "A" that is followed by one
    /// digit: "A6" is 6, "A" alone is J1939's protocol A, never "".
    #[test]
    fn a_protocol_a_is_not_an_empty_number() {
        assert!(on_protocol("6", "6") && on_protocol("A6", "6") && on_protocol("A7", "7"));
        assert!(!on_protocol("A", "6") && !on_protocol("A", ""));
        assert!(on_protocol("A", "A"));
        assert!(!on_protocol("7", "6") && !on_protocol("AA6", "6"));
    }

    /// ICA-80: a second simulated adapter listening on the same bus sees another adapter's requests and their answers, and
    /// is itself sent no request (Elm::listen sets it up without the protocol search; the watch is silent).
    #[test]
    fn a_listener_sees_another_adapters_requests_and_is_sent_none() {
        use std::sync::{Arc, Mutex};
        // what the listening adapter is sent, recorded
        struct Rec(SimCar, Arc<Mutex<Vec<u8>>>);
        impl Port for Rec {
            fn send(&mut self, d: &[u8]) -> io::Result<()> {
                self.1.lock().unwrap().extend_from_slice(d);
                self.0.send(d)
            }
            fn recv(&mut self, b: &mut [u8], t: Duration) -> io::Result<usize> {
                self.0.recv(b, t)
            }
        }
        let sent = Arc::new(Mutex::new(Vec::new()));
        let mut talker = Elm::connect(Box::new(SimCar::new())).unwrap();
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let (s2, sent2, until) = (
            seen.clone(),
            sent.clone(),
            std::time::Instant::now() + Duration::from_secs(10),
        );
        let watch = std::thread::spawn(move || {
            // opened in the thread that watches (an adapter's link stays with its thread, as in the window's worker)
            let mut listener = Elm::listen(Box::new(Rec(SimCar::listening(), sent2)), 6).unwrap();
            listener
                .monitor(|line| {
                    let mut s = s2.lock().unwrap();
                    s.push(line.to_string());
                    !s.iter().any(|l| l.contains("41 0C")) && std::time::Instant::now() < until
                })
                .unwrap();
        });
        // the talker asks for engine speed until the listener has seen the answer
        while !seen.lock().unwrap().iter().any(|l| l.contains("41 0C"))
            && std::time::Instant::now() < until
        {
            j1979::read(&mut talker, 0x0C).unwrap();
            std::thread::sleep(Duration::from_millis(20));
        }
        watch.join().unwrap();
        let seen = seen.lock().unwrap();
        assert!(
            seen.iter()
                .any(|l| l.starts_with("7DF") && l.contains("01 0C")),
            "the request: {seen:?}"
        );
        assert!(
            seen.iter()
                .any(|l| l.starts_with("7E8") && l.contains("41 0C")),
            "its answer: {seen:?}"
        );
        let sent = String::from_utf8_lossy(&sent.lock().unwrap()).to_string();
        for cmd in sent.split('\r').map(str::trim).filter(|c| !c.is_empty()) {
            assert!(
                cmd.starts_with("AT") || cmd.starts_with("ST"),
                "the listener was sent {cmd:?}: {sent:?}"
            );
        }
        assert!(
            sent.contains("ATTP6") && sent.contains("ATCSM1"),
            "the protocol set, and silent: {sent:?}"
        );
    }

    /// ICA-153, ICA-152: each simulated UDS module refuses in ISO 14229-1's order (an unknown service 11, a short message
    /// 13, an unknown sub-function 12, a wrong length 13, a write outside its session 7F, a reset with the engine running
    /// 22), answers nothing to a request with the suppress-positive bit, and answers 10 with the session's timing.
    #[test]
    fn the_simulated_modules_refuse_in_iso_order() {
        let layouts: [(SimCar, &[u32]); 4] = [
            (
                SimCar::new(),
                &[0x7E0, 0x7E1, 0x700, 0x701, 0x780, 0x7C0, 0x7_5040, 0x7_502A],
            ),
            (
                SimCar::honda(),
                &[
                    0x18DA_10F1,
                    0x18DA_18F1,
                    0x18DA_28F1,
                    0x18DA_30F1,
                    0x18DA_60F1,
                ],
            ),
            (SimCar::gm(), &[0x7E0, 0x7E2, 0x241, 0x243]),
            (SimCar::ford(false), &[0x7E0, 0x760]),
        ];
        let no: &[u8] = &[];
        let table: &[(&[u8], &[u8])] = &[
            (&[0x10], &[0x7F, 0x10, 0x13]),
            (&[0x10, 0x05], &[0x7F, 0x10, 0x12]),
            (&[0x10, 0x02], &[0x7F, 0x10, 0x12]),
            (&[0x10, 0x03, 0x00], &[0x7F, 0x10, 0x13]),
            (&[0x85, 0x02], &[0x7F, 0x85, 0x11]),
            (&[0x27, 0x01], &[0x7F, 0x27, 0x11]),
            (&[0x3E, 0x80], no),
            (&[0x3E, 0x00], &[0x7E, 0x00]),
            (&[0x3E, 0x01], &[0x7F, 0x3E, 0x12]),
            (&[0x3E, 0x00, 0x00], &[0x7F, 0x3E, 0x13]),
            (&[0x11], &[0x7F, 0x11, 0x13]),
            (&[0x11, 0x01], &[0x7F, 0x11, 0x22]),
            (&[0x11, 0x81], &[0x7F, 0x11, 0x22]),
            (&[0x19, 0x02], &[0x7F, 0x19, 0x13]),
            (&[0x19, 0x06], &[0x7F, 0x19, 0x12]),
            (&[0x22, 0xF1], &[0x7F, 0x22, 0x13]),
            (&[0x22, 0xF1, 0x87, 0x00], &[0x7F, 0x22, 0x13]),
            (&[0x14, 0xFF, 0xFF], &[0x7F, 0x14, 0x13]),
            (&[0x31, 0x01], &[0x7F, 0x31, 0x13]),
            (&[0x31, 0x04, 0xFF, 0x00], &[0x7F, 0x31, 0x12]),
            (&[0x10, 0x03], &[0x50, 0x03, 0x00, 0x32, 0x01, 0xF4]),
            (&[0x10, 0x81], no),
            (&[0x10, 0x01], &[0x50, 0x01, 0x00, 0x32, 0x01, 0xF4]),
        ];
        for (mut car, modules) in layouts {
            for &tx in modules {
                for (req, want) in table {
                    let got = car.module(tx, req);
                    assert_eq!(
                        got.as_deref().unwrap_or_default(),
                        *want,
                        "{tx:X} asked {req:02X?}"
                    );
                    if want.is_empty() {
                        assert!(
                            got.is_none(),
                            "{tx:X} {req:02X?}: silence, not an empty answer"
                        );
                    }
                }
                // a suppressed request is still carried out: 10 83 puts the module in the extended session
                assert_eq!(car.module(tx, &[0x10, 0x83]), None);
                assert!(car.extended.contains(&tx), "{tx:X}");
                car.module(tx, &[0x10, 0x01]);
            }
        }
        // a service one module has and another not: 2E at the cluster only, and only in the extended session (7F before
        // its identifier or its length is looked at), 2F at the engine only
        let mut car = SimCar::new();
        assert_eq!(
            car.module(0x7C0, &[0x2E, 0x99, 0x99, 0x00]),
            Some(vec![0x7F, 0x2E, 0x7F])
        );
        assert_eq!(
            car.module(0x7C0, &[0x2E, 0xA0]),
            Some(vec![0x7F, 0x2E, 0x7F])
        );
        car.module(0x7C0, &[0x10, 0x03]);
        assert_eq!(
            car.module(0x7C0, &[0x2E, 0xA0]),
            Some(vec![0x7F, 0x2E, 0x13])
        );
        assert_eq!(
            car.module(0x7C0, &[0x2E, 0x99, 0x99, 0x00]),
            Some(vec![0x7F, 0x2E, 0x31])
        );
        assert_eq!(
            car.module(0x780, &[0x2E, 0xA0, 0x01, 0x00]),
            Some(vec![0x7F, 0x2E, 0x11])
        );
        assert_eq!(
            car.module(0x7C0, &[0x2F, 0xF0, 0x01, 0x03]),
            Some(vec![0x7F, 0x2F, 0x11])
        );
        // a reset with the engine off: back in the default session
        let mut car = SimCar::engine_off();
        car.module(0x7C0, &[0x10, 0x03]);
        assert_eq!(car.module(0x7C0, &[0x11, 0x01]), Some(vec![0x51, 0x01]));
        assert!(!car.extended.contains(&0x7C0));
        assert_eq!(car.module(0x7C0, &[0x11, 0x83]), None, "suppressed");
    }

    /// ICA-176: the simulated UDS modules answer `19 03` (the snapshot records they keep) and `19 04` (a code's records),
    /// refusing in ISO 14229-1's order; the body module behind the gateway keeps none and has neither sub-function.
    #[test]
    fn the_simulated_modules_keep_snapshot_records() {
        let mut car = SimCar::new();
        // the engine at 7E0: P0171, one record
        assert_eq!(
            car.module(0x7E0, &[0x19, 0x03]),
            Some(vec![0x59, 0x03, 0x01, 0x71, 0x00, 0x01])
        );
        let all = car
            .module(0x7E0, &[0x19, 0x04, 0x01, 0x71, 0x00, 0xFF])
            .unwrap();
        assert_eq!(all[..6], [0x59, 0x04, 0x01, 0x71, 0x00, 0x09]);
        assert_eq!(
            all[6..],
            [0x01, 0x02, 0x1F, 0x40, 0x21, 0x98, 0x1F, 0x41, 0x82]
        );
        assert_eq!(
            car.module(0x7E0, &[0x19, 0x04, 0x01, 0x71, 0x00, 0x01]),
            Some(all)
        );
        // the length wrong for the sub-function (13), then what is asked out of range (31): a code it does not have, a
        // record it does not keep
        for (req, code) in [
            (&[0x19, 0x03, 0x00][..], 0x13),
            (&[0x19, 0x04, 0x01, 0x71, 0x00][..], 0x13),
            (&[0x19, 0x04, 0x01, 0x71, 0x00, 0xFF, 0x00][..], 0x13),
            (&[0x19, 0x04, 0x04, 0x20, 0x00, 0xFF][..], 0x31),
            (&[0x19, 0x04, 0x01, 0x71, 0x00, 0x02][..], 0x31),
        ] {
            assert_eq!(
                car.module(0x7E0, req),
                Some(vec![0x7F, 0x19, code]),
                "{req:02X?}"
            );
        }
        // a module with no failed code lists no record (the engine's UDS side lists only codes it can set), and gives
        // none for one of those
        assert_eq!(car.module(0x700, &[0x19, 0x03]), Some(vec![0x59, 0x03]));
        assert_eq!(
            car.module(0x700, &[0x19, 0x04, 0x01, 0x00, 0x00, 0xFF]),
            Some(vec![0x7F, 0x19, 0x31])
        );
        // with a failed code it keeps two records, each asked for alone or both with FF
        let mut car = SimCar::new().with_codes(0x700, &[0x03, 0x01, 0x00, 0x24]);
        assert_eq!(
            car.module(0x700, &[0x19, 0x03]),
            Some(vec![
                0x59, 0x03, 0x03, 0x01, 0x00, 0x01, 0x03, 0x01, 0x00, 0x02
            ])
        );
        let ask = |car: &mut SimCar, record: u8| {
            car.module(0x700, &[0x19, 0x04, 0x03, 0x01, 0x00, record])
                .unwrap()[6..]
                .to_vec()
        };
        let (first, second) = (ask(&mut car, 0x01), ask(&mut car, 0x02));
        assert_eq!(
            first.len(),
            2 + 2 + 20,
            "its number and count, then 1F01 and its 20 bytes"
        );
        assert_eq!(first[..6], [0x01, 0x01, 0x1F, 0x01, 125, 60]);
        assert_eq!(second[..6], [0x02, 0x03, 0x1F, 0x01, 130, 64]);
        assert_eq!(
            second[24..],
            [0x1F, 0x30, 0x12, 0x34, 0x56, 0x1F, 0x06, 0x01, 0x10, 0xCC, 0x5A]
        );
        assert_eq!(ask(&mut car, 0xFF), [first, second].concat());
        // the body module behind the gateway reads its codes but has no snapshot sub-function: 12, before the length
        assert_eq!(
            car.module(NO_SNAPSHOTS, &[0x19, 0x02, 0xFF]).unwrap()[..2],
            [0x59, 0x02]
        );
        for req in [
            &[0x19, 0x03][..],
            &[0x19, 0x03, 0x00][..],
            &[0x19, 0x04, 0x92, 0x34, 0x00, 0xFF][..],
        ] {
            assert_eq!(
                car.module(NO_SNAPSHOTS, req),
                Some(vec![0x7F, 0x19, 0x12]),
                "{req:02X?}"
            );
        }
        // a KWP2000 module does not know the service
        assert_eq!(
            car.module(0x7B0, &[0x19, 0x03]),
            Some(vec![0x7F, 0x19, 0x11])
        );
    }

    /// ICA-153: `19 02` is answered with the module's own availability mask, not the mask asked with, and lists the codes
    /// whose status (in the bits it supports) shares a bit with the mask; a pending-only code (04) is found by 04 alone.
    #[test]
    fn a_code_read_is_masked_as_iso_has_it() {
        let codes = [
            0x01, 0x71, 0x00, 0x09, // P0171 failed, confirmed
            0x04, 0x20, 0x00, 0x04, // P0420 pending only
            0x01, 0x00, 0x00, 0x50, // P0100 not tested
            0x03, 0x01, 0x00,
            0x81, // P0301 failed, and the warning light bit this module does not support
        ];
        let mut car = SimCar::new()
            .with_codes(0x700, &codes)
            .with_availability(0x700, 0x7F);
        let ask = |car: &mut SimCar, mask: u8| car.module(0x700, &[0x19, 0x02, mask]).unwrap();
        assert_eq!(
            ask(&mut car, 0xFF),
            [
                &[0x59, 0x02, 0x7F][..],
                &codes[..12],
                &[0x03, 0x01, 0x00, 0x01]
            ]
            .concat()
        );
        assert_eq!(
            ask(&mut car, 0x08),
            [&[0x59, 0x02, 0x7F][..], &codes[..4]].concat()
        );
        assert_eq!(
            ask(&mut car, 0x04),
            [&[0x59, 0x02, 0x7F][..], &codes[4..8]].concat()
        );
        assert_eq!(ask(&mut car, 0x80), vec![0x59, 0x02, 0x7F]);
        // every other module supports all eight bits, whatever mask it is asked with
        let mut car = SimCar::new();
        assert_eq!(
            car.module(0x7E0, &[0x19, 0x02, 0x2F]),
            Some(vec![0x59, 0x02, 0xFF, 0x01, 0x71, 0x00, 0x09])
        );
        // the client reads the pending-only code as pending
        let mut elm = Elm::connect(Box::new(
            SimCar::new()
                .with_codes(0x700, &codes)
                .with_availability(0x700, 0x7F),
        ))
        .unwrap();
        let read = crate::uds::module_dtcs(&mut elm, 0x700, 0x708)
            .unwrap()
            .unwrap();
        let shown: Vec<(&str, u8)> = read
            .codes
            .iter()
            .map(|c| (c.code.as_str(), c.status))
            .collect();
        assert_eq!(shown, [("P0171", 0x09), ("P0420", 0x04), ("P0301", 0x01)]);
        assert_eq!(read.not_failed, 1);
    }

    /// ICA-125: the simulated vehicle answers the discovery reads. `09 00` lists exactly the info types each module
    /// answers; `19 0A` gives the status bits a module supports and every code it can set, cleared or not; the engine
    /// at 7E0 keeps Toyota-style maps of its local identifiers, each listed by the one before, and identifiers no map
    /// lists; the cluster keeps its VIN in a maker's identifier and one identification value behind security access.
    /// All of it made up.
    #[test]
    fn the_simulated_vehicle_answers_the_discovery_reads() {
        let mut car = SimCar::engine_off();
        assert_eq!(
            car.broadcast(&[0x09, 0x00]),
            [
                ("7E8", vec![0x49, 0x00, 0x55, 0x40, 0x00, 0x00]),
                ("7E9", vec![0x49, 0x00, 0x10, 0x40, 0x00, 0x00])
            ]
        );
        for info in 0x01..=0x20u8 {
            let from: Vec<&str> = car.broadcast(&[0x09, info]).iter().map(|a| a.0).collect();
            assert_eq!(
                (from.contains(&"7E8"), from.contains(&"7E9")),
                (ENGINE_INFO.contains(&info), TCM_INFO.contains(&info)),
                "info type {info:02X}"
            );
        }
        // 19 0A: the engine's own code and the two every module can set; the same after a clear, not tested
        let can_set = |status: u8| {
            vec![
                0x59, 0x0A, 0xFF, 0x01, 0x71, 0x00, status, 0xC1, 0x00, 0x00, 0x50, 0xC1, 0x21,
                0x00, 0x50,
            ]
        };
        assert_eq!(car.module(0x7E0, &[0x19, 0x0A]), Some(can_set(0x09)));
        assert_eq!(
            car.module(0x7E0, &[0x14, 0xFF, 0xFF, 0xFF]),
            Some(vec![0x54])
        );
        assert_eq!(
            car.module(0x7E0, &[0x19, 0x02, 0xFF]),
            Some(vec![0x59, 0x02, 0xFF])
        );
        assert_eq!(car.module(0x7E0, &[0x19, 0x0A]), Some(can_set(0x50)));
        // refused in ISO's order: a parameter it does not take (13); a module without the sub-function (12, before
        // the length); a KWP2000 module without the service (11)
        for (tx, req, code) in [
            (0x7E0, &[0x19, 0x0A, 0xFF][..], 0x13),
            (NO_SNAPSHOTS, &[0x19, 0x0A], 0x12),
            (NO_SNAPSHOTS, &[0x19, 0x0A, 0xFF], 0x12),
            (0x7B0, &[0x19, 0x0A], 0x11),
        ] {
            assert_eq!(
                car.module(tx, req),
                Some(vec![0x7F, 0x19, code]),
                "{tx:X} {req:02X?}"
            );
        }
        // a module that supports no status bits says so, and gives no status
        let mut plain = SimCar::new().with_no_status_bits(0x7E0);
        assert_eq!(
            plain.module(0x7E0, &[0x19, 0x0A]).unwrap()[..7],
            [0x59, 0x0A, 0x00, 0x01, 0x71, 0x00, 0x00]
        );
        // the engine's maps: a chain from 00 to C0, each listing the next
        for (base, map) in [
            (0x00, [0x28, 0x00, 0x00, 0x01]),
            (0x20, [0x08, 0x00, 0x00, 0x01]),
            (0x40, [0x00, 0x00, 0x00, 0x01]),
            (0x60, [0x00, 0x00, 0x00, 0x01]),
            (0x80, [0x00, 0x00, 0x00, 0x01]),
            (0xA0, [0x02, 0x00, 0x00, 0x01]),
            (0xC0, [0x40, 0x00, 0x00, 0x00]),
        ] {
            assert_eq!(
                car.module(0x7E0, &[0x21, base]),
                Some([&[0x61, base][..], &map].concat()),
                "the map at {base:02X}"
            );
        }
        for (id, want) in [
            (0xE0, vec![0x7F, 0x21, 0x31]),
            (0x03, vec![0x61, 0x03, 0x12, 0x34]),
            (0x04, vec![0x61, 0x04, 0x0A, 0x0B, 0x0C]),
            (0x26, vec![0x7F, 0x21, 0x33]),
            (0xA7, vec![0x61, 0xA7, 60, 0x80]),
            (0xC2, vec![0x61, 0xC2, 0x7F]),
            (0x06, vec![0x7F, 0x21, 0x31]),
        ] {
            assert_eq!(car.module(0x7E0, &[0x21, id]), Some(want), "21 {id:02X}");
        }
        assert_eq!(
            car.module(0x7C0, &[0x21, 0x00]),
            Some(vec![0x7F, 0x21, 0x11]),
            "the cluster has no service 21"
        );
        // the cluster's identification block
        assert_eq!(
            car.module(0x7C0, &[0x22, 0xF1, 0x95]),
            Some(vec![0x62, 0xF1, 0x95, 0x02, 0x07])
        );
        assert_eq!(
            car.module(0x7C0, &[0x22, 0xF1, 0xA0]),
            Some([&[0x62, 0xF1, 0xA0][..], VIN.as_bytes()].concat())
        );
        assert_eq!(
            car.module(0x7C0, &[0x22, 0xF1, 0xA2]),
            Some(vec![0x7F, 0x22, 0x33])
        );
        assert_eq!(
            car.module(0x7E0, &[0x22, 0xF1, 0x95]),
            Some(vec![0x7F, 0x22, 0x31])
        );
    }

    #[test]
    fn a_whole_session_reads_the_simulated_car() {
        let mut elm = Elm::connect(Box::new(SimCar::new())).unwrap();
        assert_eq!(j1979::vin(&mut elm).unwrap().as_deref(), Some(VIN));
        let sup = j1979::supported(&mut elm).unwrap();
        assert_eq!(sup.len(), 2, "engine and transmission");
        assert!(
            sup[0].2.contains(&0x0C) && sup[0].2.contains(&0x49),
            "{:?}",
            sup[0].2
        );
        assert_eq!(sup[1].2, vec![0x0D]);
        let codes = j1979::dtcs(&mut elm, j1979::DtcKind::Stored).unwrap();
        assert_eq!(codes[0].2, vec!["P0171".to_string()]);
        assert!(codes[1].2.is_empty());
        let cal = j1979::calibration_ids(&mut elm).unwrap();
        assert_eq!(cal[0].2, vec!["ICARUS-SIM-CAL01".to_string()]);
        assert_eq!(
            j1979::ecu_names(&mut elm).unwrap()[0].2,
            vec!["ECM-EngineControl".to_string()]
        );
        assert_eq!(
            j1979::cvns(&mut elm).unwrap()[0].1,
            vec!["1CA50F3E".to_string()]
        );
        let rpm = j1979::read(&mut elm, 0x0C).unwrap();
        assert!((700.0..900.0).contains(&rpm[0].value));
        let ff = j1979::freeze_frame(&mut elm).unwrap();
        assert_eq!(ff.len(), 1);
        assert_eq!(ff[0].code.as_deref(), Some("P0171"));
        assert!(
            ff[0].values.contains(&(0x0D, 72.0)) && ff[0].values.contains(&(0x0C, 2150.0)),
            "{:?}",
            ff[0].values
        );
        let ltft = j1979::read(&mut elm, 0x07).unwrap();
        assert!((ltft[0].value - 11.71875).abs() < 1e-9);
    }
}

/// The simulated vehicle's module data (made-up identifiers, `crates/icarus-obd/data/sim`): applied only to the simulated
/// vehicle, like `tests()` and `settings()`. (file name, text) for each file of the set.
pub fn data() -> &'static [(&'static str, &'static str)] {
    &[
        ("set.toml", include_str!("../data/sim/set.toml")),
        ("700.toml", include_str!("../data/sim/700.toml")),
        ("701.toml", include_str!("../data/sim/701.toml")),
        ("7E0.toml", include_str!("../data/sim/7E0.toml")),
    ]
}

/// The simulated vehicle's settings. Like its tests, their identifiers (A001 and A002 on the cluster, 20 on the ABS module)
/// exist only in this simulation. A002 holds three settings in one byte (ICA-102): the auto door lock in bit 0, the interior
/// light's fade time in bits 2-3, and a number, the dome lamp delay in 5 s steps, in bits 4-7, each with its mask. A003
/// (the speed warning, 2 bytes in km/h) and A004 (the cabin temperature at start, half degrees C) are numeric (ICA-186).
pub fn settings() -> Vec<crate::settings::SettingDef> {
    use crate::actuator::{Condition::*, Protocol};
    let s = |name: &str, module: u16, protocol: Protocol, id: u16, extended: bool| {
        crate::settings::SettingDef {
            name: name.into(),
            module,
            rx: None,
            ext: None,
            protocol,
            id,
            values: [
                ("off".to_string(), vec![0x00]),
                ("on".to_string(), vec![0x01]),
            ]
            .into_iter()
            .collect(),
            number: None,
            mask: None,
            extended,
            conditions: vec![EngineOff, Stationary],
            note: String::new(),
            checked: true,
            source: String::new(),
        }
    };
    let packed = |name: &str, mask: u8, values: &[(&str, u8)]| crate::settings::SettingDef {
        values: values
            .iter()
            .map(|(n, v)| (n.to_string(), vec![*v]))
            .collect(),
        mask: Some(vec![mask]),
        ..s(name, 0x7C0, Protocol::Uds, 0xA002, true)
    };
    // numeric settings (ICA-186): (bytes, min, max, scale, unit), with a mask where the number shares its identifier
    let number = |name: &str,
                  id: u16,
                  mask: Option<u8>,
                  (bytes, min, max, scale, unit): (usize, f64, f64, f64, &str)| {
        crate::settings::SettingDef {
            values: Default::default(),
            number: Some(crate::settings::NumberDef {
                bytes,
                min,
                max,
                scale,
                unit: unit.into(),
            }),
            mask: mask.map(|m| vec![m]),
            ..s(name, 0x7C0, Protocol::Uds, id, true)
        }
    };
    vec![
        s(
            "Cluster: seat belt chime",
            0x7C0,
            Protocol::Uds,
            0xA001,
            true,
        ),
        s(
            "ABS: buzzer when the system is switched off",
            0x7B0,
            Protocol::Kwp,
            0x20,
            false,
        ),
        packed(
            "Cluster: auto door lock",
            0x01,
            &[("off", 0x00), ("on", 0x01)],
        ),
        packed(
            "Cluster: interior light fade",
            0x0C,
            &[("off", 0x00), ("short", 0x04), ("long", 0x08)],
        ),
        number(
            "Cluster: speed warning",
            0xA003,
            None,
            (2, 30.0, 180.0, 1.0, "km/h"),
        ),
        number(
            "Cluster: cabin temperature at start",
            0xA004,
            None,
            (1, 16.0, 32.0, 0.5, "°C"),
        ),
        number(
            "Cluster: dome lamp delay",
            0xA002,
            Some(0xF0),
            (1, 0.0, 60.0, 5.0, "s"),
        ),
    ]
}

/// The simulated vehicle's actuator tests. Their identifiers (F001-F004 on the engine computer, 10 on the ABS module) exist only
/// in this simulation: they are never in a real vehicle's profile.
/// The simulated vehicle's service routines (made-up routine IDs): a throttle relearn in the engine, an oil life reset in
/// the cluster.
pub fn services() -> Vec<crate::service::ServiceDef> {
    use crate::actuator::Condition::*;
    use crate::service::ServiceDef;
    vec![
        ServiceDef {
            name: "Throttle relearn (simulated)".into(),
            module: 0x7E0,
            rx: None,
            ext: None,
            routine: 0xFF00,
            params: vec![],
            extended: true,
            results: true,
            conditions: vec![EngineOff, Stationary],
            max_seconds: 30,
            wired: false,
            warning: "Ignition on, engine off, pedal untouched until it finishes.".into(),
            checked: true,
            source: String::new(),
        },
        ServiceDef {
            name: "Oil life reset (simulated)".into(),
            module: 0x7C0,
            rx: None,
            ext: None,
            routine: 0x0203,
            params: vec![],
            extended: false,
            results: false,
            conditions: vec![Stationary],
            max_seconds: 10,
            wired: false,
            warning: String::new(),
            checked: true,
            source: String::new(),
        },
    ]
}

pub fn tests() -> Vec<crate::actuator::TestDef> {
    use crate::actuator::{Condition::*, Control, Protocol, TestDef};
    let t = |name: &str,
             module: u16,
             protocol: Protocol,
             id: u16,
             control: Control,
             conditions: Vec<crate::actuator::Condition>,
             max_seconds: u32,
             warning: &str| TestDef {
        name: name.into(),
        module,
        rx: None,
        ext: None,
        protocol,
        id,
        control,
        on: vec![0x01],
        scale: 2.55,
        conditions,
        max_seconds,
        warning: warning.into(),
        watch: if id == 0xF002 { Some(0x11) } else { None },
        checked: true,
        source: String::new(),
    };
    vec![
        t(
            "Cooling fan: run",
            0x7E0,
            Protocol::Uds,
            0xF001,
            Control::Onoff,
            vec![Stationary],
            15,
            "Keep hands, hair and clothes away from the fan.",
        ),
        t(
            "Throttle body: open to a set position",
            0x7E0,
            Protocol::Uds,
            0xF002,
            Control::Percent,
            vec![EngineOff, Stationary],
            10,
            "Keep fingers and tools out of the throttle body: the plate moves with force.",
        ),
        t(
            "Fuel pump: run",
            0x7E0,
            Protocol::Uds,
            0xF003,
            Control::Onoff,
            vec![EngineOff, Stationary],
            5,
            "Only with the fuel system closed: no open lines, fuel is under pressure.",
        ),
        t(
            "EVAP vent valve: close",
            0x7E0,
            Protocol::Uds,
            0xF004,
            Control::Onoff,
            vec![EngineOff],
            20,
            "",
        ),
        t(
            "ABS pump motor: run",
            0x7B0,
            Protocol::Kwp,
            0x10,
            Control::Onoff,
            vec![EngineOff, Stationary],
            3,
            "The ABS pump is loud, and the brake pedal may move.",
        ),
    ]
}

/// The simulated car behind a port that writes down everything sent to the adapter (one entry per send), for tests that
/// check what Icarus puts on the wire.
#[cfg(test)]
pub(crate) mod recording {
    use super::SimCar;
    use crate::port::Port;
    use std::io;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    pub(crate) struct Recorder {
        car: SimCar,
        sent: Arc<Mutex<Vec<String>>>,
        /// A command this adapter does not know (it answers "?"), as an older or cloned adapter would.
        pub unknown: Option<&'static str>,
        /// `unknown` is refused only once, then passed on like any other command.
        pub once: bool,
        /// `unknown` is answered "BUS BUSY", a passing error, instead of "?".
        pub busy: bool,
        /// A command whose sending fails (the link to the adapter lost), with nothing reaching the adapter.
        pub broken: Option<&'static str>,
        /// The port is not a cable (a serial line to a Bluetooth adapter, `/dev/rfcomm0`), though it has a speed.
        pub unwired: bool,
        pending: Vec<u8>,
    }

    impl Recorder {
        /// The port and the log of what was sent. The entry "ACKED" marks the adapter watching the bus with silent
        /// monitoring off, when it would have acknowledged frames.
        pub(crate) fn new(car: SimCar) -> (Recorder, Arc<Mutex<Vec<String>>>) {
            let sent = Arc::new(Mutex::new(Vec::new()));
            let r = Recorder {
                car,
                sent: sent.clone(),
                unknown: None,
                once: false,
                busy: false,
                broken: None,
                unwired: false,
                pending: Vec::new(),
            };
            (r, sent)
        }
    }

    impl Port for Recorder {
        fn send(&mut self, data: &[u8]) -> io::Result<()> {
            let text = String::from_utf8_lossy(data).to_string();
            self.sent.lock().unwrap().push(text.clone());
            if self.broken.is_some_and(|c| text == format!("{c}\r")) {
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "the adapter went away",
                ));
            }
            if self.unknown.is_some_and(|c| text == format!("{c}\r")) {
                if self.once {
                    self.unknown = None;
                }
                self.pending.extend(if self.busy {
                    &b"BUS BUSY\r\r>"[..]
                } else {
                    &b"?\r\r>"[..]
                });
                return Ok(());
            }
            let adapter = self.car.serial.as_ref().map(|s| s.adapter);
            let r = self.car.send(data);
            if std::mem::take(&mut self.car.acked) {
                self.sent.lock().unwrap().push("ACKED".into());
            }
            let now = self.car.serial.as_ref().map(|s| s.adapter);
            if let Some(n) = now.filter(|n| Some(*n) != adapter) {
                self.sent.lock().unwrap().push(format!("ADAPTER {n}"));
            }
            r
        }

        fn recv(&mut self, buf: &mut [u8], timeout: Duration) -> io::Result<usize> {
            if self.pending.is_empty() {
                let adapter = self.car.serial.as_ref().map(|s| s.adapter);
                let r = self.car.recv(buf, timeout);
                let now = self.car.serial.as_ref().map(|s| s.adapter);
                if let Some(n) = now.filter(|n| Some(*n) != adapter) {
                    // the adapter's own side of its serial line moved
                    self.sent.lock().unwrap().push(format!("ADAPTER {n}"));
                }
                return r;
            }
            let n = buf.len().min(self.pending.len());
            buf[..n].copy_from_slice(&self.pending[..n]);
            self.pending.drain(..n);
            Ok(n)
        }

        fn speed(&self) -> Option<u32> {
            self.car.speed()
        }

        /// Written down as "SPEED n": this computer's side of the serial line moved.
        fn set_speed(&mut self, baud: u32) -> io::Result<()> {
            if self.car.speed() != Some(baud) {
                self.sent.lock().unwrap().push(format!("SPEED {baud}"));
            }
            self.car.set_speed(baud)
        }

        /// As the simulated adapter says (it is), unless `unwired`.
        fn wired(&self) -> bool {
            !self.unwired && self.car.wired()
        }

        fn bench_ecu(&self) -> bool {
            self.car.bench_ecu()
        }
    }
}

#[cfg(test)]
mod monitor_tests {
    use super::*;
    use crate::bus::{parse_line, Analyzer};
    use crate::elm::Elm;

    #[test]
    fn watching_the_simulated_bus_learns_the_other_tools_tests() {
        let mut elm = Elm::connect(Box::new(SimCar::new())).unwrap();
        let mut a = Analyzer::default();
        let start = std::time::Instant::now();
        let ended = elm
            .monitor(|line| {
                if let Some(f) = parse_line(line, elm_bus(), start.elapsed().as_secs_f64()) {
                    a.add(&f);
                }
                a.frames < 1500
            })
            .unwrap();
        assert_eq!(ended, "stopped");
        assert!(a.ids.contains_key(&(0x2C4, false)) && a.ids.contains_key(&(0x610, false)));
        assert_eq!(a.learned.len(), 2, "{:?}", a.learned);
        assert_eq!(
            a.settings.len(),
            2,
            "the cluster's and the ABS module's setting: {:?}",
            a.settings
        );
        let chime = a.settings.iter().find(|s| s.module == 0x7C0).unwrap();
        assert_eq!((chime.id, chime.extended), (0xA001, true));
        assert_eq!(
            (chime.values["was"].clone(), chime.values["set"].clone()),
            (vec![0x01], vec![0x00])
        );
        // the adapter answers normally afterwards
        assert_eq!(crate::j1979::vin(&mut elm).unwrap().as_deref(), Some(VIN));
    }

    #[test]
    fn with_auto_formatting_on_the_adapter_cuts_frames_short() {
        // what a real adapter does in monitor mode when CAN auto-formatting is left on: the engine frame 2C4 starts 03 (the
        // engine speed's high byte), so only 03 and three bytes after it show
        let mut s = SimCar::new();
        s.send(b"ATE0\rATMA\r").unwrap();
        let mut text = Vec::new();
        let mut b = [0u8; 4096];
        for _ in 0..5 {
            let n = s.recv(&mut b, Duration::ZERO).unwrap();
            text.extend_from_slice(&b[..n]);
        }
        let text = String::from_utf8_lossy(&text);
        let engine: Vec<&str> = text.split('\r').filter(|l| l.starts_with("2C4")).collect();
        assert!(!engine.is_empty());
        assert!(
            engine.iter().all(|l| l.split_whitespace().count() == 1 + 4),
            "{engine:?}"
        );
    }

    #[test]
    fn monitoring_can_keep_only_the_diagnostic_messages() {
        for stn in [false, true] {
            monitoring_keeps_only_7xx(SimCar {
                stn,
                ..SimCar::new()
            });
        }
    }

    /// The filter on an ELM327 (ATCF/ATCM, for ATMA) or an STN (STFAP, watched with STM: its STMA shows everything, and
    /// ATCF alone let the whole bus through).
    fn monitoring_keeps_only_7xx(car: SimCar) {
        let mut elm = crate::elm::Elm::connect(Box::new(car)).unwrap();
        let id = |line: &str| {
            line.split_whitespace()
                .next()
                .and_then(|i| u32::from_str_radix(i, 16).ok())
        };
        let mut ids = vec![];
        elm.monitor_ids(Some((0x700, 0x700)), |line| {
            ids.extend(id(line));
            ids.len() < 6
        })
        .unwrap();
        assert!(
            !ids.is_empty() && ids.iter().all(|i| (0x700..=0x7FF).contains(i)),
            "{ids:X?}"
        );
        // afterwards the whole bus again, and requests work
        let mut all = vec![];
        elm.monitor(|line| {
            all.extend(id(line));
            all.len() < 12
        })
        .unwrap();
        assert!(all.iter().any(|i| *i < 0x700), "{all:X?}");
        assert!(crate::link::Link::request(&mut elm, &[0x01, 0x00]).is_ok());
    }

    #[test]
    fn monitoring_shows_whole_frames_silently_and_puts_formatting_back() {
        use crate::sim::recording::Recorder;
        use std::collections::{BTreeMap, BTreeSet};
        // this adapter starts, and comes back from ATZ, not silent: watching without ATCSM1 would acknowledge frames
        let mut loud = SimCar::loud(false);
        loud.send(b"ATZ\rATMA\r").unwrap();
        assert!(loud.acked);
        let (port, sent) = Recorder::new(SimCar::loud(false));
        let mut elm = Elm::connect(Box::new(port)).unwrap();
        sent.lock().unwrap().clear();
        let mut lengths: BTreeMap<u32, BTreeSet<usize>> = BTreeMap::new();
        let mut frames = 0;
        let ended = elm
            .monitor(|line| {
                if let Some(f) = parse_line(line, elm_bus(), 0.0) {
                    lengths.entry(f.id).or_default().insert(f.data.len());
                    frames += 1;
                }
                frames < 300
            })
            .unwrap();
        assert_eq!(ended, "stopped");
        // 2C4 starts 03 and 3B7 starts 01: with auto-formatting on they came out 4 and 2 bytes long
        assert_eq!(lengths[&0x2C4], BTreeSet::from([8]), "{lengths:?}");
        assert_eq!(lengths[&0x3B7], BTreeSet::from([5]), "{lengths:?}");
        let log = sent.lock().unwrap().clone();
        let at = |c: &str| {
            log.iter()
                .position(|l| *l == format!("{c}\r"))
                .unwrap_or_else(|| panic!("{c} was not sent: {log:?}"))
        };
        assert!(
            at("ATCSM1") < at("ATMA") && at("ATCAF0") < at("ATMA"),
            "{log:?}"
        );
        assert_eq!(
            &log[at("ATMA") + 1..at("ATCAF1")],
            &["\r".to_string()],
            "while watching, only the byte that ends monitoring is sent: {log:?}"
        );
        assert!(
            !log.iter().any(|l| l == "ACKED"),
            "after ATCSM1 the adapter watched silently: {log:?}"
        );
        // requests need auto-formatting back on
        assert_eq!(crate::j1979::vin(&mut elm).unwrap().as_deref(), Some(VIN));
    }

    /// ICA-198: what a watch on `car` sends to the adapter, with `ack` asked for first (a refusal is returned too).
    fn watch_log(car: SimCar, ack: bool) -> (Result<(), String>, Vec<String>) {
        use crate::sim::recording::Recorder;
        let (port, sent) = Recorder::new(car);
        let mut elm = Elm::connect(Box::new(port)).unwrap();
        sent.lock().unwrap().clear();
        let asked = if ack {
            elm.acknowledge_on_bench().map_err(|e| e.to_string())
        } else {
            Ok(())
        };
        let mut frames = 0;
        elm.monitor(|line| {
            frames += usize::from(!line.is_empty());
            frames < 20
        })
        .unwrap();
        let log = sent.lock().unwrap().clone();
        (asked, log)
    }

    #[test]
    fn a_bench_session_may_watch_acknowledging_frames_on_the_bench_ecm() {
        let _ = crate::bench::hold("ack-bench-1");
        assert!(crate::bench::on());
        let (asked, log) = watch_log(SimCar::bench(crate::simecu::Bench::default()), true);
        asked.unwrap();
        assert!(position(&log, "ATCSM0").is_some(), "{log:?}");
        assert!(position(&log, "ATCSM1").is_none(), "{log:?}");
        // the adapter took part on the bus: the ECM's frames were acknowledged
        assert!(log.iter().any(|l| l == "ACKED"), "{log:?}");
        // and without asking, even in a bench session, a watch stays silent
        let (_, log) = watch_log(SimCar::bench(crate::simecu::Bench::default()), false);
        assert!(position(&log, "ATCSM1").is_some(), "{log:?}");
        assert!(position(&log, "ATCSM0").is_none(), "{log:?}");
        assert!(!log.iter().any(|l| l == "ACKED"), "{log:?}");
    }

    #[test]
    fn a_watch_outside_a_bench_session_stays_silent_and_refuses_to_acknowledge() {
        assert!(!crate::bench::on());
        let (asked, log) = watch_log(SimCar::bench(crate::simecu::Bench::default()), true);
        let why = asked.unwrap_err();
        assert!(why.contains("bench session"), "{why}");
        assert!(position(&log, "ATCSM1").is_some(), "{log:?}");
        assert!(position(&log, "ATCSM0").is_none(), "{log:?}");
        assert!(!log.iter().any(|l| l == "ACKED"), "{log:?}");
        // an OBDLink (STN chip) keeps STCMM0 as well
        let (_, log) = watch_log(SimCar::loud(true), false);
        assert!(position(&log, "STCMM0").is_some(), "{log:?}");
    }

    #[test]
    fn a_bench_session_never_makes_a_vehicle_path_acknowledge() {
        let _ = crate::bench::hold("ack-bench-2");
        // the simulated vehicle, the bench ECM fitted in it, and an OBDLink: none is the bench ECM alone on its bus
        for car in [
            SimCar::new(),
            SimCar::bench(crate::simecu::Bench::parse("vehicle").unwrap()),
            SimCar::loud(true),
        ] {
            let stn = car.stn;
            let (asked, log) = watch_log(car, true);
            let why = asked.unwrap_err();
            assert!(
                why.contains("never to an adapter that may be on a vehicle"),
                "{why}"
            );
            assert!(position(&log, "ATCSM0").is_none(), "{log:?}");
            assert!(position(&log, "STCMM1").is_none(), "{log:?}");
            assert!(position(&log, "ATCSM1").is_some(), "{log:?}");
            assert_eq!(position(&log, "STCMM0").is_some(), stn, "{log:?}");
        }
    }

    /// What was sent to the adapter, and the position of the first `cmd` in it.
    fn position(log: &[String], cmd: &str) -> Option<usize> {
        log.iter().position(|l| *l == format!("{cmd}\r"))
    }

    #[test]
    fn an_obdlink_watches_in_receive_only_mode() {
        use crate::sim::recording::Recorder;
        // with ATCSM1 alone, an STN chip left in STCMM1 would still acknowledge frames
        let mut loud = SimCar::loud(true);
        loud.send(b"ATZ\rATCSM1\rSTMA\r").unwrap();
        assert!(loud.acked);
        let (port, sent) = Recorder::new(SimCar::loud(true));
        let mut elm = Elm::connect(Box::new(port)).unwrap();
        assert!(elm.stn.is_some());
        sent.lock().unwrap().clear();
        let mut frames = 0;
        let ended = elm
            .monitor(|line| {
                frames += usize::from(!line.is_empty());
                frames < 100
            })
            .unwrap();
        assert_eq!(ended, "stopped");
        let log = sent.lock().unwrap().clone();
        let at = |c: &str| position(&log, c).unwrap_or_else(|| panic!("{c} was not sent: {log:?}"));
        assert!(
            at("ATCSM1") < at("STMA") && at("STCMM0") < at("STMA"),
            "{log:?}"
        );
        assert!(position(&log, "ATMA").is_none(), "{log:?}");
        assert!(!log.iter().any(|l| l == "ACKED"), "{log:?}");
        assert_eq!(crate::j1979::vin(&mut elm).unwrap().as_deref(), Some(VIN));
    }

    #[test]
    fn an_obdlink_that_refuses_receive_only_mode_does_not_watch() {
        use crate::sim::recording::Recorder;
        let (mut port, sent) = Recorder::new(SimCar::loud(true));
        port.unknown = Some("STCMM0");
        let mut elm = Elm::connect(Box::new(port)).unwrap();
        sent.lock().unwrap().clear();
        let e = elm.monitor(|_| false).unwrap_err().to_string();
        assert!(e.contains("silent") && e.contains("STCMM0"), "{e}");
        let log = sent.lock().unwrap().clone();
        assert!(
            position(&log, "STMA").is_none() && position(&log, "ATCAF0").is_none(),
            "{log:?}"
        );
        assert_eq!(crate::j1979::vin(&mut elm).unwrap().as_deref(), Some(VIN));
    }

    #[test]
    fn a_lost_link_is_not_blamed_on_silent_monitoring() {
        use crate::sim::recording::Recorder;
        let (mut port, sent) = Recorder::new(SimCar::new());
        port.broken = Some("ATCSM1");
        let mut elm = Elm::connect(Box::new(port)).unwrap();
        sent.lock().unwrap().clear();
        let e = elm.monitor(|_| false).unwrap_err();
        assert!(matches!(e, crate::elm::ObdError::Io(_)), "{e}");
        assert!(!e.to_string().contains("silent"), "{e}");
        let log = sent.lock().unwrap().clone();
        assert!(
            position(&log, "ATMA").is_none() && position(&log, "ATCAF0").is_none(),
            "{log:?}"
        );
    }

    #[test]
    fn a_refused_atcaf0_still_puts_formatting_back() {
        use crate::sim::recording::Recorder;
        let (mut port, sent) = Recorder::new(SimCar::new());
        port.unknown = Some("ATCAF0");
        let mut elm = Elm::connect(Box::new(port)).unwrap();
        sent.lock().unwrap().clear();
        let e = elm.monitor(|_| false).unwrap_err().to_string();
        assert!(e.contains("ATCAF0") && !e.contains("silent"), "{e}");
        let log = sent.lock().unwrap().clone();
        assert!(position(&log, "ATMA").is_none(), "{log:?}");
        let (caf0, caf1) = (position(&log, "ATCAF0"), position(&log, "ATCAF1"));
        assert!(caf0.is_some() && caf1 > caf0, "{log:?}");
        assert_eq!(crate::j1979::vin(&mut elm).unwrap().as_deref(), Some(VIN));
    }

    #[test]
    fn a_failed_restore_keeps_the_watch_and_is_retried_before_the_next_request() {
        use crate::sim::recording::Recorder;
        let (mut port, sent) = Recorder::new(SimCar::new());
        (port.unknown, port.once) = (Some("ATCAF1"), true);
        let mut elm = Elm::connect(Box::new(port)).unwrap();
        sent.lock().unwrap().clear();
        let mut frames = 0;
        let ended = elm
            .monitor(|line| {
                frames += usize::from(!line.is_empty());
                frames < 100
            })
            .unwrap();
        assert!(
            ended.starts_with("stopped") && ended.contains("before the next request"),
            "{ended}"
        );
        assert!(position(&sent.lock().unwrap(), "ATCAF1").is_some());
        // auto-formatting is still off in the adapter; the next request puts it back first, before any header or data
        sent.lock().unwrap().clear();
        assert!(crate::uds::present(&mut elm, 0x7B0, 0x7B8).unwrap());
        let log = sent.lock().unwrap().clone();
        assert_eq!(log.first().map(String::as_str), Some("ATCAF1\r"), "{log:?}");
        assert_eq!(
            log.iter().filter(|l| *l == "ATCAF1\r").count(),
            1,
            "{log:?}"
        );
        assert_eq!(crate::j1979::vin(&mut elm).unwrap().as_deref(), Some(VIN));
    }

    #[test]
    fn an_adapter_that_cannot_stay_silent_does_not_watch() {
        use crate::sim::recording::Recorder;
        let (mut port, sent) = Recorder::new(SimCar::new());
        port.unknown = Some("ATCSM1");
        let mut elm = Elm::connect(Box::new(port)).unwrap();
        sent.lock().unwrap().clear();
        let e = elm.monitor(|_| false).unwrap_err().to_string();
        assert!(e.contains("silent"), "{e}");
        let log = sent.lock().unwrap().clone();
        assert!(
            !log.iter().any(|l| l == "ATMA\r" || l == "ATCAF0\r"),
            "{log:?}"
        );
        assert_eq!(crate::j1979::vin(&mut elm).unwrap().as_deref(), Some(VIN));
    }

    fn elm_bus() -> crate::elm::Protocol {
        crate::elm::Protocol::Can11At500
    }

    /// ICA-6: a small DBC written for this test decodes the simulated bus: engine speed from 2C4 (Motorola), the wheel
    /// message's counter from 0B4 (Intel), and the driver's door from 610 with its value table, both ways round.
    #[test]
    fn a_dbc_decodes_the_simulated_bus() {
        let dbc = icarus_core::dbc::parse(
            "BO_ 708 Engine: 8 ECM\n SG_ EngineSpeed : 7|16@0+ (1,0) [0|8000] \"rpm\" Vector__XXX\n\
             BO_ 180 Wheels: 8 ABS\n SG_ Counter : 56|8@1+ (1,0) [0|255] \"\" Vector__XXX\n\
             BO_ 1552 Body: 4 BCM\n SG_ DriverDoor : 19|1@1+ (1,0) [0|1] \"\" Vector__XXX\n\
             VAL_ 1552 DriverDoor 0 \"closed\" 1 \"open\" ;\n",
        );
        assert!(dbc.skipped.is_empty(), "{:?}", dbc.skipped);
        let mut elm = Elm::connect(Box::new(SimCar::new())).unwrap();
        let start = std::time::Instant::now();
        let (mut rpm, mut counters, mut doors) = (
            Vec::new(),
            std::collections::BTreeSet::new(),
            std::collections::BTreeSet::new(),
        );
        let mut frames = 0;
        elm.monitor(|line| {
            if let Some(f) = parse_line(line, elm_bus(), start.elapsed().as_secs_f64()) {
                frames += 1;
                if let Some((m, values)) = dbc.decode(f.id, f.ext, &f.data) {
                    for v in values {
                        match (m.name.as_str(), v.signal.as_str()) {
                            ("Engine", "EngineSpeed") => rpm.push(v.value),
                            ("Wheels", "Counter") => {
                                counters.insert(v.raw);
                            }
                            ("Body", "DriverDoor") => {
                                doors.insert(v.label.unwrap_or_default());
                            }
                            _ => {}
                        }
                    }
                }
            }
            frames < 3000
        })
        .unwrap();
        assert!(
            !rpm.is_empty() && rpm.iter().all(|r| (750.0..=830.0).contains(r)),
            "idle around 790 rpm: {rpm:?}"
        );
        assert!(
            counters.len() > 100,
            "the counter counts: {}",
            counters.len()
        );
        assert_eq!(
            doors,
            ["closed".to_string(), "open".to_string()].into(),
            "the door switch, both ways"
        );
    }

    /// The simulated adapter spoken to by hand: `cmd`, and what came back up to its prompt (at most `limit` reads).
    fn by_hand(car: &mut SimCar, cmd: &str, limit: usize) -> String {
        car.send(format!("{cmd}\r").as_bytes()).unwrap();
        let mut text = Vec::new();
        let mut buf = [0u8; 4096];
        for _ in 0..limit {
            let n = car.recv(&mut buf, Duration::ZERO).unwrap();
            text.extend_from_slice(&buf[..n]);
            if text.contains(&b'>') {
                break;
            }
        }
        String::from_utf8_lossy(&text).into_owned()
    }

    /// ICA-213: the simulated OBDLink EX on a busy bus, watched whole at 115200 (the truck's case), stops with BUFFER FULL
    /// after a couple of hundred frames; the same adapter at 2 Mbaud keeps every frame.
    #[test]
    fn the_simulated_ex_fills_its_buffer_at_115200_and_not_at_2_mbaud() {
        let mut ex = SimCar::obdlink_ex();
        for c in ["ATE0", "ATCAF0"] {
            assert!(by_hand(&mut ex, c, 10).contains("OK"));
        }
        let seen = by_hand(&mut ex, "STMA", 2000);
        let frames = seen.split('\r').filter(|l| l.len() > 20).count();
        assert!(seen.contains("BUFFER FULL\r\r>"), "{seen}");
        assert!((50..400).contains(&frames), "{frames} frames");
        let mut fast = SimCar::obdlink_ex().on_serial(2_000_000);
        for c in ["ATE0", "ATCAF0"] {
            assert!(by_hand(&mut fast, c, 10).contains("OK"));
        }
        let seen = by_hand(&mut fast, "STMA", 300);
        assert!(!seen.contains("BUFFER FULL") && !seen.contains('>'));
        assert!(seen.split('\r').filter(|l| l.len() > 20).count() > 2500);
        fast.send(b"\r").unwrap();
    }

    /// Frames watched through `elm` until `want`, or until the adapter stops by itself; (frames, a BUFFER FULL seen, how
    /// it ended).
    fn watch_until(elm: &mut Elm, want: usize) -> (usize, bool, String) {
        let (mut frames, mut full) = (0, false);
        let how = elm
            .monitor(|line| {
                full |= line.contains("BUFFER FULL");
                if parse_line(line, elm_bus(), 0.0).is_some() {
                    frames += 1;
                }
                frames < want
            })
            .unwrap();
        (frames, full, how)
    }

    /// ICA-213: a whole-bus watch on the EX asks it for 2 Mbaud first (STBR, by its handshake) and the computer's side
    /// follows; every frame is kept; the speed goes back to 115200 on both sides when the watch ends, and the adapter
    /// answers there.
    #[test]
    fn a_whole_bus_watch_raises_the_ex_serial_speed_and_keeps_every_frame() {
        use crate::sim::recording::Recorder;
        let (port, log) = Recorder::new(SimCar::obdlink_ex());
        let mut elm = Elm::listen(Box::new(port), 6).unwrap();
        let (frames, full, how) = watch_until(&mut elm, 3000);
        assert_eq!((frames, full), (3000, false), "{how}");
        assert!(
            how.contains("watched at 2000000 baud") && how.contains("back at 115200 afterwards"),
            "{how}"
        );
        assert!(elm.measure_voltage().is_some(), "answers at 115200 again");
        let log = log.lock().unwrap().clone();
        let at = |e: &str| {
            log.iter()
                .position(|l| l == e)
                .unwrap_or_else(|| panic!("{e:?} in {log:?}"))
        };
        // the adapter moves once its OK has gone out, this computer once it has read it; then the carriage return that
        // confirms, at the new speed
        let confirmed = |from: usize| from + log[from..].iter().position(|l| l == "\r").unwrap();
        let up = at("STBR 2000000\r");
        assert!(
            up < at("ADAPTER 2000000") && up < at("SPEED 2000000"),
            "{log:?}"
        );
        assert!(at("SPEED 2000000") < confirmed(up) && confirmed(up) < at("STMA\r"));
        let down = at("STBR 115200\r");
        assert!(at("STMA\r") < down, "{log:?}");
        assert!(down < at("ADAPTER 115200") && at("SPEED 115200") < confirmed(down));
        assert!(
            !log.iter().any(|l| l == "STBR 1000000\r"),
            "the first speed took"
        );
    }

    /// ICA-213: a clone that does not know the speed command (it answers ATBRD `?`) watches as before, at its own speed;
    /// on a busy bus that ends with BUFFER FULL, as it did.
    #[test]
    fn a_clone_that_does_not_know_the_speed_command_watches_at_its_own() {
        use crate::sim::recording::Recorder;
        let (port, log) = Recorder::new(SimCar::new().on_serial(115_200));
        let mut elm = Elm::listen(Box::new(port), 6).unwrap();
        let (frames, full, how) = watch_until(&mut elm, 200);
        assert_eq!((frames, full, how.as_str()), (200, false, "stopped"));
        let log = log.lock().unwrap().clone();
        assert!(position(&log, "ATBRD 08").is_some(), "{log:?}");
        assert!(!log
            .iter()
            .any(|l| l.starts_with("SPEED") || l.starts_with("ADAPTER") || l.starts_with("STBR")));
        assert!(elm.measure_voltage().is_some());
        let mut busy =
            Elm::listen(Box::new(SimCar::new().on_serial(115_200).busy_bus()), 6).unwrap();
        let (frames, full, how) = watch_until(&mut busy, 3000);
        assert!(full && frames < 400, "{frames} {how}");
        assert!(how.contains("stopped by itself (BUFFER FULL)"), "{how}");
    }

    /// ICA-213: an ELM327 that knows ATBRD is asked for 500 kbps (divisor 08) and put back with divisor 23 (114.3 kbps,
    /// close enough to the computer's 115200).
    #[test]
    fn an_elm327_that_knows_atbrd_watches_at_500k() {
        use crate::sim::recording::Recorder;
        let (port, log) = Recorder::new(SimCar::new().on_serial(115_200).busy_bus().knowing_brd());
        let mut elm = Elm::listen(Box::new(port), 6).unwrap();
        let (frames, full, how) = watch_until(&mut elm, 1000);
        assert_eq!((frames, full), (1000, false), "{how}");
        assert!(
            how.contains("watched at 500000 baud") && how.contains("back at 115200"),
            "{how}"
        );
        let log = log.lock().unwrap().clone();
        assert!(
            position(&log, "ATBRD 08") < position(&log, "ATMA"),
            "{log:?}"
        );
        assert!(
            position(&log, "ATMA") < position(&log, "ATBRD 23"),
            "{log:?}"
        );
        assert!(elm.measure_voltage().is_some());
    }

    /// ICA-213: a serial port that is not a cable (the MX+ over Bluetooth as `/dev/rfcomm0`, which has a speed that
    /// carries nothing, and whose STN talks to its radio over its serial link) is never asked to change speed.
    #[test]
    fn a_port_that_is_not_a_cable_is_never_asked_to_change_speed() {
        use crate::sim::recording::Recorder;
        let stn = SimCar {
            stn: true,
            ..SimCar::new()
        };
        let (mut port, log) = Recorder::new(stn.on_serial(115_200));
        port.unwired = true;
        let mut elm = Elm::listen(Box::new(port), 6).unwrap();
        let (frames, full, how) = watch_until(&mut elm, 100);
        assert_eq!((frames, full, how.as_str()), (100, false, "stopped"));
        let log = log.lock().unwrap().clone();
        assert!(
            !log.iter()
                .any(|l| l.starts_with("STBR") || l.starts_with("ATBRD") || l.starts_with("SPEED")),
            "{log:?}"
        );
    }

    /// ICA-213: an adapter that answers the speed change OK and never finishes the handshake is found again at its old
    /// speed after each try, and the watch goes on there.
    #[test]
    fn an_adapter_that_does_not_finish_the_handshake_is_watched_at_its_old_speed() {
        use crate::sim::recording::Recorder;
        let stn = SimCar {
            stn: true,
            ..SimCar::new()
        };
        let (port, log) = Recorder::new(stn.on_serial(115_200).lying_about_speed());
        let mut elm = Elm::listen(Box::new(port), 6).unwrap();
        let (frames, full, how) = watch_until(&mut elm, 100);
        assert_eq!((frames, full, how.as_str()), (100, false, "stopped"));
        let log = log.lock().unwrap().clone();
        for s in ["2000000", "1000000", "500000"] {
            assert!(position(&log, &format!("STBR {s}")).is_some(), "{log:?}");
        }
        assert!(!log.iter().any(|l| l.starts_with("ADAPTER")), "{log:?}");
        assert_eq!(
            log.iter()
                .rev()
                .find(|l| l.starts_with("SPEED"))
                .map(String::as_str),
            Some("SPEED 115200")
        );
        assert!(elm.measure_voltage().is_some());
    }
}
