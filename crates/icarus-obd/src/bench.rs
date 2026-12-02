//! `icarus bench check` (ICA-193): a look at a spare engine computer on a bench harness before any work on it, read-only
//! by construction. What makes it so, each in code here:
//!
//! - **Its own allow-list** (`allowed`), on top of `uds::check_read_only` and `lock::changes_vehicle`: service 01's
//!   support bit maps and PIDs 01, 0C, 0D and 42; the codes (03, 07, 0A); service 09's 00, 02, 04, 06 and 0A; tester
//!   present (3E 00 and 3E 01, `uds::present`'s presence check); and the identity reads (22 with an identifier of
//!   `uds::IDENTITY`). Nothing else, and only to the addresses the check asks (`ASKED`).
//! - **A floor of its own** (`BenchLink`): every request `lock::changes_vehicle` names is refused before the allow-list
//!   is even asked, whatever `read-only.toml` says and whatever VIN the ECM gives (a donor's, a blank one). It sits on
//!   top of ICA-192's session floor, which the command holds as well; neither is ever lifted.
//! - **The adapter** (`target`): named with `--adapter` on the line, a cable Linux puts on USB (`Target::wired_on`).
//!   ICARUS_ADAPTER and the remembered adapter are never asked; Bluetooth and Wi-Fi are refused by kind, and a pty or a
//!   symlink to an `rfcomm` port by where it leads, before anything is opened.
//! - **The protocol** tried (`Elm::bench_protocol`: `ATTP6`, never `ATSP6`, which the ELM327 data sheet says writes the
//!   adapter's stored protocol at once; with the adapter's memory function on, a tried protocol found valid is stored
//!   too, and Icarus leaves that setting as it is), and the adapter must say 6 (`ATDPN`), checked once after the serial
//!   speed is found: a refusal ends the check.
//! - **My confirmations** (`Answers`), typed, never assumed: the ECM's BOOT pin unconnected, the harness checked against
//!   the service information, the bench supply's current limit, the vehicle's own port empty and every Bluetooth adapter
//!   off, and the ECM out of any vehicle.
//! - **The supply** (`supply`): about ten fresh `ATRV` readings, a second apart, inside a window and steady (my limits;
//!   Icarus's defaults, `Limits::default`, come from no source).
//! - **A bench, not a vehicle**: none of a vehicle's other modules (`VEHICLE_ONLY`) may answer; the first that does
//!   ends the check with nothing more sent. A Sub CPU answering (7E9, 709) is recorded.
//!
//! What it reads is kept as a `Baseline`: every calibration ID and CVN (Main and Sub CPU), the VIN masked, the identity
//! reads, engine speed and road speed (both must be 0), PID 42 beside the adapter's reading, the codes and monitors
//! (never cleared) and, for information, this computer's own power (`laptop_power_in`).

use crate::elm::{Answer, ObdError, Protocol};
use crate::j1979::{self, DtcKind};
use crate::link::{Bus, Link, Reach, StandIn};
use crate::port::{Computer, Target};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::Duration;

/// Where a vehicle's other modules answer and a bench ECM's harness has nothing: request IDs of other modules (7B0,
/// 780, 7C0, 7C4). Any of them answering means the ECM is in a vehicle. Toyota's gateway (750) is not asked: it answers
/// only a request carrying a module's address byte, which the check never sends (`BenchLink` refuses one), so a plain
/// presence check there would always be silent and prove nothing.
pub const VEHICLE_ONLY: [u32; 4] = [0x7B0, 0x780, 0x7C0, 0x7C4];

/// The engine computer's Main CPU: request ID and answer ID.
const MAIN: (u32, u32) = (0x7E0, 0x7E8);

/// Where a Sub CPU answers, when the ECM has one: OBD-II's second engine address and the maker's own beside it.
const SUB: [(u32, u32); 2] = [(0x7E1, 0x7E9), (0x701, 0x709)];

/// The request IDs the check sends to one module at: the engine computer's and the presence checks'.
pub const ASKED: [u32; 7] = [0x7E0, 0x7E1, 0x701, 0x7B0, 0x780, 0x7C0, 0x7C4];

/// Whether `data` is a request the bench check may send: on its own list (see the module's notes), and a read by
/// both of Icarus's other checks (`uds::check_read_only`, `lock::changes_vehicle`).
pub fn allowed(data: &[u8]) -> bool {
    let listed = match data {
        [0x01, pid] => matches!(
            pid,
            0x00 | 0x20 | 0x40 | 0x60 | 0x80 | 0xA0 | 0xC0 | 0xE0 | 0x01 | 0x0C | 0x0D | 0x42
        ),
        [0x03] | [0x07] | [0x0A] => true,
        [0x09, info] => matches!(info, 0x00 | 0x02 | 0x04 | 0x06 | 0x0A),
        [0x3E, 0x00 | 0x01] => true,
        [0x22, hi, lo] => crate::uds::IDENTITY
            .iter()
            .any(|(d, _)| *d == u16::from_be_bytes([*hi, *lo])),
        _ => false,
    };
    listed && crate::uds::check_read_only(data).is_ok() && !crate::lock::changes_vehicle(data)
}

