//! A virtual bench ECM (`--adapter sim:bench`, ICA-151): an engine computer on a bench harness, alone on its bus, for
//! trying what Icarus does with a spare ECM before one is on my bench. It sits behind the simulated vehicle's module
//! dispatch (`SimCar::bench`), so whatever reaches the simulated vehicle reaches it: the simulated ELM327, a simulated
//! CAN interface (`canlink::SimBus`) and a simulated J2534 device (`passthru::SimPassThru`, and the OpenPort's and the
//! Mongoose's stand-in cables in their tests).
//!
//! Two variants. `bench` (the default): only the engine computer answers, on OBD-II's engine addresses (7E0, answering
//! from 7E8) and on the simulated vehicle's engine address 700, with a second CPU (a Sub CPU) on 7E1/7E9 and 701 when one
//! is fitted, as an engine computer with a Main and a Sub calibration has; every other address is silent (7B0, 780,
//! 7C0, 7C4 and the gateway at 750 among them). `vehicle`: the same engine computer fitted in the simulated vehicle, every
//! other module answering as `sim` has it, except the simulated vehicle's transmission: its addresses (7E1/7E9, 701)
//! are the Sub CPU's, or silent without one. Icarus names 7E9 by its address ("transmission"), so the Sub CPU shows
//! under that name, with its own module name (09 0A, "ECM2-EngineCtrlSub") beside it.
//!
//! What it answers is reads only. A request that would change something is refused (`SERVICES`), never answered
//! positively, and the bus carries no other tool's requests to it (`SimCar::bus_tick`). Everything in it is made up: the
//! VIN (`DONOR_VIN`, with an I in it, which no real VIN has), the calibration IDs and verification numbers, the part
//! numbers. Its trouble codes are three of SAE J2012's own, chosen as an unplugged harness would set them, and B2799,
//! from the range J2012 leaves to the maker: Toyota's code for its engine immobilizer system.
//!
//! A bench session keeps nothing as a vehicle's fact (`garage::storable` names `DONOR_VIN` no vehicle, and a blank or
//! unprintable VIN reads as none), it is never the adapter remembered (`port::stands_in`), and a recording made on it
//! says it was made on a stand-in (`Link::stand_in`).

/// The donor VIN the bench answers by default: made up in the simulated vehicle's style (Toyota's 5TF prefix; the I makes
/// it no real VIN). It names no vehicle in the garage (`garage::storable`).
pub const DONOR_VIN: &str = "5TFICARUSBENCH001";

/// The Main CPU's calibration (made up).
pub const MAIN: Calibration = Calibration {
    id: "BENCH-CAL-MAIN01",
    cvn: [0xBE, 0x4C, 0x00, 0x01],
};

/// The Sub CPU's calibration (made up).
pub const SUB: Calibration = Calibration {
    id: "BENCH-CAL-SUB01",
    cvn: [0xBE, 0x4C, 0x00, 0x02],
};

/// Another made-up VIN, for a truck's engine computer beside the donor's (`vin=truck`): it has an I too, so it is no real
/// VIN, and it differs from `DONOR_VIN` in its serial part.
pub const TRUCK_VIN: &str = "5TFICARUSTRUCK001";

/// A calibration that Toyota's published list (a test's own) does not hold (`cal=other`): a donor's modified or read-locked
/// ECM would show one like it.
pub const OTHER: Calibration = Calibration {
    id: "BENCH-CAL-OTHER1",
    cvn: [0xBE, 0x4C, 0x00, 0x03],
};

/// The codes the bench keeps unless it is given others: B2799 (a maker's code: Toyota's engine immobilizer system), and
/// three of SAE J2012's own that a harness
/// with its sensors unplugged sets: P0113 and P0118 (the intake air and coolant temperature circuits read high, as a
/// temperature input pulled up with nothing on it does) and P0335 (no crankshaft position signal).
pub const CODES: &[&str] = &["B2799", "P0113", "P0118", "P0335"];

/// One CPU's calibration: its ID (service 09 PID 04, at most 16 characters) and verification number (PID 06).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Calibration {
    pub id: &'static str,
    pub cvn: [u8; 4],
}

/// Which modules answer besides the engine computer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Variant {
    /// The engine computer alone, on a bench harness.
    #[default]
    Bench,
    /// The engine computer in the simulated vehicle: every other module answers as `sim` has it.
    Vehicle,
}

/// The VIN the engine computer answers (service 09 PID 02, and 22 F190).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Vin {
    /// Its donor vehicle's: `DONOR_VIN`.
    #[default]
    Donor,
    /// A truck's, as an ECM still in its own vehicle gives it: `TRUCK_VIN`.
    Truck,
    /// Never written: seventeen zero bytes, which read as no VIN.
    Blank,
    /// Seventeen bytes of FF, none of them printable, which read as no VIN.
    Unprintable,
}

/// The supply on the bench as the adapter measures it at the OBD port (`ATRV`, a J2534 device's battery reading).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Supply {
    /// A bench supply holding 13.5 V.
    #[default]
    Steady,
    /// A supply that sags under the load: 12.8 V at the first reading, 0.3 V less at each one after, down to 10.4 V.
    Sagging,
    /// A supply set too high: 16.4 V.
    High,
    /// The first reading (the one an adapter takes as it connects) gives 13.5 V; every fresh reading after it fails
    /// (the adapter answers `?`), so a check made at the moment of a write gets no number, whatever was read at the
    /// connect.
    Failing,
}

/// A state the bench ECM was left in by a failed outside-tool task (ICA-196's rehearsals, `fault=`). The simulator holds the
/// state only; what puts the ECM back is an `Act` of the outside tool (`EcuState::act`), as on a real bench.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fault {
    #[default]
    None,
    /// A supply that sagged below 11.8 V during a reflash: the ECM answers only tester present (a programming-only state)
    /// until the supply is back and Toyota's reflash is run again.
    SupplySag,
    /// A bench read cut short: the ECM is not running (silent) until it is read again.
    InterruptedRead,
    /// An EEPROM task: the ECM runs, but not as the truck's (another calibration), until the main flash is read again.
    EepromTask,
    /// BOOT left asserted: the ECM is silent (it comes up in boot mode, not running) until BOOT is released.
    BootAsserted,
}

/// What the ECM answers right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Condition {
    /// Everything it has.
    Running,
    /// Tester present only.
    ProgrammingOnly,
    /// Nothing.
    Silent,
    /// Everything, but as another calibration (`OTHER`).
    WrongIdentity,
}

/// What an outside tool, or I, did to the bench ECM (`EcuState::act`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    /// The bench supply back at 13.5 V.
    RestoreSupply,
    /// Toyota's reflash run again (Techstream), with the supply steady.
    Reflash,
    /// The main flash read again with the bench tool.
    ReadMainFlash,
    /// BOOT released and the ECM powered up again.
    ReleaseBoot,
}