fn hex(data: &[u8]) -> String {
    data.iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The link a bench check speaks through: every request is put to the floor (`lock::changes_vehicle`, whatever else
/// says), the allow-list (`allowed`) and the addresses it asks (`ASKED`) before it reaches the link under it, and a
/// refused one is never sent. Nothing under it is handed out.
pub struct BenchLink {
    inner: Box<dyn Link>,
    sent: Vec<(Option<u32>, Vec<u8>)>,
}

impl BenchLink {
    pub fn new(inner: Box<dyn Link>) -> BenchLink {
        BenchLink {
            inner,
            sent: Vec::new(),
        }
    }

    /// Every request let through so far: (request ID, None for OBD-II's broadcast; the bytes).
    pub fn sent(&self) -> &[(Option<u32>, Vec<u8>)] {
        &self.sent
    }

    fn pass(&mut self, tx: Option<u32>, data: &[u8]) -> Result<(), ObdError> {
        // the floor, asked first: nothing that changes an ECM goes, whatever the Read-Only list says and whatever VIN
        // the ECM gives
        if crate::lock::changes_vehicle(data) {
            return Err(ObdError::ReadOnly(format!(
                "bench check: {} would change the ECM: refused, nothing sent",
                hex(data)
            )));
        }
        if !allowed(data) {
            return Err(ObdError::ReadOnly(format!(
                "bench check: {} is not one of the bench check's reads: refused, nothing sent",
                hex(data)
            )));
        }
        if let Some(tx) = tx.filter(|t| !ASKED.contains(t)) {
            return Err(ObdError::ReadOnly(format!(
                "bench check: {tx:03X} is not an address the bench check asks: refused, nothing sent"
            )));
        }
        self.sent.push((tx, data.to_vec()));
        Ok(())
    }
}

impl Link for BenchLink {
    fn request(&mut self, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        self.pass(None, data)?;
        self.inner.request(data)
    }
    fn request_counted(&mut self, data: &[u8], frames: usize) -> Result<Vec<Answer>, ObdError> {
        self.pass(None, data)?;
        self.inner.request_counted(data, frames)
    }
    fn take_asked_again(&mut self) -> usize {
        self.inner.take_asked_again()
    }
    fn request_to(&mut self, tx: u32, rx: u32, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        self.pass(Some(tx), data)?;
        self.inner.request_to(tx, rx, data)
    }
    fn probe(&mut self, tx: u32, rx: u32, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        self.pass(Some(tx), data)?;
        self.inner.probe(tx, rx, data)
    }
    fn protocol(&self) -> Protocol {
        self.inner.protocol()
    }
    fn adapter(&self) -> String {
        self.inner.adapter()
    }
    fn voltage(&mut self) -> Option<f64> {
        self.inner.voltage()
    }
    fn wired(&self) -> bool {
        self.inner.wired()
    }
    fn stand_in(&self) -> Option<StandIn> {
        self.inner.stand_in()
    }
    /// Normal addressing only: the check asks no module behind a gateway.
    fn set_ext(&mut self, ext: Option<u8>) -> Result<(), ObdError> {
        match ext {
            None => self.inner.set_ext(None),
            Some(_) => Err(ObdError::ReadOnly(
                "bench check: no module behind a gateway is asked".into(),
            )),
        }
    }
    fn reach(&self) -> Reach {
        self.inner.reach()
    }
    /// The main bus only.
    fn set_bus(&mut self, bus: Bus) -> Result<(), ObdError> {
        match bus {
            Bus::Main => self.inner.set_bus(Bus::Main),
            Bus::MsCan => Err(ObdError::ReadOnly("bench check: the main bus only".into())),
        }
    }
    fn take_dropped(&mut self) -> Vec<String> {
        self.inner.take_dropped()
    }
}

/// Why the adapter named for a bench check (`--adapter`, `spec`; None when not given) is refused, read from `pc` and
/// before anything is opened; else what it names. ICARUS_ADAPTER and the remembered adapter are never asked: the person
/// names the cable each time. Bluetooth and Wi-Fi are refused by kind, a serial port that `pc` does not put on USB (a
/// pty, a symlink to an `rfcomm` port, a built-in port) by where it leads, and every link but an ELM327 or STN adapter
/// (or the simulated one) by kind.
pub fn target(spec: Option<&str>, pc: &dyn Computer) -> Result<Target, String> {
    let spec = spec.map(str::trim).filter(|s| !s.is_empty()).ok_or(
        "the bench check needs the adapter named on the line: --adapter /dev/serial/by-id/... (a cable on USB). \
         ICARUS_ADAPTER and the remembered adapter are not used for it",
    )?;
    let t = Target::parse(spec)?;
    match &t {
        Target::Bluetooth { .. } | Target::Tcp(_) => Err(format!(
            "{spec}: Bluetooth and Wi-Fi are never used on a bench ECM (a dropped link mid-session is how a module is \
             left half-done); a cable on USB is"
        )),
        Target::Serial { .. } if !t.wired_on(pc) => Err(format!(
            "{spec}: not a cable Linux puts on USB (a pty, a Bluetooth rfcomm port or a link to one, a built-in serial \
             port): refused before anything was opened"
        )),
        Target::Serial { .. } | Target::Sim { .. } | Target::SimBench(_) => Ok(t),
        _ => Err(format!(
            "{spec}: the bench check speaks to an ELM327 or STN adapter on a USB cable (or the simulated one, sim:bench)"
        )),
    }
}

/// Opens the adapter `target` (from `target`) for the check: `Elm::bench`, so protocol 6 is only tried and the adapter
/// must say it is on it, behind a `BenchLink`. A note says how a serial adapter's speed was found, when it was not the
/// one given.
pub fn connect(target: &Target) -> Result<(BenchLink, Option<String>), String> {
    let (elm, note) = crate::elm::bench_target(target)?;
    Ok((BenchLink::new(Box::new(elm)), note))
}

/// The supply's limits: the window every reading must be inside and the most the readings may spread, in volts, and how
/// many readings a second apart.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    pub low: f64,
    pub high: f64,
    pub spread: f64,
    pub samples: usize,
    pub every: Duration,
}

impl Default for Limits {
    /// 12.5 to 14.5 V, spreading under 0.2 V, ten readings a second apart: Icarus's own defaults, from no source; I
    /// set mine with `--volts` and `--spread`.
    fn default() -> Self {
        Limits {
            low: 12.5,
            high: 14.5,
            spread: 0.2,
            samples: 10,
            every: Duration::from_secs(1),
        }
    }
}

impl Limits {
    /// `--volts LOW-HIGH` and `--spread V`, each the default when not given: a window inside 6 to 18 V with its low end
    /// below its high end, and a spread above 0 and under 2 V.
    pub fn parse(volts: Option<&str>, spread: Option<&str>) -> Result<Limits, String> {
        let mut l = Limits::default();
        if let Some(v) = volts {
            let (lo, hi) = v
                .split_once('-')
                .and_then(|(a, b)| Some((a.trim().parse().ok()?, b.trim().parse().ok()?)))
                .ok_or("--volts is a window in volts, LOW-HIGH (12.5-14.5)")?;
            if !(6.0..=18.0).contains(&lo) || !(6.0..=18.0).contains(&hi) || lo >= hi {
                return Err(
                    "--volts: a window inside 6 to 18 V, its low end below its high end".into(),
                );
            }
            (l.low, l.high) = (lo, hi);
        }
        if let Some(s) = spread {
            l.spread = s
                .trim()
                .parse()
                .ok()
                .filter(|s: &f64| *s > 0.0 && *s < 2.0)
                .ok_or(
                    "--spread: the most the readings may spread, in volts, above 0 and under 2",
                )?;
        }
        Ok(l)
    }

    /// The limits in words, saying whether they are Icarus's defaults.
    pub fn words(&self) -> String {
        let d = Limits::default();
        let own = (self.low, self.high, self.spread) == (d.low, d.high, d.spread);
        format!(
            "{:.1}-{:.1} V, spreading under {:.2} V{}",
            self.low,
            self.high,
            self.spread,
            if own {
                " (Icarus's defaults, from no source: --volts and --spread set mine)"
            } else {
                ""
            }
        )
    }
}

/// How the check waits between two supply readings: the clock is the caller's, so a test counts the waits instead of
/// sleeping.
pub trait Wait {
    fn wait(&mut self, d: Duration);
}

/// Waiting on this computer's clock; a test build of the command (the `test-home` feature) does not sleep, so its
/// tests run the check on the simulated bench without waiting out its ten seconds.
pub struct Sleep;

impl Wait for Sleep {
    fn wait(&mut self, d: Duration) {
        if !crate::test_home_active() {
            std::thread::sleep(d)
        }
    }
}

/// What I confirm before the check, each typed (`Answers::ask`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Answers {
    pub boot_pin_unconnected: bool,
    pub harness_checked: bool,
    /// The bench supply's current limit, in amps.
    pub current_limit_amps: f64,
    pub port_empty_bluetooth_off: bool,
    pub out_of_any_vehicle: bool,
    /// The part number printed on the ECM's label, as I read it.
    pub label_part_number: String,
    /// A multimeter's reading at the ECM's supply, for comparing with the adapter's.
    #[serde(default)]
    pub meter_volts: Option<f64>,
    /// The current the supply shows with the ECM powered, in amps.
    #[serde(default)]
    pub current_draw_amps: Option<f64>,
}

/// Whether the confirmations may be asked: only of a person at a terminal (`terminal`: the command's input is one).
/// Answers piped in from a file or a script are refused, so no unattended run can say yes for me; the command's own
/// tests, which type them into a test build, are the one exception, and they are made by the command, not here.
pub fn attended(terminal: bool) -> Result<(), String> {
    if terminal {
        Ok(())
    } else {
        Err(
            "the bench check asks its questions of a person at a terminal: its input is not one (piped or from a \
             file), so it is not made. Run it in a terminal and type the answers"
                .into(),
        )
    }
}

/// The questions that must be answered "yes", each with its part in `Answers`.
const YES: [&str; 4] = [
    "Is the ECM's BOOT pin unconnected (nothing wired to it)?",
    "Was the bench harness checked pin by pin against the service information's pinout?",
    "Is the vehicle's own OBD port empty, and every Bluetooth OBD adapter switched off?",
    "Is this ECM out of any vehicle, on a bench harness only?",
];

impl Answers {
    /// Asks each question on `out` and reads the typed answer from `input`, a line each: the four confirmations must
    /// each be typed "yes" (nothing else counts, and nothing is assumed: an empty line or the end of the input refuses
    /// the check), the current limit a number of amps, the label's part number some text; the meter's reading and the
    /// current draw may be left empty.
    pub fn ask(
        input: &mut dyn std::io::BufRead,
        out: &mut dyn std::io::Write,
    ) -> Result<Answers, String> {
        let mut line = |q: &str| -> Result<String, String> {
            let _ = write!(out, "{q} ");
            let _ = out.flush();
            let mut s = String::new();
            match input.read_line(&mut s) {
                Ok(0) => Err(format!("no answer to {q:?}: the bench check is not made")),
                Ok(_) => Ok(s.trim().to_string()),
                Err(e) => Err(format!("{q:?}: {e}")),
            }
        };
        let yes = |a: &str| a.eq_ignore_ascii_case("yes");
        let mut confirmed = [false; 4];
        for (i, q) in YES.iter().enumerate() {
            let a = line(&format!("{q} Type yes:"))?;
            if !yes(&a) {
                return Err(format!(
                    "{q} answered {a:?}, not \"yes\": the bench check is not made"
                ));
            }
            confirmed[i] = true;
        }
        let amps = |a: &str, what: &str| -> Result<Option<f64>, String> {
            if a.is_empty() {
                return Ok(None);
            }
            a.trim_end_matches(['A', 'a'])
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|x| *x > 0.0 && *x <= 30.0)
                .map(Some)
                .ok_or(format!(
                    "{what}: {a:?} is not a number of amps (above 0, at most 30)"
                ))
        };
        let limit = line("The bench supply's current limit, in amps:")?;
        let current_limit_amps = amps(&limit, "the current limit")?
            .ok_or("the bench supply's current limit is needed: the bench check is not made")?;
        let label_part_number = line("The part number on the ECM's label, as printed:")?;
        if label_part_number.is_empty() {
            return Err(
                "the label's part number is needed (type \"unreadable\" when it cannot be read)"
                    .into(),
            );
        }
        let meter = line("A multimeter's reading at the ECM's supply, in volts (Enter to skip):")?;
        let meter_volts = if meter.is_empty() {
            None
        } else {
            Some(
                meter
                    .trim_end_matches(['V', 'v'])
                    .trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|v| (0.0..=30.0).contains(v))
                    .ok_or(format!("{meter:?} is not a reading in volts"))?,
            )
        };
        let draw = line("The current the supply shows now, in amps (Enter to skip):")?;
        Ok(Answers {
            boot_pin_unconnected: confirmed[0],
            harness_checked: confirmed[1],
            current_limit_amps,
            port_empty_bluetooth_off: confirmed[2],
            out_of_any_vehicle: confirmed[3],
            label_part_number,
            meter_volts,
            current_draw_amps: amps(&draw, "the current draw")?,
        })
    }

    /// Why the check may not go on with these answers: a confirmation not given.
    pub fn confirmed(&self) -> Result<(), String> {
        let given = [
            self.boot_pin_unconnected,
            self.harness_checked,
            self.port_empty_bluetooth_off,
            self.out_of_any_vehicle,
        ];
        match YES.iter().zip(given).find(|(_, g)| !g) {
            Some((q, _)) => Err(format!("not confirmed: {q}")),
            None if self.current_limit_amps <= 0.0 => {
                Err("the bench supply's current limit was not given".into())
            }
            None => Ok(()),
        }
    }
}

/// The supply as the adapter measured it (`ATRV`), with the limits it was judged by.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Supply {
    pub samples: Vec<f64>,
    pub low: f64,
    pub high: f64,
    pub spread_limit: f64,
    /// The control module's own supply reading (PID 42), when it gave one.
    #[serde(default)]
    pub pid42: Option<f64>,
}

impl Supply {
    pub fn mean(&self) -> f64 {
        self.samples.iter().sum::<f64>() / self.samples.len().max(1) as f64
    }
    /// The highest reading less the lowest.
    pub fn spread(&self) -> f64 {
        let max = self.samples.iter().cloned().fold(f64::MIN, f64::max);
        let min = self.samples.iter().cloned().fold(f64::MAX, f64::min);
        if self.samples.is_empty() {
            0.0
        } else {
            max - min
        }
    }
}

/// The supply measured `limits.samples` times, `limits.every` apart on `wait`'s clock, each a fresh `ATRV`, and judged:
/// a reading that does not come is a failure (never the one taken at the connect in its place), as is one outside the
/// window or readings that spread as far as the limit.
pub fn supply(link: &mut dyn Link, limits: &Limits, wait: &mut dyn Wait) -> Result<Supply, String> {
    let mut samples = Vec::with_capacity(limits.samples);
    for n in 0..limits.samples {
        if n > 0 {
            wait.wait(limits.every);
        }
        let v = link.voltage().ok_or(format!(
            "supply: reading {} of {} gave no number (ATRV): the supply cannot be judged, so the check goes no further",
            n + 1,
            limits.samples
        ))?;
        samples.push(v);
    }
    let s = Supply {
        samples,
        low: limits.low,
        high: limits.high,
        spread_limit: limits.spread,
        pid42: None,
    };
    if let Some(v) = s.samples.iter().find(|v| **v < s.low || **v > s.high) {
        return Err(format!(
            "supply: {v:.2} V is outside {:.1}-{:.1} V: set the bench supply (or --volts) before the check",
            s.low, s.high
        ));
    }
    if s.spread() >= s.spread_limit {
        return Err(format!(
            "supply: the readings spread {:.2} V (limit {:.2} V): not steady, so the check goes no further",
            s.spread(),
            s.spread_limit
        ));
    }
    Ok(s)
}