/// The fault state of the bench ECM, shared with whoever drives a test (`SimCar::bench_state`).
#[derive(Clone, Debug)]
pub struct EcuState {
    pub fault: Fault,
    pub condition: Condition,
    supply_ok: bool,
}

impl EcuState {
    pub(crate) fn new(fault: Fault) -> EcuState {
        let condition = match fault {
            Fault::None => Condition::Running,
            Fault::SupplySag => Condition::ProgrammingOnly,
            Fault::InterruptedRead | Fault::BootAsserted => Condition::Silent,
            Fault::EepromTask => Condition::WrongIdentity,
        };
        EcuState {
            fault,
            condition,
            supply_ok: fault != Fault::SupplySag,
        }
    }

    /// Does `act`; Err (in words) when it does not help this state. Only the act that fits the fault puts the ECM back.
    pub fn act(&mut self, act: Act) -> Result<(), String> {
        match (act, self.fault) {
            (Act::RestoreSupply, _) => self.supply_ok = true,
            (Act::Reflash, Fault::SupplySag) if !self.supply_ok => {
                return Err("the supply is still below 11.8 V: the reflash stops".into())
            }
            (Act::Reflash, Fault::SupplySag)
            | (Act::ReadMainFlash, Fault::InterruptedRead | Fault::EepromTask)
            | (Act::ReleaseBoot, Fault::BootAsserted) => {
                self.fault = Fault::None;
                self.condition = Condition::Running;
            }
            _ => return Err(format!("{act:?} does not help a {:?} ECM", self.fault)),
        }
        Ok(())
    }
}

/// How the bench is set up (`sim:bench[:OPTION,...]`, `Bench::parse`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bench {
    pub variant: Variant,
    pub vin: Vin,
    /// A Sub CPU is fitted (7E1/7E9, 701): its own calibration answers from 7E9. Without one, the Main CPU gives both
    /// calibrations from 7E8.
    pub sub: bool,
    pub main: Calibration,
    pub sub_calibration: Calibration,
    /// The codes the engine computer keeps, as written ("B2799"): each one `j1979::dtc_bytes` reads.
    pub codes: Vec<String>,
    pub supply: Supply,
    /// What a failed task left it in (`fault=`).
    pub fault: Fault,
    /// The adapter is an OBDLink, which sends requests longer than one frame, not a plain ELM327.
    pub obdlink: bool,
    /// Its flash can be read by address (`memory=KIB`, `memread`): it takes the extended session (10 03), and 23 in it.
    pub memory: Option<Memory>,
}

/// A bench ECM's readable flash: `size` made-up bytes on each CPU (`flash_byte`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Memory {
    pub size: u32,
    pub fault: ReadFault,
}

/// What goes wrong while the flash is read, at the block holding an offset (tests only: no option sets it).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReadFault {
    #[default]
    None,
    /// The block is refused (31).
    Refused(u32),
    /// The block's answer is lost this many times.
    Lost(u32, u32),
    /// The byte reads differently from the second time on.
    Changes(u32),
    /// Every byte reads FF, as a protected flash can.
    Blank,
}

/// The made-up flash's byte at `at` (no program: an xorshift of the offset and the CPU).
pub fn flash_byte(main: bool, at: u32) -> u8 {
    let mut x = at.wrapping_mul(0x9E37_79B9) ^ if main { 0x1CA2_0283 } else { 0x5B00_0283 };
    x ^= x >> 15;
    x = x.wrapping_mul(0x85EB_CA6B);
    (x ^ (x >> 13)) as u8
}

impl Default for Bench {
    fn default() -> Self {
        Bench {
            variant: Variant::Bench,
            vin: Vin::Donor,
            sub: true,
            main: MAIN,
            sub_calibration: SUB,
            codes: CODES.iter().map(|c| c.to_string()).collect(),
            supply: Supply::Steady,
            fault: Fault::None,
            obdlink: false,
            memory: None,
        }
    }
}

impl Bench {
    /// The options after `sim:bench:`, comma-separated: `vehicle` (or `bench`, the default), `vin=donor|blank|unprintable`,
    /// `nosub`, `obdlink`, `memory=KIB`, `volts=steady|sag|high|fail`, and `codes=none` or `codes=CODE+CODE` ("codes=B2799+P0118"). Empty: the
    /// default bench. Anything else is refused, with what it takes.
    pub fn parse(options: &str) -> Result<Bench, String> {
        let mut b = Bench::default();
        for opt in options.split(',').map(str::trim).filter(|o| !o.is_empty()) {
            let (key, value) = opt.split_once('=').unwrap_or((opt, ""));
            match (key, value) {
                ("bench", "") => b.variant = Variant::Bench,
                ("vehicle", "") => b.variant = Variant::Vehicle,
                ("nosub", "") => b.sub = false,
                ("obdlink", "") => b.obdlink = true,
                ("memory", kib) if kib.parse::<u32>().is_ok_and(|k| (1..=4096).contains(&k)) => {
                    b.memory = Some(Memory {
                        size: kib.parse::<u32>().unwrap_or(1) * 1024,
                        fault: ReadFault::None,
                    })
                }
                ("vin", "donor") => b.vin = Vin::Donor,
                ("vin", "blank") => b.vin = Vin::Blank,
                ("vin", "unprintable") => b.vin = Vin::Unprintable,
                ("vin", "truck") => b.vin = Vin::Truck,
                ("cal", "other") => b.main = OTHER,
                ("fault", "sag") => b.fault = Fault::SupplySag,
                ("fault", "interrupted-read") => b.fault = Fault::InterruptedRead,
                ("fault", "eeprom") => b.fault = Fault::EepromTask,
                ("fault", "boot") => b.fault = Fault::BootAsserted,
                ("volts", "steady") => b.supply = Supply::Steady,
                ("volts", "sag") => b.supply = Supply::Sagging,
                ("volts", "high") => b.supply = Supply::High,
                ("volts", "fail") => b.supply = Supply::Failing,
                ("codes", "none") => b.codes.clear(),
                ("codes", list) if !list.is_empty() => {
                    b.codes = list.split('+').map(|c| c.trim().to_uppercase()).collect();
                    if let Some(bad) = b
                        .codes
                        .iter()
                        .find(|c| crate::j1979::dtc_bytes(c).is_none())
                    {
                        return Err(format!(
                            "sim:bench: {bad:?} is not a trouble code (P0118, B2799...)"
                        ));
                    }
                }
                _ => {
                    return Err(format!(
                        "sim:bench: {opt:?} is not an option it takes: vehicle, bench, nosub, obdlink, memory=KIB (1 to 4096), \
                         vin=donor|blank|unprintable|truck, cal=other, fault=sag|interrupted-read|eeprom|boot, \
                         volts=steady|sag|high|fail, codes=none or codes=CODE+CODE"
                    ))
                }
            }
        }
        Ok(b)
    }
}

/// The bench engine computer as it runs: its setup and how many supply readings were taken.
pub(crate) struct BenchEcu {
    pub(crate) setup: Bench,
    readings: u32,
    /// The CPUs in the extended session (Main, Sub), and how often the block a `ReadFault` names was asked.
    extended: [bool; 2],
    asked: u32,
    state: std::sync::Arc<std::sync::Mutex<EcuState>>,
}

/// The Main CPU's addresses (OBD-II's engine, and the simulated vehicle's own engine address).
const MAIN_IDS: [u32; 2] = [0x7E0, 0x700];
/// The Sub CPU's.
const SUB_IDS: [u32; 2] = [0x7E1, 0x701];

/// What the bench does with the UDS services it knows: (service, shortest request, sub-functions, kept to a session
/// it does not have). Its only session is the default one, so a session change other than 10 01 is "sub-function not
/// supported" (12). Every service that would change something but a reset and a clear (security access, communication
/// control, writing an identifier, output control, routines, the transfer services, writing memory, trouble code
/// setting) is kept to a session it does not have, so it is refused "service not supported in active session" (7F):
/// that is this simulation's choice of refusal, made so it never takes one, not a rule of ISO 14229-1's for these
/// services. The checks run in ISO 14229-1's order through the simulated vehicle's own `sim::iso_refusal`: the service
/// unknown (11), not in this session (7F), too short (13), the sub-function unknown (12), the length wrong (13).
const SERVICES: &[(u8, usize, &[u8], bool)] = &[
    (0x10, 2, &[0x01], false),
    (0x11, 2, &[0x01, 0x02, 0x03], false),
    (0x14, 4, &[], false),
    (0x19, 2, &[0x02], false),
    (0x22, 3, &[], false),
    (0x3E, 2, &[0x00], false),
    (0x27, 2, &[], true),
    (0x28, 3, &[], true),
    (0x2E, 4, &[], true),
    (0x2F, 4, &[], true),
    (0x31, 4, &[], true),
    (0x34, 3, &[], true),
    (0x35, 3, &[], true),
    (0x36, 2, &[], true),
    (0x37, 1, &[], true),
    (0x38, 2, &[], true),
    (0x3D, 4, &[], true),
    (0x85, 2, &[], true),
];

/// The refusals a module leaves unsaid to a request sent to every module at once (functional addressing, 7DF): service
/// not supported (11), sub-function not supported (12), request out of range (31), and either of them not supported in
/// the active session (7E, 7F). This is ISO 14229-1's rule as I remember it, not checked against the standard's text.
const UNSAID_TO_ALL: &[u8] = &[0x11, 0x12, 0x31, 0x7E, 0x7F];

/// Whether `sid` is an OBD-II service (SAE J1979), answered by `BenchEcu::obd`; the rest are UDS's.
fn obd_service(sid: u8) -> bool {
    matches!(sid, 0x01 | 0x03 | 0x04 | 0x07 | 0x09 | 0x0A)
}

impl BenchEcu {
    pub(crate) fn new(setup: Bench) -> BenchEcu {
        let state = std::sync::Arc::new(std::sync::Mutex::new(EcuState::new(setup.fault)));
        BenchEcu {
            setup,
            readings: 0,
            extended: [false; 2],
            asked: 0,
            state,
        }
    }

    /// The fault state, shared (`SimCar::bench_state`).
    pub(crate) fn state(&self) -> std::sync::Arc<std::sync::Mutex<EcuState>> {
        self.state.clone()
    }

    fn condition(&self) -> Condition {
        self.state.lock().map_or(Condition::Silent, |s| s.condition)
    }

    /// Whether the address `tx` is the engine computer's (Main or Sub, fitted or not): the rest of the bus is the
    /// variant's to say.
    pub(crate) fn owns(&self, tx: u32) -> bool {
        MAIN_IDS.contains(&tx) || SUB_IDS.contains(&tx)
    }

    /// Whether only the engine computer is on the bus.
    pub(crate) fn alone(&self) -> bool {
        self.setup.variant == Variant::Bench
    }

    /// What the adapter measures at the OBD port now (one reading taken), or None when the reading fails.
    pub(crate) fn measure(&mut self) -> Option<f64> {
        self.readings += 1;
        match self.setup.supply {
            Supply::Failing if self.readings > 1 => None,
            _ => Some(self.level(self.readings - 1)),
        }
    }

    /// The supply at the `n`th reading (from 0), in volts.
    fn level(&self, n: u32) -> f64 {
        match self.setup.supply {
            Supply::Steady | Supply::Failing => 13.5,
            Supply::High => 16.4,
            Supply::Sagging => (128u32.saturating_sub(3 * n)).max(104) as f64 / 10.0,
        }
    }

    /// The VIN's 17 bytes as the engine computer sends them.
    fn vin(&self) -> Vec<u8> {
        match self.setup.vin {
            Vin::Donor => DONOR_VIN.as_bytes().to_vec(),
            Vin::Truck => TRUCK_VIN.as_bytes().to_vec(),
            Vin::Blank => vec![0x00; 17],
            Vin::Unprintable => vec![0xFF; 17],
        }
    }

    /// The codes as OBD-II sends them, two bytes each: the P codes only when `emissions` (service 03 gives the
    /// emission-related ones), all of them otherwise.
    fn codes(&self, emissions: bool) -> Vec<[u8; 2]> {
        self.setup
            .codes
            .iter()
            .filter(|c| !emissions || c.starts_with('P'))
            .filter_map(|c| crate::j1979::dtc_bytes(c))
            .collect()
    }

    /// The calibrations a CPU reports (service 09 PIDs 04 and 06): the Main CPU both when no Sub CPU is fitted.
    fn calibrations(&self, main: bool) -> Vec<Calibration> {
        let m = if self.condition() == Condition::WrongIdentity {
            OTHER
        } else {
            self.setup.main
        };
        match (main, self.setup.sub) {
            (true, true) => vec![m],
            (true, false) => vec![m, self.setup.sub_calibration],
            (false, _) => vec![self.setup.sub_calibration],
        }
    }

    /// The answers to OBD-II's broadcast (7DF): (answer ID, message), from the Main CPU (7E8) and a fitted Sub CPU
    /// (7E9).
    ///
    /// A UDS request sent this way is answered as to each CPU alone, but for the refusals left unsaid to such a request
    /// (`UNSAID_TO_ALL`).
    pub(crate) fn broadcast(&mut self, req: &[u8]) -> Vec<(&'static str, Vec<u8>)> {
        let Some(&sid) = req.first() else {
            return vec![];
        };
        if matches!(
            self.condition(),
            Condition::Silent | Condition::ProgrammingOnly
        ) {
            return vec![];
        }
        let mut out = Vec::new();
        for (id, main) in [("7E8", true), ("7E9", false)] {
            if !main && !self.setup.sub {
                continue;
            }
            let answer = if obd_service(sid) {
                self.obd(main, req)
            } else {
                self.uds(main, req).filter(
                    |a| !matches!(a.as_slice(), [0x7F, _, code] if UNSAID_TO_ALL.contains(code)),
                )
            };
            out.extend(answer.map(|a| (id, a)));
        }
        out
    }