/// One OBD-II module as it answered: its answer ID, name (09 0A), calibration IDs (09 04), verification numbers
/// (09 06), the service 01 PIDs its bit maps offer (01 00, 20...) and the service 09 info types it offers (09 00), each
/// in hex.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Module {
    pub from: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub calibration_ids: Vec<String>,
    #[serde(default)]
    pub cvns: Vec<String>,
    #[serde(default)]
    pub pids: Vec<String>,
    #[serde(default)]
    pub info_types: Vec<String>,
}

/// The module in `modules` answering from `from`, added when it is not there yet.
fn module_at<'a>(modules: &'a mut Vec<Module>, from: &str) -> &'a mut Module {
    let i = match modules.iter().position(|m| m.from == from) {
        Some(i) => i,
        None => {
            modules.push(Module {
                from: from.to_string(),
                ..Module::default()
            });
            modules.len() - 1
        }
    };
    &mut modules[i]
}

/// One identity value read with 22 (`uds::IDENTITY`), the VIN's masked.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Identity {
    pub at: String,
    pub what: String,
    pub value: String,
}

/// The trouble codes read, each "P0113 (7E8)": recorded, never cleared.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Codes {
    #[serde(default)]
    pub stored: Vec<String>,
    #[serde(default)]
    pub pending: Vec<String>,
    #[serde(default)]
    pub permanent: Vec<String>,
}

/// A module's monitors (01 01).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Monitor {
    pub from: String,
    pub light_on: bool,
    pub codes: u8,
    #[serde(default)]
    pub complete: Vec<String>,
    #[serde(default)]
    pub incomplete: Vec<String>,
}

/// This computer's own power, for information: on its charger, and its battery's charge.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Laptop {
    #[serde(default)]
    pub on_ac: Option<bool>,
    #[serde(default)]
    pub battery_percent: Option<u8>,
}

/// What a bench check read and was told.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Baseline {
    /// The adapter's own name (`ATI`, `STI`): no address of it.
    pub adapter: String,
    pub answers: Answers,
    pub supply: Supply,
    /// The answer IDs a Sub CPU answered from (7E9, 709).
    #[serde(default)]
    pub sub_cpu: Vec<String>,
    /// The VIN the ECM gives (09 02), its serial number masked (`vin::masked`).
    #[serde(default)]
    pub vin_masked: Option<String>,
    #[serde(default)]
    pub modules: Vec<Module>,
    #[serde(default)]
    pub identity: Vec<Identity>,
    pub rpm: f64,
    pub speed_mph: f64,
    #[serde(default)]
    pub codes: Codes,
    #[serde(default)]
    pub monitors: Vec<Monitor>,
    #[serde(default)]
    pub laptop: Laptop,
}

/// The check itself, on a link opened with `connect` and confirmations already typed (`Answers`): the supply, that it
/// is a bench, then the reads (see the module's notes). The first thing wrong ends it with why; what was read until
/// then is not kept. `say` is told each step as it goes; `power` is this computer's `/sys/class/power_supply`
/// (`power_folder`), None to leave it unread.
pub fn run(
    link: &mut BenchLink,
    answers: &Answers,
    limits: &Limits,
    wait: &mut dyn Wait,
    power: Option<&Path>,
    say: &mut dyn FnMut(String),
) -> Result<Baseline, String> {
    answers.confirmed()?;
    if link.protocol() != Protocol::Can11At500 {
        return Err("the adapter is not on protocol 6 (CAN, 11-bit, 500 kbit/s)".into());
    }
    let e = |x: ObdError| x.to_string();
    say(format!(
        "supply: {} readings, {} s apart ({})",
        limits.samples,
        limits.every.as_secs_f64(),
        limits.words()
    ));
    let mut supply = supply(link, limits, wait)?;
    say(format!(
        "supply: {:.2} V on average, spreading {:.2} V",
        supply.mean(),
        supply.spread()
    ));
    // a bench, not a vehicle: the first of a vehicle's other modules that answers ends the check, nothing more sent
    for tx in VEHICLE_ONLY {
        if crate::uds::present(link, tx, tx + 8).map_err(e)? {
            return Err(format!(
                "this is a vehicle, not a bench: a module answered at {tx:03X}, where a bench harness has none. The \
                 check sends nothing more"
            ));
        }
    }
    if !crate::uds::present(link, MAIN.0, MAIN.1).map_err(e)? {
        return Err(format!(
            "the engine computer did not answer at {:03X}: check the harness's power, ground and CAN pins",
            MAIN.0
        ));
    }
    let mut sub_cpu = Vec::new();
    for (tx, rx) in SUB {
        if crate::uds::present(link, tx, rx).map_err(e)? {
            sub_cpu.push(format!("{rx:03X}"));
        }
    }
    say("a bench: none of a vehicle's other modules answered".into());
    let supported = j1979::supported(link).map_err(e)?;
    let vin_masked = j1979::vin(link).map_err(e)?.map(|v| crate::vin::masked(&v));
    let names = j1979::ecu_names(link).map_err(e)?;
    let cals = j1979::calibration_ids(link).map_err(e)?;
    let cvns = j1979::cvns(link).map_err(e)?;
    let info = j1979::info_types(link).map_err(e)?;
    let mut modules: Vec<Module> = Vec::new();
    let hex = |l: &[u8]| l.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>();
    for (from, _, pids) in &supported {
        module_at(&mut modules, from).pids = hex(pids);
    }
    for (from, _, ids) in &cals {
        module_at(&mut modules, from)
            .calibration_ids
            .extend(ids.iter().cloned());
    }
    for (from, c) in &cvns {
        module_at(&mut modules, from).cvns.extend(c.iter().cloned());
    }
    for (from, _, n) in &names {
        if let Some(n) = n.first() {
            module_at(&mut modules, from).name = n.clone();
        }
    }
    for (from, _, types) in &info {
        module_at(&mut modules, from).info_types = hex(types);
    }
    modules.sort_by(|a, b| a.from.cmp(&b.from));
    for m in modules.iter().filter(|m| m.from != "7E8") {
        if !sub_cpu.contains(&m.from) {
            sub_cpu.push(m.from.clone());
        }
    }
    sub_cpu.sort();
    // the identity reads of each CPU there, the VIN's masked
    let mut identity = Vec::new();
    let subs = SUB
        .iter()
        .filter(|(_, rx)| sub_cpu.contains(&format!("{rx:03X}")));
    for (tx, rx) in std::iter::once(&MAIN).chain(subs) {
        let (values, _) = crate::uds::module_identity_notes(link, *tx, *rx).map_err(e)?;
        for (what, value) in values {
            identity.push(Identity {
                at: format!("{tx:03X}"),
                what: what.to_string(),
                value: if crate::uds::is_vin_name(what) {
                    crate::vin::masked(&value)
                } else {
                    value
                },
            });
        }
    }
    // standing still: engine speed and road speed 0 from every CPU that gives them
    let still = |l: &mut BenchLink, pid: u8, what: &str| -> Result<f64, String> {
        let r = j1979::read(l, pid).map_err(e)?;
        match r.iter().find(|r| r.value != 0.0) {
            _ if r.is_empty() => Err(format!("{what} (01 {pid:02X}) did not read")),
            Some(x) => Err(format!(
                "{what} reads {} from {}: an ECM on a bench reads 0, so the check goes no further",
                x.value, x.from
            )),
            None => Ok(0.0),
        }
    };
    let rpm = still(link, 0x0C, "engine speed")?;
    let speed_mph = still(link, 0x0D, "road speed")?;
    supply.pid42 = j1979::read(link, 0x42)
        .map_err(e)?
        .into_iter()
        .find(|r| r.from == "7E8")
        .map(|r| r.value);
    let listed = |l: &mut BenchLink, kind: DtcKind| -> Result<Vec<String>, String> {
        Ok(j1979::dtcs(l, kind)
            .map_err(e)?
            .into_iter()
            .flat_map(|(from, _, codes)| codes.into_iter().map(move |c| format!("{c} ({from})")))
            .collect())
    };
    let codes = Codes {
        stored: listed(link, DtcKind::Stored)?,
        pending: listed(link, DtcKind::Pending)?,
        permanent: listed(link, DtcKind::Permanent)?,
    };
    let monitors = link
        .request(&[0x01, 0x01])
        .map_err(e)?
        .iter()
        .filter(|a| a.data.len() >= 6 && a.data[..2] == [0x41, 0x01])
        .filter_map(|a| {
            j1979::monitors(&a.data[2..]).map(|m| Monitor {
                from: a.from.clone(),
                light_on: m.mil,
                codes: m.codes,
                complete: m
                    .tests
                    .iter()
                    .filter(|t| t.1)
                    .map(|t| t.0.to_string())
                    .collect(),
                incomplete: m
                    .tests
                    .iter()
                    .filter(|t| !t.1)
                    .map(|t| t.0.to_string())
                    .collect(),
            })
        })
        .collect();
    Ok(Baseline {
        adapter: link.adapter(),
        answers: answers.clone(),
        supply,
        sub_cpu,
        vin_masked,
        modules,
        identity,
        rpm,
        speed_mph,
        codes,
        monitors,
        laptop: power.map(laptop_power_in).unwrap_or_default(),
    })
}