    /// The Main CPU's (`main`) or the Sub CPU's answer to an OBD-II request, if it has one. The Sub CPU keeps no codes
    /// and gives the OBD standard (01 1C) as its one live value. Clearing (04) is refused "conditions not correct" (22),
    /// what an engine computer answers when its conditions for a clear are not met: the bench keeps its codes.
    fn obd(&mut self, main: bool, req: &[u8]) -> Option<Vec<u8>> {
        if req.first() == Some(&0x04) {
            return Some(vec![0x7F, 0x04, 0x22]);
        }
        let text = |pid: u8, items: &[Vec<u8>]| {
            let mut d = vec![0x49, pid, items.len() as u8];
            items.iter().for_each(|i| d.extend(i));
            d
        };
        match (main, req) {
            // one value or several (up to six on CAN): each the CPU has, in the order asked
            (_, [0x01, pids @ ..]) if !pids.is_empty() => {
                let mut out = vec![0x41];
                for p in pids {
                    if let Some(d) = self.pid(main, *p) {
                        out.push(*p);
                        out.extend(d);
                    }
                }
                (out.len() > 1).then_some(out)
            }
            // the emission-related codes; the Sub CPU, an emissions computer too, answers with none
            (_, [0x03]) | (_, [0x07]) | (_, [0x0A]) => {
                let codes = if req[0] == 0x03 && main {
                    self.codes(true)
                } else {
                    vec![]
                };
                Some([&[req[0] + 0x40, codes.len() as u8][..], &codes.concat()].concat())
            }
            (_, [0x09, 0x00]) => {
                let info: &[u8] = if main {
                    &[0x02, 0x04, 0x06, 0x0A]
                } else {
                    &[0x04, 0x06, 0x0A]
                };
                Some([&[0x49, 0x00][..], &crate::sim::SimCar::bitmap(info, 0)].concat())
            }
            (true, [0x09, 0x02]) => Some(text(0x02, &[self.vin()])),
            (_, [0x09, 0x04]) => {
                let ids: Vec<Vec<u8>> = self
                    .calibrations(main)
                    .iter()
                    .map(|c| {
                        let mut id = c.id.as_bytes().to_vec();
                        id.resize(16, 0);
                        id
                    })
                    .collect();
                Some(text(0x04, &ids))
            }
            (_, [0x09, 0x06]) => {
                let cvns: Vec<Vec<u8>> = self
                    .calibrations(main)
                    .iter()
                    .map(|c| c.cvn.to_vec())
                    .collect();
                Some(text(0x06, &cvns))
            }
            (_, [0x09, 0x0A]) => Some(text(
                0x0A,
                &[if main {
                    b"ECM\0-EngineControl\0".to_vec()
                } else {
                    b"ECM2\0-EngineCtrlSub\0".to_vec()
                }],
            )),
            _ => None,
        }
    }

    /// A CPU's live values (service 01) on the bench: no engine turning, the module's own supply. The Sub CPU gives only
    /// the OBD standard.
    fn pid(&self, main: bool, pid: u8) -> Option<Vec<u8>> {
        let codes = self.codes(true).len().min(0x7F) as u8;
        Some(match pid {
            0x00 if !main => crate::sim::SimCar::bitmap(&[0x1C], 0x00).to_vec(),
            // OBD-II as CARB defines it
            0x1C => vec![0x01],
            _ if !main => return None,
            0x00 => crate::sim::SimCar::bitmap(&[0x01, 0x0C, 0x0D, 0x1C, 0x20], 0x00).to_vec(),
            0x20 => crate::sim::SimCar::bitmap(&[0x40], 0x20).to_vec(),
            0x40 => crate::sim::SimCar::bitmap(&[0x42], 0x40).to_vec(),
            // the warning light on with emission-related codes stored, and how many (seven bits: 127 at most); no
            // monitor complete
            0x01 => vec![if codes > 0 { 0x80 } else { 0 } | codes, 0x00, 0x00, 0x00],
            0x0C => vec![0, 0],
            0x0D => vec![0],
            // the control module's own supply, in millivolts, as it is now (the adapter's reading is apart: `measure`)
            0x42 => ((self.level(self.readings.saturating_sub(1)) * 1000.0) as u16)
                .to_be_bytes()
                .to_vec(),
            _ => return None,
        })
    }

    /// The answer of the CPU at `tx` (one of `owns`) to a request sent to it alone; None (silence) from a Sub CPU that is
    /// not fitted, and to a request whose positive answer is suppressed (sub-function 80) or that the CPU has nothing to
    /// say to.
    pub(crate) fn module(&mut self, tx: u32, req: &[u8]) -> Option<Vec<u8>> {
        let main = MAIN_IDS.contains(&tx);
        if !main && !self.setup.sub {
            return None;
        }
        match self.condition() {
            Condition::Silent => return None,
            // only tester present gets an answer from an ECM waiting for a programming session
            Condition::ProgrammingOnly => {
                return (req == [0x3E, 0x00]).then(|| vec![0x7E, 0x00]);
            }
            Condition::Running | Condition::WrongIdentity => {}
        }
        if obd_service(*req.first()?) {
            return self.obd(main, req);
        }
        if let Some(answer) = self.memory(main, req) {
            return answer;
        }
        self.uds(main, req)
    }

    /// The Main CPU's (`main`) or the Sub CPU's answer to a UDS request: refused in ISO 14229-1's order (`SERVICES`),
    /// a reset and a clear then "conditions not correct" (22, what an engine computer answers when its conditions for
    /// them are not met: the bench keeps its codes), the reads answered.
    fn uds(&mut self, main: bool, req: &[u8]) -> Option<Vec<u8>> {
        let &sid = req.first()?;
        let refuse = |code: u8| Some(vec![0x7F, sid, code]);
        // the suppress-positive bit (80 in the sub-function): checked without it, and only a refusal answered
        let suppressed =
            crate::sim::SUPPRESSIBLE.contains(&sid) && req.get(1).is_some_and(|s| s & 0x80 != 0);
        let mut plain = req.to_vec();
        if suppressed {
            plain[1] &= 0x7F;
        }
        let svc =
            SERVICES
                .iter()
                .find(|s| s.0 == sid)
                .map(
                    |&(sid, min_len, subs, extended_only)| crate::sim::UdsService {
                        sid,
                        min_len,
                        subs,
                        extended_only,
                    },
                );
        if let Some(code) = crate::sim::iso_refusal(svc.as_ref(), &plain, false) {
            return refuse(code);
        }
        if matches!(sid, 0x11 | 0x14) {
            return refuse(0x22);
        }
        if suppressed {
            return None;
        }
        match plain.as_slice() {
            [0x3E, 0x00] => Some(vec![0x7E, 0x00]),
            // the default session, with its timing as ISO 14229-1 has it: P2 50 ms, P2* 5000 ms
            [0x10, 0x01] => Some(vec![0x50, 0x01, 0x00, 0x32, 0x01, 0xF4]),
            [0x19, 0x02, mask] => {
                let mut out = vec![0x59, 0x02, 0xFF];
                if main {
                    for c in self.codes(false) {
                        // failing now and confirmed: the harness is still as it was when each one set
                        let status = 0x09;
                        if status & mask != 0 {
                            out.extend([c[0], c[1], 0x00, status]);
                        }
                    }
                }
                Some(out)
            }
            [0x22, dids @ ..] => {
                let mut out = vec![0x62];
                for d in dids.chunks(2) {
                    if let Some(v) = self.identifier(main, u16::from_be_bytes([d[0], d[1]])) {
                        out.extend([d[0], d[1]]);
                        out.extend(v);
                    }
                }
                if out.len() > 1 {
                    Some(out)
                } else {
                    refuse(0x31)
                }
            }
            _ => refuse(0x11),
        }
    }

    /// The answer to the extended session and to a read by address (23), when its flash can be read (`Bench::memory`); None
    /// for anything else, which `uds` answers.
    fn memory(&mut self, main: bool, req: &[u8]) -> Option<Option<Vec<u8>>> {
        let m = self.setup.memory?;
        let cpu = usize::from(!main);
        let refuse = |code: u8| Some(Some(vec![0x7F, req[0], code]));
        match *req {
            [0x10, 0x03] => {
                self.extended[cpu] = true;
                Some(Some(vec![0x50, 0x03, 0x00, 0x32, 0x01, 0xF4]))
            }
            [0x10, 0x01] => {
                self.extended[cpu] = false;
                None
            }
            [0x23, ..] if !self.extended[cpu] => refuse(0x7F),
            [0x23, 0x15, 0x01, a, b, c, d, len] => {
                let at = u32::from_be_bytes([a, b, c, d]);
                let end = u64::from(at) + u64::from(len);
                if len == 0 || end > u64::from(m.size) {
                    return refuse(0x31);
                }
                let here = |o: u32| u64::from(at) <= u64::from(o) && u64::from(o) < end;
                let mut out = vec![0x63];
                out.extend((at..end as u32).map(|o| flash_byte(main, o)));
                match m.fault {
                    ReadFault::Refused(o) if here(o) => return refuse(0x31),
                    ReadFault::Lost(o, times) if here(o) && self.asked < times => {
                        self.asked += 1;
                        return Some(None);
                    }
                    ReadFault::Changes(o) if here(o) => {
                        self.asked += 1;
                        if self.asked > 1 {
                            out[(o - at) as usize + 1] ^= 1;
                        }
                    }
                    ReadFault::Blank => out[1..].fill(0xFF),
                    _ => {}
                }
                Some(Some(out))
            }
            [0x23, ..] => refuse(0x13),
            _ => None,
        }
    }