impl Baseline {
    /// The baseline as the check shows it, in US units.
    pub fn lines(&self) -> Vec<String> {
        let a = &self.answers;
        let s = &self.supply;
        let mut out = vec![
            format!("Adapter:          {}", self.adapter),
            format!("Label part no.:   {}", a.label_part_number),
            format!(
                "Supply:           {:.2} V on average ({} readings, {:.2}-{:.2} V, spread {:.2} V; window {:.1}-{:.1} V, \
                 spread under {:.2} V)",
                s.mean(),
                s.samples.len(),
                s.samples.iter().cloned().fold(f64::MAX, f64::min),
                s.samples.iter().cloned().fold(f64::MIN, f64::max),
                s.spread(),
                s.low,
                s.high,
                s.spread_limit
            ),
        ];
        if let Some(m) = a.meter_volts {
            out.push(format!(
                "Meter:            {m:.2} V typed in; the adapter's average is {:+.2} V from it",
                s.mean() - m
            ));
        }
        if let Some(p) = s.pid42 {
            out.push(format!(
                "Module supply:    {p:.2} V (PID 42); the adapter's average is {:+.2} V from it",
                s.mean() - p
            ));
        }
        out.push(format!(
            "Current:          limit {:.2} A{}",
            a.current_limit_amps,
            a.current_draw_amps
                .map(|d| format!(", drawing {d:.2} A as typed in"))
                .unwrap_or_default()
        ));
        out.push(format!(
            "VIN:              {}",
            self.vin_masked.as_deref().unwrap_or("(not given)")
        ));
        out.push(format!(
            "Sub CPU:          {}",
            if self.sub_cpu.is_empty() {
                "none answered".to_string()
            } else {
                format!("answering from {}", self.sub_cpu.join(", "))
            }
        ));
        for m in &self.modules {
            out.push(format!(
                "Module {}:       {}",
                m.from,
                if m.name.is_empty() {
                    "(no name)"
                } else {
                    &m.name
                }
            ));
            out.push(format!(
                "  calibration:    {}",
                m.calibration_ids.join(", ")
            ));
            out.push(format!("  CVN:            {}", m.cvns.join(", ")));
            out.push(format!("  PIDs offered:   {}", m.pids.join(" ")));
            out.push(format!("  info types:     {}", m.info_types.join(" ")));
        }
        for i in &self.identity {
            out.push(format!("Identity {}:     {}: {}", i.at, i.what, i.value));
        }
        out.push(format!(
            "Standing still:   {:.0} rpm, {:.0} mph",
            self.rpm, self.speed_mph
        ));
        let c = &self.codes;
        for (what, list) in [
            ("Stored codes", &c.stored),
            ("Pending codes", &c.pending),
            ("Permanent codes", &c.permanent),
        ] {
            out.push(format!(
                "{:<18}{}",
                format!("{what}:"),
                if list.is_empty() {
                    "none".to_string()
                } else {
                    list.join(", ")
                }
            ));
        }
        for m in &self.monitors {
            out.push(format!(
                "Monitors {}:     check-engine light {}, {} code(s); complete: {}; not complete: {}",
                m.from,
                if m.light_on { "on" } else { "off" },
                m.codes,
                if m.complete.is_empty() { "none".into() } else { m.complete.join(", ") },
                if m.incomplete.is_empty() { "none".into() } else { m.incomplete.join(", ") }
            ));
        }
        let l = &self.laptop;
        out.push(format!(
            "This computer:    {}, battery {} (for information)",
            match l.on_ac {
                Some(true) => "on its charger",
                Some(false) => "on its battery",
                None => "charger not read",
            },
            l.battery_percent
                .map(|p| format!("{p} %"))
                .unwrap_or_else(|| "not read".into())
        ));
        out.push("Codes and monitors are recorded, never cleared.".into());
        out
    }
}

/// This computer's power as the kernel's power-supply class in `dir` gives it (`/sys/class/power_supply`, or a tree
/// a test makes up): on its charger when any mains or USB supply there is online, and the first battery's charge.
/// What is not there is not read.
pub fn laptop_power_in(dir: &Path) -> Laptop {
    let mut supplies: Vec<std::path::PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .collect();
    supplies.sort();
    let read = |p: &Path, f: &str| {
        std::fs::read_to_string(p.join(f))
            .ok()
            .map(|t| t.trim().to_string())
    };
    let mut out = Laptop::default();
    for s in &supplies {
        match read(s, "type").as_deref() {
            Some("Mains" | "USB") => {
                if let Some(o) = read(s, "online") {
                    out.on_ac = Some(out.on_ac.unwrap_or(false) || o == "1");
                }
            }
            Some("Battery") if out.battery_percent.is_none() => {
                out.battery_percent = read(s, "capacity")
                    .and_then(|c| c.parse().ok())
                    .filter(|c| *c <= 100);
            }
            _ => {}
        }
    }
    out
}