    /// An identifier the CPU reads out (22): its part number (F187), its software, the calibration it runs (F188), and
    /// on the Main CPU the VIN (F190). Made up.
    fn identifier(&self, main: bool, did: u16) -> Option<Vec<u8>> {
        match (did, main) {
            (0xF187, true) => Some(b"BENCH-ECM-MAIN".to_vec()),
            (0xF187, false) => Some(b"BENCH-ECM-SUB".to_vec()),
            (0xF188, _) => Some(self.calibrations(main)[0].id.as_bytes().to_vec()),
            (0xF190, true) => Some(self.vin()),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::Elm;
    use crate::j1979;
    use crate::link::{Link, StandIn};
    use crate::sim::SimCar;

    fn elm(b: Bench) -> Elm {
        Elm::connect(Box::new(SimCar::bench(b))).unwrap()
    }

    fn on(spec: &str) -> Elm {
        let target = crate::port::Target::parse(spec).unwrap();
        crate::elm::connect_target(&target).unwrap().0
    }

    /// (answer ID, a value), as the tests compare what each module gave.
    type Pairs = Vec<(String, String)>;

    /// Both calibrations (IDs and verification numbers) as `j1979` reads them: (answer ID, ID) and (answer ID, CVN).
    fn calibrations(l: &mut dyn Link) -> (Pairs, Pairs) {
        let ids = j1979::calibration_ids(l)
            .unwrap()
            .into_iter()
            .flat_map(|(from, _, ids)| ids.into_iter().map(move |i| (from.clone(), i)))
            .collect();
        let cvns = j1979::cvns(l)
            .unwrap()
            .into_iter()
            .flat_map(|(from, c)| c.into_iter().map(move |c| (from.clone(), c)))
            .collect();
        (ids, cvns)
    }

    fn pairs(list: &[(&str, &str)]) -> Pairs {
        list.iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    /// The forms `--adapter` takes: `sim:bench` alone is the default bench; each option sets its part; anything else is
    /// refused with what it takes. Every form is a stand-in: never remembered as the adapter, counted as wired (it
    /// reaches no vehicle), and the open link says it is the simulated vehicle.
    #[test]
    fn the_sim_bench_forms_parse_and_are_stand_ins() {
        use crate::port::{stands_in, Target};
        assert_eq!(
            Target::parse("sim:bench").unwrap(),
            Target::SimBench(Bench::default())
        );
        let b = Bench::parse("vehicle,vin=blank,nosub,volts=sag,codes=b2799+P0118").unwrap();
        assert_eq!(
            b,
            Bench {
                variant: Variant::Vehicle,
                vin: Vin::Blank,
                sub: false,
                supply: Supply::Sagging,
                codes: vec!["B2799".into(), "P0118".into()],
                ..Bench::default()
            }
        );
        assert_eq!(
            Target::parse("sim:bench:vehicle,vin=blank,nosub,volts=sag,codes=b2799+P0118").unwrap(),
            Target::SimBench(b)
        );
        assert!(Bench::parse("codes=none").unwrap().codes.is_empty());
        for bad in [
            "sim:bench:volts=12",
            "sim:bench:vin=1ABCDEFGH12345678",
            "sim:bench:codes=X1234",
            "sim:bench:codes=",
            "sim:bench:wobble",
        ] {
            let why = Target::parse(bad).unwrap_err();
            assert!(why.starts_with("sim:bench:"), "{bad}: {why}");
        }
        assert!(Target::parse("sim:benchy").is_err());
        for spec in [
            "sim:bench",
            "sim:bench:vehicle,vin=blank",
            " sim:bench:nosub ",
        ] {
            assert!(stands_in(spec), "{spec}");
            assert!(crate::port::is_simulated(spec), "{spec}");
        }
        // `icarus doctor --adapter sim:bench` asks it who it is, as any simulated adapter
        let who = crate::elm::identify_target(&Target::parse("sim:bench").unwrap()).unwrap();
        assert_eq!(who.id, "ELM327 v1.5");
        assert!(Target::parse("sim:bench:vehicle").unwrap().wired());
        let e = on("sim:bench");
        assert_eq!(Link::stand_in(&e), Some(StandIn::Sim));
        assert_eq!(e.adapter(), "ELM327 v1.5");
    }

    /// In each variant, with and without a Sub CPU: both calibration IDs and verification numbers read, the VIN as
    /// set (a blank or unprintable one reads as none), the codes (service 03 the emission-related ones, the engine's own
    /// read every one, B2799 among them).
    #[test]
    fn each_variant_reads_both_calibrations_the_vin_and_the_codes() {
        for variant in ["bench", "vehicle"] {
            let mut e = on(&format!("sim:bench:{variant}"));
            assert_eq!(
                calibrations(&mut e),
                (
                    pairs(&[("7E8", MAIN.id), ("7E9", SUB.id)]),
                    pairs(&[("7E8", "BE4C0001"), ("7E9", "BE4C0002")])
                ),
                "{variant}"
            );
            // both CPUs show as modules, and several values are asked in one request as a recording asks them
            let modules: Vec<String> = j1979::supported(&mut e)
                .unwrap()
                .into_iter()
                .map(|m| m.0)
                .collect();
            assert_eq!(modules, ["7E8", "7E9"], "{variant}");
            // the Sub CPU's own name, shown beside the name Icarus gives 7E9 by its address
            let names: Vec<(String, Vec<String>)> = j1979::ecu_names(&mut e)
                .unwrap()
                .into_iter()
                .map(|(from, _, n)| (from, n))
                .collect();
            assert_eq!(
                names,
                [
                    ("7E8".to_string(), vec!["ECM-EngineControl".to_string()]),
                    ("7E9".to_string(), vec!["ECM2-EngineCtrlSub".to_string()])
                ],
                "{variant}"
            );
            // an emissions computer too, the Sub CPU answers each code read with none
            for kind in [
                j1979::DtcKind::Stored,
                j1979::DtcKind::Pending,
                j1979::DtcKind::Permanent,
            ] {
                let read = j1979::dtcs(&mut e, kind).unwrap();
                let sub: Vec<_> = read.iter().filter(|m| m.0 == "7E9").collect();
                assert!(sub.len() == 1 && sub[0].2.is_empty(), "{variant}: {read:?}");
            }
            let many = j1979::read_many(&mut e, &[0x0C, 0x0D, 0x42]).unwrap();
            assert_eq!(many.len(), 3, "{variant}: {many:?}");
            let mut e = on(&format!("sim:bench:{variant},nosub"));
            assert_eq!(
                calibrations(&mut e),
                (
                    pairs(&[("7E8", MAIN.id), ("7E8", SUB.id)]),
                    pairs(&[("7E8", "BE4C0001"), ("7E8", "BE4C0002")])
                ),
                "{variant} without a Sub CPU"
            );
            assert_eq!(
                j1979::vin(&mut e).unwrap().as_deref(),
                Some(DONOR_VIN),
                "{variant}"
            );
            for vin in ["blank", "unprintable"] {
                let mut e = on(&format!("sim:bench:{variant},vin={vin}"));
                assert_eq!(j1979::vin(&mut e).unwrap(), None, "{variant} {vin}");
            }
            let stored = j1979::dtcs(&mut e, j1979::DtcKind::Stored).unwrap();
            assert_eq!(stored.len(), 1, "{variant}: the Main CPU alone keeps codes");
            assert_eq!(stored[0].2, ["P0113", "P0118", "P0335"], "{variant}");
            for tx in [0x7E0, 0x700] {
                let codes = crate::uds::module_dtcs(&mut e, tx, tx + 8)
                    .unwrap()
                    .unwrap()
                    .codes;
                let codes: Vec<&str> = codes.iter().map(|c| c.code.as_str()).collect();
                assert_eq!(
                    codes,
                    ["B2799", "P0113", "P0118", "P0335"],
                    "{variant} {tx:X}"
                );
            }
        }
        let mut e = elm(Bench {
            codes: vec![],
            ..Bench::default()
        });
        assert!(j1979::dtcs(&mut e, j1979::DtcKind::Stored).unwrap()[0]
            .2
            .is_empty());
    }

    /// The supply as the adapter reads it, at the connect (`Elm::voltage`) and fresh after it (`Elm::measure_voltage`,
    /// ATRV): steady at 13.5 V, sagging at each reading, above 16 V, or read at the connect and then never again: a
    /// failing ATRV gives None. A simulated J2534 device reads the same.
    #[test]
    fn the_supply_reads_as_set() {
        let volts = |spec: &str, fresh: usize| {
            let mut e = on(spec);
            let mut read = vec![e.voltage];
            read.extend((0..fresh).map(|_| e.measure_voltage()));
            read
        };
        assert_eq!(volts("sim:bench", 2), [Some(13.5); 3]);
        assert_eq!(
            volts("sim:bench:volts=sag", 3),
            [Some(12.8), Some(12.5), Some(12.2), Some(11.9)]
        );
        assert_eq!(volts("sim:bench:volts=high", 1), [Some(16.4); 2]);
        assert_eq!(volts("sim:bench:volts=fail", 2), [Some(13.5), None, None]);
        assert_eq!(volts("sim:bench:vehicle,volts=fail", 1), [Some(13.5), None]);
        let mut j = crate::passthru::PassThruLink::connect(crate::passthru::SimPassThru::new(
            SimCar::bench(Bench {
                supply: Supply::High,
                ..Bench::default()
            }),
        ))
        .unwrap();
        assert_eq!(j.voltage(), Some(16.4));
    }

    /// The vehicle variant answers the simulated vehicle's other modules (7B0, 780, 7C0, 7C4, and the gateway at 750
    /// with the body module behind it); on the bench they are silent, through the simulated ELM327, CAN interface and
    /// J2534 device alike.
    #[test]
    fn only_the_vehicle_variant_answers_the_other_modules() {
        let others: [(u32, &[u8]); 4] = [
            (0x7B0, &[0x3E, 0x01]),
            (0x780, &[0x3E, 0x00]),
            (0x7C0, &[0x22, 0xF1, 0x87]),
            (0x7C4, &[0x13]),
        ];
        for (variant, answers) in [("bench", false), ("vehicle", true)] {
            let mut e = on(&format!("sim:bench:{variant}"));
            for (tx, req) in others {
                let got = e.request_to(tx, tx + 8, req);
                assert_eq!(got.is_ok(), answers, "{variant} {tx:X}: {got:?}");
            }
            Link::set_ext(&mut e, Some(0x40)).unwrap();
            let got = e.request_to(0x750, 0x758, &[0x22, 0xF1, 0x87]);
            assert_eq!(got.is_ok(), answers, "{variant} 750: {got:?}");
            Link::set_ext(&mut e, None).unwrap();
            // the engine computer answers in both
            assert!(e.request_to(0x700, 0x708, &[0x22, 0xF1, 0x87]).is_ok());
            let car = || {
                let b = Bench::parse(variant).unwrap();
                SimCar::bench(b)
            };
            let mut can =
                crate::canlink::CanLink::connect(crate::canlink::SimBus::new(car()), "vcan0")
                    .unwrap();
            let mut j =
                crate::passthru::PassThruLink::connect(crate::passthru::SimPassThru::new(car()))
                    .unwrap();
            for (tx, req) in others {
                assert_eq!(can.request_to(tx, tx + 8, req).is_ok(), answers, "{tx:X}");
                assert_eq!(j.request_to(tx, tx + 8, req).is_ok(), answers, "{tx:X}");
            }
            for l in [&mut can as &mut dyn Link, &mut j] {
                assert_eq!(
                    calibrations(l).0,
                    pairs(&[("7E8", MAIN.id), ("7E9", SUB.id)])
                );
            }
        }
    }

    /// Reads only: every request that would change something is refused with the code `SERVICES` gives, after the
    /// checks ISO 14229-1 orders first (a request too short is 13), never answered positively, by the Main CPU, the Sub
    /// CPU and to OBD-II's broadcast; the default session and tester present still answer. To 7DF the refusals 11, 12,
    /// 31, 7E and 7F are left unsaid; a clear's 22 and a length's 13 are said.
    #[test]
    fn every_write_is_refused_as_an_ecm_in_its_default_session_refuses_it() {
        let mut car = SimCar::bench(Bench::default());
        let cases: &[(&[u8], u8)] = &[
            (&[0x10, 0x02], 0x12),
            (&[0x10, 0x03], 0x12),
            (&[0x10, 0x82], 0x12),
            (&[0x11, 0x01], 0x22),
            (&[0x14, 0xFF, 0xFF, 0xFF], 0x22),
            (&[0x04], 0x22),
            (&[0x27, 0x01], 0x7F),
            (&[0x28, 0x03, 0x01], 0x7F),
            (&[0x2E, 0xF1, 0x90, 0x41], 0x7F),
            (&[0x2F, 0xF0, 0x01, 0x03, 0x01], 0x7F),
            (&[0x31, 0x01, 0xFF, 0x00], 0x7F),
            (&[0x31, 0x81, 0xFF, 0x00], 0x7F),
            (&[0x34, 0x00, 0x44, 0, 0, 0, 0, 0, 0, 0x10, 0], 0x7F),
            (&[0x36, 0x01, 0xAA], 0x7F),
            (&[0x37], 0x7F),
            (&[0x3D, 0x14, 0, 0, 0, 0x01, 0xAA], 0x7F),
            (&[0x85, 0x02], 0x7F),
            (&[0x3B, 0x20, 0x00], 0x11),
            (&[0x10], 0x13),
            (&[0x11], 0x13),
            (&[0x14], 0x13),
            (&[0x14, 0xFF, 0xFF], 0x13),
            (&[0x10, 0x01, 0x00], 0x13),
            (&[0x19, 0x0A], 0x12),
        ];
        for tx in [0x7E0, 0x700, 0x7E1, 0x701] {
            for (req, code) in cases {
                assert_eq!(
                    car.module_answers(tx, req),
                    [vec![0x7F, req[0], *code]],
                    "{tx:X} {req:02X?}"
                );
            }
        }
        assert_eq!(
            car.broadcast_answers(&[0x04]),
            [
                ("7E8", vec![0x7F, 0x04, 0x22]),
                ("7E9", vec![0x7F, 0x04, 0x22])
            ]
        );
        // to every module at once: the unsaid refusals unsaid, the others said by each CPU
        for unsaid in [
            &[0x10, 0x03][..],
            &[0x27, 0x01],
            &[0x2E, 0xF1, 0x90, 0x41],
            &[0x31, 0x01, 0xFF, 0x00],
            &[0x22, 0x12, 0x34],
            &[0x19, 0x0A],
            &[0x3B, 0x20, 0x00],
            &[0x3E, 0x80],
        ] {
            assert!(
                car.broadcast_answers(unsaid).is_empty(),
                "7DF {unsaid:02X?}"
            );
        }
        for (said, answer) in [
            (&[0x14, 0xFF, 0xFF, 0xFF][..], vec![0x7F, 0x14, 0x22]),
            (&[0x11], vec![0x7F, 0x11, 0x13]),
            (&[0x3E, 0x00], vec![0x7E, 0x00]),
        ] {
            assert_eq!(
                car.broadcast_answers(said),
                [("7E8", answer.clone()), ("7E9", answer)],
                "7DF {said:02X?}"
            );
        }
        assert_eq!(
            car.module_answers(0x7E0, &[0x10, 0x01]),
            [vec![0x50, 0x01, 0x00, 0x32, 0x01, 0xF4]]
        );
        assert_eq!(car.module_answers(0x7E0, &[0x3E, 0x00]), [vec![0x7E, 0x00]]);
        assert!(car.module_answers(0x7E0, &[0x3E, 0x80]).is_empty());
        // the codes are still there after every clear asked
        assert_eq!(car.broadcast_answers(&[0x03])[0].1[1], 3);
        // without a Sub CPU, 7E1 and 701 are silent, refusals and all
        let mut alone = SimCar::bench(Bench {
            sub: false,
            ..Bench::default()
        });
        assert!(alone.module_answers(0x7E1, &[0x10, 0x03]).is_empty());
        assert!(alone.module_answers(0x701, &[0x22, 0xF1, 0x87]).is_empty());
    }

    /// What a bench session keeps (ICA-151, the bench-make rules of ICA-222): nothing as a vehicle's fact. The donor
    /// VIN reads as a well-formed VIN of a make, so the Read-Only switch and a bench make treat it as they would any
    /// (a bench make is refused, the VIN gives the make); but it names no vehicle in the garage: no folder, no
    /// calibration history, no code history, no entry in my settings. A blank or unprintable VIN reads as none: nothing
    /// is kept by VIN, and a bench make is kept on the link alone, for that connection.
    #[test]
    fn a_bench_session_keeps_nothing_as_a_vehicles_fact() {
        let base = crate::TestDir::new("bench-lib");
        let lib = base.join("lib");
        let profiles = crate::vehicles::builtin();
        let mut e = on("sim:bench");
        let vin = j1979::vin(&mut e).unwrap().unwrap();
        assert!(!crate::benchmake::blank(&vin), "a well-formed VIN");
        assert!(crate::garage::no_vehicle(&vin) && !crate::garage::storable(&vin));
        assert!(crate::garage::ensure_in(&lib, &vin, None).is_err());
        assert!(crate::garage::unsavable(&vin)
            .unwrap_err()
            .contains("bench ECM"));
        assert!(crate::lock::set_in(&lib.join("read-only.toml"), &vin, true).is_err());
        let read = crate::calibration::read(&mut e);
        assert!(!crate::calibration::label(&read.modules).is_empty());
        assert_eq!(crate::calibration::keep(Some(&vin), &read), Ok(None));
        let connected = crate::calibration::read_and_keep(&mut e, Some(&vin));
        assert!(connected.line.is_some_and(|l| l.contains(MAIN.id)));
        assert_eq!(connected.said, None);
        // the code history: nothing written anywhere (a code no other test reads, looked for in the whole test home)
        let codes = (
            "stored".to_string(),
            vec![("7E8".to_string(), "P3BE1".to_string())],
        );
        assert_eq!(crate::history::record(Some(&vin), &[codes]), Ok(()));
        assert!(!holds(&crate::test_home(), "P3BE1"), "no code history kept");
        assert!(!crate::garage::vehicles_in(&crate::garage::library())
            .iter()
            .any(|(v, _, _)| v == DONOR_VIN));
        // module data's state for the run only, no record of what its modules answered, no fuel line
        assert_eq!(crate::moddata::state_path(Some(&vin)), Ok(None));
        assert!(crate::record::path(&vin).is_err());
        assert_eq!(crate::fuel::line_for(Some(&vin)), None);
        // a health check is shown, not kept beside the simulated vehicle's own
        let toyota = profiles.iter().find(|p| p.id == "toyota");
        let check = crate::health::check(&mut e, toyota, None, &mut |_| {}).unwrap();
        assert_eq!(check.vin.as_deref(), Some(DONOR_VIN));
        let why = crate::health::keep(check).kept.unwrap_err();
        assert!(why.contains("names no vehicle"), "{why}");
        // a bench make: refused as needless, the VIN naming the make, and not kept
        let m = crate::benchmake::bind(&mut e, &profiles, "toyota").unwrap();
        assert!(!m.chosen && e.bench_make().is_none());
        assert!(crate::benchmake::bind(&mut e, &profiles, "gm").is_err());
        for spec in ["sim:bench:vin=blank", "sim:bench:vehicle,vin=unprintable"] {
            let mut e = on(spec);
            assert_eq!(j1979::vin(&mut e).unwrap(), None);
            assert!(
                crate::benchmake::bind(&mut e, &profiles, "toyota")
                    .unwrap()
                    .chosen
            );
            assert_eq!(e.bench_make().as_deref(), Some("toyota"), "{spec}");
            let read = crate::calibration::read(&mut e);
            assert_eq!(crate::calibration::keep(None, &read), Ok(None));
            // the same bench connected again starts without it
            assert_eq!(on(spec).bench_make(), None);
        }
        assert!(!lib.exists(), "nothing was written for the bench");
    }

    /// Whether any file under `dir` holds `text`.
    fn holds(dir: &std::path::Path, text: &str) -> bool {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .any(|e| {
                let p = e.path();
                if p.is_dir() {
                    holds(&p, text)
                } else {
                    std::fs::read_to_string(&p).is_ok_and(|t| t.contains(text))
                }
            })
    }

    /// Icarus's own writes, each through every check it makes, reach the bench and are refused by it: clearing the
    /// codes (OBD-II's 04, and one module's 14) and starting an actuator test (its 10 03 first). The codes are all still
    /// there afterwards.
    #[test]
    fn icarus_clears_and_tests_are_refused_and_the_codes_stay() {
        let profiles = crate::vehicles::builtin();
        let mut e = on("sim:bench");
        e.take_sent();
        let sent_it =
            |e: &mut Elm, req: &[u8]| e.take_sent().iter().any(|(_, _, r)| r.starts_with(req));
        let why = crate::clear::clear_obd(&mut e).unwrap_err();
        assert!(
            sent_it(&mut e, &[0x04]),
            "the clear was sent, and refused: {why}"
        );
        let why = crate::clear::clear_module(
            &mut e,
            0x7E0,
            0x7E8,
            crate::uds::Dialect::Uds,
            &profiles,
            Some("toyota"),
        )
        .unwrap_err();
        assert!(
            sent_it(&mut e, &[0x14, 0xFF, 0xFF, 0xFF]),
            "the clear was sent, and refused: {why}"
        );
        let fan = crate::sim::tests()
            .into_iter()
            .find(|t| t.module == 0x7E0)
            .unwrap();
        let why = crate::actuator::start(&mut e, &fan, 1.0)
            .map(|_| ())
            .unwrap_err();
        let sent = e.take_sent();
        assert!(
            sent.iter()
                .any(|(_, _, req)| req.starts_with(&[0x10, 0x03])),
            "the session was asked for, and refused: {why}; {sent:?}"
        );
        assert!(
            !sent.iter().any(|(_, _, req)| req.first() == Some(&0x2F)),
            "no output control after the refusal"
        );
        let stored = j1979::dtcs(&mut e, j1979::DtcKind::Stored).unwrap();
        assert_eq!(stored[0].2, ["P0113", "P0118", "P0335"]);
        let own = crate::uds::module_dtcs(&mut e, 0x7E0, 0x7E8)
            .unwrap()
            .unwrap()
            .codes;
        assert_eq!(own.len(), 4);
    }

    /// A bus watch on the bench shows the engine computer's own message alone (at 0 rpm: no engine turns): no other
    /// module, and no other tool's requests and answers, which would have taught the learner a test and settings of
    /// modules that are not there. In the vehicle variant the other modules talk as on `sim`, but nothing talks to the
    /// bench's addresses: it answers no write.
    #[test]
    fn a_bus_watch_on_the_bench_shows_the_engine_computer_alone() {
        let bench = SimCar::bench(Bench::default());
        let lines: Vec<String> = (0..800).flat_map(|t| bench.bus_tick(t)).collect();
        assert_eq!(lines.len(), 800);
        assert!(
            lines.iter().all(|l| l == "2C4 00 00 00 1C 00 00 00 00"),
            "{lines:?}"
        );
        let vehicle = SimCar::bench(Bench {
            variant: Variant::Vehicle,
            ..Bench::default()
        });
        let lines: Vec<String> = (0..800).flat_map(|t| vehicle.bus_tick(t)).collect();
        assert!(!lines.iter().any(|l| l.starts_with("7E")), "{lines:?}");
        assert!(lines
            .iter()
            .filter(|l| l.starts_with("2C4"))
            .all(|l| l.starts_with("2C4 00 00 ")));
        assert!(
            lines.iter().any(|l| l.starts_with("7C0")),
            "the cluster's other tool still talks"
        );
    }

    /// The special case of the donor VIN in `garage::storable` holds only while no VIN the bench can give passes it:
    /// every VIN it can be set to reads as none or as one `storable` refuses.
    #[test]
    fn no_vin_the_bench_gives_names_a_vehicle() {
        for vin in [Vin::Donor, Vin::Blank, Vin::Unprintable] {
            let mut e = elm(Bench {
                vin,
                ..Bench::default()
            });
            let read = j1979::vin(&mut e).unwrap();
            assert!(
                read.as_deref().is_none_or(|v| !crate::garage::storable(v)),
                "{vin:?}: {read:?}"
            );
            let raw = String::from_utf8_lossy(
                &BenchEcu::new(Bench {
                    vin,
                    ..Bench::default()
                })
                .vin(),
            )
            .into_owned();
            assert!(!crate::garage::storable(&raw), "{vin:?}");
        }
    }
}