/// This computer's power-supply class, read for the check's information: never in a test build (which reads only
/// trees it makes up).
pub fn power_folder() -> Option<std::path::PathBuf> {
    (!crate::test_home_active()).then(|| std::path::PathBuf::from("/sys/class/power_supply"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::Elm;
    use crate::sim::SimCar;
    use crate::simecu::Bench;
    use std::sync::{Arc, Mutex};

    /// Waits counted, never slept.
    #[derive(Default)]
    struct Counted(Vec<Duration>);

    impl Wait for Counted {
        fn wait(&mut self, d: Duration) {
            self.0.push(d)
        }
    }

    fn answers() -> Answers {
        Answers {
            boot_pin_unconnected: true,
            harness_checked: true,
            current_limit_amps: 2.0,
            port_empty_bluetooth_off: true,
            out_of_any_vehicle: true,
            label_part_number: "BENCH-LABEL-0001".into(),
            meter_volts: Some(13.48),
            current_draw_amps: Some(0.35),
        }
    }

    type Log = Arc<Mutex<Vec<String>>>;

    /// The simulated bench (`options` as `sim:bench:` takes them) behind a `BenchLink`, with the log of every command
    /// that reached the simulated adapter.
    fn bench(options: &str) -> (BenchLink, Log) {
        let car = SimCar::bench(Bench::parse(options).unwrap());
        let (port, log) = crate::elm::tests::rigged(car, |_| None);
        let elm = Elm::bench(port).unwrap();
        (BenchLink::new(Box::new(elm)), log)
    }

    /// The requests that reached the adapter (commands of hex digits), as bytes.
    fn frames(log: &Log) -> Vec<Vec<u8>> {
        log.lock()
            .unwrap()
            .iter()
            .filter(|c| c.len() >= 2 && c.bytes().all(|b| b.is_ascii_hexdigit()))
            .map(|c| {
                (0..c.len() / 2 * 2)
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&c[i..i + 2], 16).unwrap())
                    .collect()
            })
            .collect()
    }

    fn check(options: &str) -> (Result<Baseline, String>, BenchLink, Log, Counted) {
        let (mut link, log) = bench(options);
        let mut wait = Counted::default();
        let r = run(
            &mut link,
            &answers(),
            &Limits::default(),
            &mut wait,
            None,
            &mut |_| {},
        );
        (r, link, log, wait)
    }

    /// The allow-list holds reads only: every request of one, two or three bytes (each service, each second byte, and
    /// 22 with every identifier) that it lets through is one `lock::changes_vehicle` and `uds::check_read_only` count as
    /// a read, and none of the services that change a module is on it in any form.
    #[test]
    fn the_allow_list_holds_reads_only() {
        let mut through = 0;
        for sid in 0..=255u8 {
            let mut each = vec![vec![sid]];
            each.extend((0..=255u8).map(|b| vec![sid, b]));
            if sid == 0x22 {
                each.extend((0..=0xFFFFu16).map(|d| vec![0x22, (d >> 8) as u8, d as u8]));
            }
            for data in each {
                if allowed(&data) {
                    through += 1;
                    assert!(!crate::lock::changes_vehicle(&data), "{data:02X?}");
                    assert!(crate::uds::check_read_only(&data).is_ok(), "{data:02X?}");
                }
            }
        }
        assert_eq!(through, 12 + 3 + 5 + 2 + crate::uds::IDENTITY.len());
        for sid in [
            0x04, 0x10, 0x11, 0x14, 0x23, 0x27, 0x28, 0x2E, 0x2F, 0x30, 0x31, 0x34, 0x35, 0x36,
            0x37, 0x3B, 0x3D, 0x85, 0xA8,
        ] {
            for data in [
                vec![sid],
                vec![sid, 0x00],
                vec![sid, 0x01],
                vec![sid, 0x03, 0x00, 0x00],
            ] {
                assert!(!allowed(&data), "{data:02X?}");
            }
        }
    }

    /// The default bench passes, and every request the whole check sent, at the adapter itself, is on the allow-list
    /// and a read by `lock::changes_vehicle`: no clear (04, 14) ever, and no protocol set but tried (no ATSP at all
    /// but ATSP0, of which there is none). The supply was read ten times, nine waits of a second apart on the test's
    /// clock. Both CPUs' calibration IDs and CVNs are in the baseline, the Sub CPU answering from 7E9 is recorded and
    /// passes, the VIN is masked, the codes are recorded, and engine and road speed read 0.
    #[test]
    fn the_default_bench_passes_with_reads_only() {
        let (r, link, log, wait) = check("");
        let b = r.unwrap();
        let sent = frames(&log);
        assert!(!sent.is_empty());
        for f in &sent {
            assert!(allowed(f) && !crate::lock::changes_vehicle(f), "{f:02X?}");
            assert!(!matches!(f.first(), Some(0x04 | 0x14)), "{f:02X?}");
        }
        assert_eq!(
            sent.len(),
            link.sent().len(),
            "the link let through all that went"
        );
        for c in log.lock().unwrap().iter() {
            assert!(!c.starts_with("ATSP") || c == "ATSP0", "{c}");
        }
        assert!(log.lock().unwrap().iter().any(|c| c == "ATTP6"));
        assert_eq!(b.supply.samples.len(), 10);
        assert_eq!(wait.0, vec![Duration::from_secs(1); 9]);
        assert_eq!(b.supply.pid42, Some(13.5));
        assert_eq!(b.sub_cpu, ["709", "7E9"]);
        let ids: Vec<&String> = b.modules.iter().flat_map(|m| &m.calibration_ids).collect();
        assert_eq!(
            ids,
            [crate::simecu::MAIN.id, crate::simecu::SUB.id],
            "both calibration IDs"
        );
        let cvns: Vec<&String> = b.modules.iter().flat_map(|m| &m.cvns).collect();
        assert_eq!(cvns, ["BE4C0001", "BE4C0002"]);
        // what the bit maps and 09 00 offered is kept, not thrown away
        assert_eq!(
            b.modules[0].pids,
            ["01", "0C", "0D", "1C", "20", "40", "42"]
        );
        assert_eq!(b.modules[1].pids, ["1C"]);
        assert_eq!(b.modules[0].info_types, ["02", "04", "06", "0A"]);
        assert_eq!(b.modules[1].info_types, ["04", "06", "0A"]);
        assert_eq!(b.vin_masked.as_deref(), Some("5TFICARUSBE******"));
        assert!(b
            .identity
            .iter()
            .all(|i| !i.value.contains(crate::simecu::DONOR_VIN)));
        assert_eq!(
            b.codes.stored,
            ["P0113 (7E8)", "P0118 (7E8)", "P0335 (7E8)"]
        );
        assert_eq!((b.rpm, b.speed_mph), (0.0, 0.0));
        assert!(b.monitors.iter().any(|m| m.from == "7E8" && m.light_on));
        let text = b.lines().join("\n");
        assert!(text.contains("BENCH-CAL-SUB01") && !text.contains(crate::simecu::DONOR_VIN));
    }

    /// Without a Sub CPU the Main CPU gives both calibrations, and no Sub CPU is recorded.
    #[test]
    fn without_a_sub_cpu_the_main_gives_both_calibrations() {
        let b = check("nosub").0.unwrap();
        assert!(b.sub_cpu.is_empty());
        assert_eq!(b.modules.len(), 1);
        assert_eq!(b.modules[0].calibration_ids.len(), 2);
    }

    /// The vehicle variant: the first of a vehicle's other modules that answers ends the check with "this is a vehicle,
    /// not a bench", and nothing is sent after that presence check.
    #[test]
    fn a_vehicle_is_refused_and_sent_nothing_more() {
        let (r, link, log, _) = check("vehicle");
        let why = r.unwrap_err();
        assert!(why.contains("this is a vehicle, not a bench"), "{why}");
        let sent = frames(&log);
        assert!(sent.iter().all(|f| f[0] == 0x3E), "{sent:02X?}");
        let last = link.sent().last().unwrap();
        assert_eq!(last.0, Some(VEHICLE_ONLY[0]));
        assert!(link.sent().iter().all(|s| s.0 == Some(VEHICLE_ONLY[0])));
    }

    /// The supply: a reading that does not come, one outside the window, and readings that spread as far as the limit
    /// each end the check before anything goes onto the bus.
    #[test]
    fn an_unreadable_out_of_window_or_unsteady_supply_fails() {
        for (options, said) in [
            ("volts=fail", "gave no number"),
            ("volts=high", "outside 12.5-14.5 V"),
            ("volts=sag", "outside 12.5-14.5 V"),
        ] {
            let (r, link, log, _) = check(options);
            let why = r.unwrap_err();
            assert!(why.contains(said), "{options}: {why}");
            assert!(
                frames(&log).is_empty() && link.sent().is_empty(),
                "{options}"
            );
        }
        // a window wide enough for the sagging supply: its readings spread too far
        let (mut link, log) = bench("volts=sag");
        let limits = Limits::parse(Some("8-15"), None).unwrap();
        let why = supply(&mut link, &limits, &mut Counted::default()).unwrap_err();
        assert!(why.contains("not steady"), "{why}");
        assert!(frames(&log).is_empty());
    }

    /// The adapter must take ATTP6 and then say protocol 6: a search's A6, another protocol or nothing at all is
    /// refused, as is an adapter that does not take ATTP6, with nothing sent onto the bus. On a serial port the refusal
    /// is a hard stop: the port is opened and the adapter reset once, at the speed that answered, and no other speed is
    /// tried (an adapter at the wrong speed answers nothing at all, which is another error).
    #[test]
    fn atdpn_other_than_6_fails() {
        for (cmd, said, why) in [
            ("ATDPN", "A6", "not 6"),
            ("ATDPN", "7", "not 6"),
            ("ATDPN", "?", "not 6"),
            ("ATDPN", "", "not 6"),
            ("ATTP6", "?", "did not take ATTP6"),
        ] {
            let reply = said.to_string();
            let rig = move |c: &str| (c == cmd).then(|| reply.clone());
            let (port, log) =
                crate::elm::tests::rigged(SimCar::bench(Bench::default()), rig.clone());
            let e = Elm::bench(port).err().unwrap();
            assert!(matches!(e, ObdError::ReadOnly(_)), "{said:?}: {e}");
            let e = e.to_string();
            assert!(
                e.contains(why) && e.contains("bench check"),
                "{said:?}: {e}"
            );
            assert!(frames(&log).is_empty(), "{said:?}");
            assert!(log.lock().unwrap().iter().any(|c| c == "ATTP6"));
            // the same adapter on a serial port: one open, one reset, the bench's own words
            let opens = Arc::new(Mutex::new(Vec::new()));
            let (o, rig) = (opens.clone(), rig.clone());
            let e = crate::elm::bench_serial("/dev/ttyUSB0", 38400, &mut |baud| {
                o.lock().unwrap().push(baud);
                let (port, _) =
                    crate::elm::tests::rigged(SimCar::bench(Bench::default()), rig.clone());
                Ok(port as Box<dyn crate::port::Port>)
            })
            .err()
            .unwrap();
            assert_eq!(*opens.lock().unwrap(), [38400], "{said:?}: {e}");
            assert!(
                e.contains(why) && e.contains("bench check"),
                "{said:?}: {e}"
            );
            assert!(!e.contains("unplug"), "{e}");
        }
    }

    /// The floor: every service that changes a module, in each form (a hand-back's 10 01 and 2F .. .. 00 among them), is
    /// refused by the link with nothing reaching the adapter, whether the Read-Only list is empty or names the donor
    /// VIN, and whether the ECM gives the donor VIN or a blank one. Without the BenchLink, the same adapter with an
    /// empty list sends a session change on: the link is what refuses it.
    #[test]
    fn the_bench_link_refuses_every_change_whatever_the_list_says() {
        let changes: Vec<Vec<u8>> = vec![
            vec![0x10, 0x01],
            vec![0x10, 0x02],
            vec![0x10, 0x03],
            vec![0x11, 0x01],
            vec![0x14, 0xFF, 0xFF, 0xFF],
            vec![0x04],
            vec![0x27, 0x01],
            vec![0x28, 0x03, 0x01],
            vec![0x2E, 0xF1, 0x90, 0x00],
            vec![0x2F, 0x01, 0x02, 0x00],
            vec![0x2F, 0x01, 0x02, 0x03],
            vec![0x31, 0x01, 0xFF, 0x00],
            vec![0x34, 0x00, 0x44],
            vec![0x35, 0x00, 0x44],
            vec![0x36, 0x01],
            vec![0x37],
            vec![0x3B, 0x01, 0x00],
            vec![0x3D, 0x14, 0x00, 0x00],
            vec![0x23, 0x14, 0x00, 0x00, 0x10],
            vec![0xA8, 0x01, 0x02],
        ];
        for (list, vin) in [
            (vec![], "donor"),
            (vec![], "blank"),
            (vec![crate::simecu::DONOR_VIN], "donor"),
        ] {
            crate::lock::switch_for_test(&list);
            let (mut link, log) = bench(&format!("vin={vin}"));
            for data in &changes {
                let a = link.request(data);
                let b = link.request_to(0x7E0, 0x7E8, data);
                let c = link.probe(0x7E0, 0x7E8, data);
                for r in [a, b, c] {
                    assert!(
                        matches!(r, Err(ObdError::ReadOnly(ref m)) if m.starts_with("bench check:")),
                        "{list:?} {vin}: {data:02X?}: {r:?}"
                    );
                }
            }
            assert!(frames(&log).is_empty(), "{list:?} {vin}");
            assert!(link.sent().is_empty());
        }
        crate::lock::switch_for_test(&[]);
        let (port, log) = crate::elm::tests::rigged(SimCar::bench(Bench::default()), |_| None);
        let mut plain = Elm::bench(port).unwrap();
        let _ = plain.request_to(0x7E0, 0x7E8, &[0x10, 0x03]);
        assert_eq!(frames(&log), [vec![0x10, 0x03]]);
        // and a read the allow-list does not hold, or an address the check does not ask, goes nowhere either
        let (mut link, log) = bench("");
        assert!(link.request(&[0x01, 0x05]).is_err());
        assert!(link.request_to(0x7E2, 0x7EA, &[0x3E, 0x00]).is_err());
        assert!(link.set_ext(Some(0x40)).is_err());
        assert!(frames(&log).is_empty());
    }

    /// The adapter: none named, Bluetooth, Wi-Fi, a pty (and a symlink to one), a symlink to a Bluetooth rfcomm port, a
    /// built-in port, and every link that is not an ELM327 adapter are refused before anything is opened, read from a
    /// made-up computer; a cable on USB and the simulated bench are taken. A real pty given in their place is refused
    /// before anything reaches it.
    #[test]
    fn only_a_named_cable_is_taken_before_anything_is_sent() {
        let pc = crate::port::tests::laptop();
        let refused = |s: Option<&str>| target(s, &pc).unwrap_err();
        assert!(refused(None).contains("ICARUS_ADAPTER"));
        assert!(refused(Some("  ")).contains("--adapter"));
        for s in ["bt:AA:BB:CC:DD:EE:FF", "tcp:192.168.0.10:35000"] {
            assert!(refused(Some(s)).contains("Bluetooth and Wi-Fi"), "{s}");
        }
        for s in [
            "/tmp/ttyV0",
            "/dev/pts/3",
            "/dev/obdlink",
            "/dev/rfcomm0",
            "/dev/ttyS0",
            "/dev/ttyUSB1",
        ] {
            assert!(refused(Some(s)).contains("not a cable"), "{s}");
        }
        for s in [
            "can0",
            "openport",
            "mongoose:/dev/ttyACM0",
            "slcan:/dev/ttyACM0",
            "replay:/nowhere",
        ] {
            assert!(refused(Some(s)).contains("ELM327"), "{s}");
        }
        assert!(target(Some("/dev/ttyUSB0@115200"), &pc).is_ok());
        assert!(target(
            Some("/dev/serial/by-id/usb-FTDI_FT231X_USB_UART-if00-port0"),
            &pc
        )
        .is_ok());
        assert!(target(Some("sim:bench"), &pc).is_ok());
        let (master, path) = crate::port::tests::pty();
        assert!(target(Some(&path), &pc)
            .unwrap_err()
            .contains("not a cable"));
        let mut buf = [0u8; 64];
        let n = unsafe {
            libc::fcntl(
                std::os::fd::AsRawFd::as_raw_fd(&master),
                libc::F_SETFL,
                libc::O_NONBLOCK,
            );
            libc::read(
                std::os::fd::AsRawFd::as_raw_fd(&master),
                buf.as_mut_ptr().cast(),
                buf.len(),
            )
        };
        assert!(n <= 0, "nothing reached the pty");
    }

    /// The confirmations are typed: each "yes" typed, the current limit a number; anything else, an empty line or the
    /// end of the input refuses the check. The meter's reading and the current draw may be left empty.
    #[test]
    fn the_confirmations_are_typed_never_assumed() {
        let ask = |text: &str| Answers::ask(&mut text.as_bytes(), &mut Vec::new());
        let a = ask("yes\nYES\nyes\nyes\n2.5\nBENCH-LABEL-0001\n13.4 V\n0.3\n").unwrap();
        assert_eq!(a.current_limit_amps, 2.5);
        assert_eq!(a.meter_volts, Some(13.4));
        assert_eq!(a.current_draw_amps, Some(0.3));
        a.confirmed().unwrap();
        let b = ask("yes\nyes\nyes\nyes\n2\nunreadable\n\n\n").unwrap();
        assert_eq!((b.meter_volts, b.current_draw_amps), (None, None));
        for refused in [
            "",
            "y\n",
            "\n",
            "yes\nno\n",
            "yes\nyes\nyes\n",
            "yes\nyes\nyes\nyes\n\n",
            "yes\nyes\nyes\nyes\nlots\n",
            "yes\nyes\nyes\nyes\n2\n\n",
        ] {
            assert!(ask(refused).is_err(), "{refused:?}");
        }
        let mut c = answers();
        c.boot_pin_unconnected = false;
        let (mut link, log) = bench("");
        let why = run(
            &mut link,
            &c,
            &Limits::default(),
            &mut Counted::default(),
            None,
            &mut |_| {},
        )
        .unwrap_err();
        assert!(why.contains("BOOT pin"), "{why}");
        assert!(frames(&log).is_empty());
    }

    /// The confirmations are asked only of a terminal: input piped in or from a file is refused.
    #[test]
    fn unattended_confirmations_are_refused() {
        attended(true).unwrap();
        assert!(attended(false)
            .unwrap_err()
            .contains("not one (piped or from a file)"));
    }

    /// `--volts` and `--spread`: the defaults said as Icarus's own, from no source; a window or spread out of reason
    /// refused.
    #[test]
    fn the_supply_limits_are_mine_to_set() {
        let d = Limits::parse(None, None).unwrap();
        assert_eq!(d, Limits::default());
        assert!(d.words().contains("from no source"));
        let mine = Limits::parse(Some("12.0-14.0"), Some("0.1")).unwrap();
        assert_eq!((mine.low, mine.high, mine.spread), (12.0, 14.0, 0.1));
        assert!(!mine.words().contains("defaults"));
        for (v, s) in [
            (Some("14-12"), None),
            (Some("12"), None),
            (Some("2-30"), None),
            (None, Some("0")),
            (None, Some("5")),
        ] {
            assert!(Limits::parse(v, s).is_err(), "{v:?} {s:?}");
        }
    }

    /// This computer's power, read from a made-up power-supply class: on its charger when a mains or USB supply is
    /// online, the first battery's charge; nothing there, nothing read.
    #[test]
    fn the_laptops_power_is_read_from_a_made_up_tree() {
        let dir = std::env::temp_dir().join(format!("icarus-bench-power-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let supply = |name: &str, files: &[(&str, &str)]| {
            let d = dir.join(name);
            std::fs::create_dir_all(&d).unwrap();
            for (f, t) in files {
                std::fs::write(d.join(f), format!("{t}\n")).unwrap();
            }
        };
        assert_eq!(laptop_power_in(&dir), Laptop::default());
        supply("AC", &[("type", "Mains"), ("online", "0")]);
        supply("BAT0", &[("type", "Battery"), ("capacity", "87")]);
        supply("BAT1", &[("type", "Battery"), ("capacity", "40")]);
        assert_eq!(
            laptop_power_in(&dir),
            Laptop {
                on_ac: Some(false),
                battery_percent: Some(87)
            }
        );
        supply("ucsi-source-psy-1", &[("type", "USB"), ("online", "1")]);
        assert_eq!(laptop_power_in(&dir).on_ac, Some(true));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(power_folder(), None, "a test build reads no real /sys");
    }
}
