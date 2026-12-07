//! EGR diagnosis (ICA-96): what the engine computer commands and what the valve does, the temperature after the cooler,
//! the on-board EGR test results (Mode 06) judged, and each stored EGR code explained in plain words with what the engine
//! computer checks to set it. For my Tacoma, and for a friend's diesel engines run on their factory computers on an
//! engine stand, where the "EGR stuff" that stops a test is usually the computer missing something it expects (see
//! `STAND_CHECKLIST` and docs/EGR-STAND.md).
//!
//! Reads only. What it reads, through the read paths that exist: live values 2C (commanded EGR) and 2D (EGR error), 69
//! (commanded, actual and error of EGR valve A and B, newer diesels) and 6B (EGR temperature), with coolant (05) and
//! engine speed (0C) to judge them by; Mode 06's EGR results (MIDs 31-34); and the stored, pending and permanent codes
//! (03, 07, 0A). Nothing here switches an EGR valve, a monitor or a code off, or drives the valve: Icarus builds no EGR
//! delete or bypass in any form (my decision, 2026-11-27), and no EGR valve actuator test either.
//!
//! The PID 69 and 6B layouts are SAE J1979's as I know them, from memory and not from its text, and have been tried only on
//! the simulated diesel (`sim:diesel`). The limits below (`FOLLOW_POINTS`, `ERROR_OK`, `ERROR_BAD`, `NEAR_LIMIT`,
//! `HEAT_RISE_C`) are my rules of thumb for what to look at first, not a standard's limits: the engine computer's own
//! monitor decides pass or fail.

use crate::elm::ObdError;
use crate::j1979::{self, DtcKind};
use crate::link::Link;
use crate::mode06::{self, TestResult};
use crate::units;

/// How far (percentage points) the valve's actual opening may be from the commanded one before it is not "following".
pub const FOLLOW_POINTS: f64 = 10.0;
/// The EGR error (PID 2D, 69: a share of the commanded opening) within which the valve is following, in percent.
pub const ERROR_OK: f64 = 10.0;
/// The error beyond which the valve is well off what was asked, in percent.
pub const ERROR_BAD: f64 = 25.0;
/// A Mode 06 result in the last share of its allowed range (0.1 = the last tenth) is "close to its limit".
pub const NEAR_LIMIT: f64 = 0.1;
/// With the valve commanded this far open (percent), the EGR temperature should have risen this far (degrees C) above
/// coolant, as hot exhaust reaches the sensor.
pub const OPEN_PERCENT: f64 = 20.0;
pub const HEAT_RISE_C: f64 = 30.0;

/// How a finding is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Looks right.
    Ok,
    /// Worth a look.
    Watch,
    /// Wrong, or failed.
    Problem,
    /// Information.
    Info,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Ok => "ok",
            Kind::Watch => "check",
            Kind::Problem => "problem",
            Kind::Info => "info",
        }
    }
}

/// One line of the answer.
#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    pub kind: Kind,
    pub text: String,
}

fn f(kind: Kind, text: impl Into<String>) -> Finding {
    Finding {
        kind,
        text: text.into(),
    }
}

/// One EGR valve as PID 69 gives it: each part only where the vehicle says it reports it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Valve {
    pub name: &'static str,
    pub commanded: Option<f64>,
    pub actual: Option<f64>,
    /// The error in percent of the commanded opening.
    pub error: Option<f64>,
}

/// PID 69's data (13 bytes: a byte of which parts are reported, then commanded, actual and error of valve A as two bytes
/// each, then the same for valve B): the valves that report anything.
pub fn parse_69(d: &[u8]) -> Vec<Valve> {
    let Some(&support) = d.first() else {
        return vec![];
    };
    let part = |bit: u8, at: usize, scale: &dyn Fn(f64) -> f64| {
        if support & (1 << bit) == 0 {
            return None;
        }
        d.get(at..at + 2)
            .map(|w| scale(256.0 * w[0] as f64 + w[1] as f64))
    };
    let share = |v: f64| v * 100.0 / 65535.0;
    let error = |v: f64| v * 100.0 / 32768.0 - 100.0;
    [("EGR valve A", 0u8, 1usize), ("EGR valve B", 3, 7)]
        .into_iter()
        .map(|(name, bit, at)| Valve {
            name,
            commanded: part(bit, at, &share),
            actual: part(bit + 1, at + 2, &share),
            error: part(bit + 2, at + 4, &error),
        })
        .filter(|v| v.commanded.is_some() || v.actual.is_some() || v.error.is_some())
        .collect()
}

/// PID 6B's data (5 bytes: a byte of which sensors are fitted, then the temperatures of bank 1 sensor 1, bank 1 sensor 2,
/// bank 2 sensor 1 and bank 2 sensor 2, each a byte, degrees C plus 40): the sensors that report.
pub fn parse_6b(d: &[u8]) -> Vec<(&'static str, f64)> {
    let Some(&support) = d.first() else {
        return vec![];
    };
    [
        "bank 1 sensor 1",
        "bank 1 sensor 2",
        "bank 2 sensor 1",
        "bank 2 sensor 2",
    ]
    .into_iter()
    .enumerate()
    .filter(|(i, _)| support & (1 << i) != 0)
    .filter_map(|(i, n)| d.get(1 + i).map(|&b| (n, b as f64 - 40.0)))
    .collect()
}

/// What the vehicle gave of its EGR, as the live values say.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    /// PID 2C, percent.
    pub commanded: Option<f64>,
    /// PID 2D, percent of the commanded opening.
    pub error: Option<f64>,
    /// PID 69's valves.
    pub valves: Vec<Valve>,
    /// PID 6B's temperatures, degrees C.
    pub temps: Vec<(&'static str, f64)>,
    /// Coolant (05), degrees C, and engine speed (0C), to judge by.
    pub coolant: Option<f64>,
    pub rpm: Option<f64>,
}

impl Snapshot {
    /// Whether the vehicle reported anything of its EGR.
    pub fn any(&self) -> bool {
        self.commanded.is_some()
            || self.error.is_some()
            || !self.valves.is_empty()
            || !self.temps.is_empty()
    }

    /// The commanded opening, from PID 69's valve A first, else PID 2C.
    fn commanded_now(&self) -> Option<f64> {
        self.valves
            .iter()
            .find_map(|v| v.commanded)
            .or(self.commanded)
    }
}

/// The data bytes after the PID of the engine computer's answer to service 01 `pid` (the first module's when it is not
/// 7E8): None when nothing answers it.
fn raw(link: &mut dyn Link, pid: u8) -> Result<Option<Vec<u8>>, ObdError> {
    match link.request_counted(&[0x01, pid], j1979::frames_for(&[pid])) {
        Ok(a) => {
            let mine =
                |x: &&crate::elm::Answer| x.data.len() > 2 && x.data[0] == 0x41 && x.data[1] == pid;
            Ok(a.iter()
                .filter(mine)
                .find(|x| x.from == "7E8")
                .or_else(|| a.iter().find(mine))
                .map(|x| x.data[2..].to_vec()))
        }
        Err(ObdError::NoData) => Ok(None),
        Err(e) => Err(e),
    }
}

fn value(link: &mut dyn Link, pid: u8) -> Result<Option<f64>, ObdError> {
    Ok(raw(link, pid)?.and_then(|d| j1979::pid(pid).and_then(|p| p.decode(&d))))
}

/// Reads the live values (2C, 2D, 69, 6B, with coolant and engine speed).
pub fn read_snapshot(link: &mut dyn Link) -> Result<Snapshot, ObdError> {
    Ok(Snapshot {
        commanded: value(link, 0x2C)?,
        error: value(link, 0x2D)?,
        valves: raw(link, 0x69)?.map(|d| parse_69(&d)).unwrap_or_default(),
        temps: raw(link, 0x6B)?.map(|d| parse_6b(&d)).unwrap_or_default(),
        coolant: value(link, 0x05)?,
        rpm: value(link, 0x0C)?,
    })
}

fn pct(v: f64) -> String {
    format!("{v:.1} %")
}

fn signed(v: f64) -> String {
    format!("{v:+.1} %")
}

/// The live values in words: commanded against actual, the error, the temperatures, each judged.
pub fn judge_snapshot(s: &Snapshot) -> Vec<Finding> {
    let mut out = Vec::new();
    if !s.any() {
        out.push(f(
            Kind::Info,
            "This vehicle reports no EGR values (2C, 2D, 69, 6B): an engine without EGR, or one that keeps them to \
             its own protocol.",
        ));
        return out;
    }
    if s.rpm.is_some_and(|r| r <= 100.0) {
        out.push(f(
            Kind::Info,
            "The engine is not turning: the valve is expected to be closed, so the values below say little. Read again \
             with it running and warm.",
        ));
    }
    if let Some(c) = s.commanded {
        out.push(f(Kind::Info, format!("Commanded EGR (2C): {}.", pct(c))));
    }
    if let Some(e) = s.error {
        out.push(error_line("EGR error (2D)", e));
    }
    for v in &s.valves {
        let mut parts = Vec::new();
        if let Some(c) = v.commanded {
            parts.push(format!("commanded {}", pct(c)));
        }
        if let Some(a) = v.actual {
            parts.push(format!("actual {}", pct(a)));
        }
        out.push(f(
            Kind::Info,
            format!("{} (69): {}.", v.name, parts.join(", ")),
        ));
        if let (Some(c), Some(a)) = (v.commanded, v.actual) {
            out.push(follow_line(v.name, c, a));
        }
        if let Some(e) = v.error {
            out.push(error_line(&format!("{} error (69)", v.name), e));
        }
    }
    // no PID 69: the standard pair gives the commanded opening and the error, from which the actual one follows
    if s.valves.is_empty() {
        if let (Some(c), Some(e)) = (s.commanded, s.error) {
            if c > 0.0 {
                out.push(f(
                    Kind::Info,
                    format!(
                        "The actual opening, from 2C and 2D: about {}.",
                        pct(c * (1.0 + e / 100.0))
                    ),
                ));
            }
        }
    }
    for (name, t) in &s.temps {
        out.push(temp_line(name, *t, s));
    }
    out
}

fn error_line(what: &str, e: f64) -> Finding {
    let m = e.abs();
    let (kind, how) = if m <= ERROR_OK {
        (Kind::Ok, "the valve is doing what was asked")
    } else if m <= ERROR_BAD {
        (Kind::Watch, "the valve is a little off what was asked")
    } else if e > 0.0 {
        (
            Kind::Problem,
            "the valve is well more open than asked: stuck open, or a feedback fault",
        )
    } else {
        (
            Kind::Problem,
            "the valve is well less open than asked: stuck, carbon-clogged, or not driven",
        )
    };
    f(
        kind,
        format!("{what}: {} of the commanded opening; {how}.", signed(e)),
    )
}

fn follow_line(name: &str, c: f64, a: f64) -> Finding {
    let d = a - c;
    if c < 2.0 && a < 2.0 {
        f(Kind::Ok, format!("{name}: closed, as commanded."))
    } else if d.abs() <= FOLLOW_POINTS {
        f(
            Kind::Ok,
            format!(
                "{name}: follows the command (within {FOLLOW_POINTS:.0} points; {d:+.1} points now)."
            ),
        )
    } else if d < 0.0 {
        f(
            Kind::Problem,
            format!(
                "{name}: opens {:.1} points less than commanded. Stuck or sooty valve, no vacuum or drive, wiring, or \
                 position feedback reading wrong.",
                -d
            ),
        )
    } else {
        f(
            Kind::Problem,
            format!(
                "{name}: opens {d:.1} points more than commanded: stuck open, or position feedback reading wrong."
            ),
        )
    }
}

fn temp_line(name: &str, t: f64, s: &Snapshot) -> Finding {
    let shown = units::both("°C", t, 0);
    let what = format!("EGR temperature, {name}");
    if t <= -39.5 {
        return f(
            Kind::Problem,
            format!("{what}: {shown}, the lowest it can read: the sensor's circuit is open or the sensor is unplugged (on a stand, a sensor left off the harness)."),
        );
    }
    if t >= 214.5 {
        return f(
            Kind::Problem,
            format!("{what}: {shown}, the highest it can read: the circuit is shorted, or the sensor is badly overheated."),
        );
    }
    if let (Some(cmd), Some(cool)) = (s.commanded_now(), s.coolant) {
        if cmd >= OPEN_PERCENT && t - cool < HEAT_RISE_C {
            return f(
                Kind::Watch,
                format!(
                    "{what}: {shown} with the valve commanded {} open and coolant at {}: hot exhaust should have \
                     raised it well above coolant, so little or no gas may be flowing (valve shut or stuck, passage \
                     blocked, or the sensor reading wrong).",
                    pct(cmd),
                    units::both("°C", cool, 0)
                ),
            );
        }
    }
    f(Kind::Ok, format!("{what}: {shown}."))
}

/// One Mode 06 result of the EGR system, judged.
pub fn judge_test(r: &TestResult) -> Finding {
    let what = format!("{}, {}", r.monitor_label(), r.test_label());
    let numbers = match r.scaled() {
        Some((v, lo, hi, unit)) => {
            let u = if unit.is_empty() {
                String::new()
            } else {
                format!(" {unit}")
            };
            format!("{v:.3}{u} (limits {lo:.3} to {hi:.3}{u})")
        }
        None => format!("{} (limits {} to {})", r.value, r.min, r.max),
    };
    if !r.passed() {
        let side = if r.value < r.min {
            "below its minimum"
        } else {
            "above its maximum"
        };
        return f(
            Kind::Problem,
            format!(
                "{what}: {numbers}: {side}. The engine computer's own EGR test failed; the codes below say what it \
                 was checking."
            ),
        );
    }
    let width = (r.max - r.min) as f64;
    if width > 0.0 && width < 1e9 {
        let used = (r.value - r.min) as f64 / width;
        if used >= 1.0 - NEAR_LIMIT {
            return f(
                Kind::Watch,
                format!("{what}: {numbers}: passing, but in the top tenth of its range, close to its maximum."),
            );
        }
        if used <= NEAR_LIMIT {
            return f(
                Kind::Watch,
                format!("{what}: {numbers}: passing, but in the bottom tenth of its range, close to its minimum."),
            );
        }
    }
    f(Kind::Ok, format!("{what}: {numbers}: passing."))
}

/// Mode 06's EGR system results (MIDs 31-34), judged.
pub fn judge_tests(all: &[TestResult]) -> Vec<Finding> {
    let egr: Vec<&TestResult> = all
        .iter()
        .filter(|r| !r.legacy && (0x31..=0x34).contains(&r.mid))
        .collect();
    if egr.is_empty() {
        return vec![f(
            Kind::Info,
            "No on-board EGR test results (Mode 06, MIDs 31-34): this engine computer keeps none, or has not run the \
             test since the codes were cleared.",
        )];
    }
    egr.into_iter().map(judge_test).collect()
}

/// A trouble code of the EGR system explained.
pub struct CodeNote {
    pub code: &'static str,
    pub name: &'static str,
    /// What the engine computer checks to set it.
    pub checks: &'static str,
    /// Where to look first.
    pub look: &'static str,
}

const fn note(
    code: &'static str,
    name: &'static str,
    checks: &'static str,
    look: &'static str,
) -> CodeNote {
    CodeNote {
        code,
        name,
        checks,
        look,
    }
}

/// The EGR codes Icarus explains (SAE J2012's generic ones; a maker's own P1xxx codes are explained by the vehicle's
/// profile, not here).
pub static CODES: &[CodeNote] = &[
    note("P0400", "EGR flow malfunction", "The EGR monitor ran and the flow it measured was outside what it expects, without saying whether too little or too much: it compares the change in intake pressure, air flow or EGR pressure when the valve opens against what that opening should give.", "Read the Mode 06 EGR results and the live commanded against actual: the valve not following points at the valve, a valve that follows with no effect points at the passages, the cooler or a leak."),
    note("P0401", "EGR flow insufficient", "With the valve commanded open the computer expected the intake air flow to drop, the intake pressure to rise or the EGR pressure difference to change, and it did not: not enough exhaust is getting in.", "A valve stuck shut or sooty, a blocked EGR pipe or cooler, no vacuum or drive to the valve, a leak in the pipe, or a pressure sensor reading wrong. On a stand, little exhaust back pressure (an open exhaust) can leave no push to move gas."),
    note("P0402", "EGR flow excessive", "The computer saw EGR flow when it commanded the valve closed, or more flow than commanded: at idle on a closed valve, the intake air flow was lower than it should be.", "A valve stuck open or not seating (carbon), position feedback reading wrong, a rough or stalling idle with it. Usually the valve itself."),
    note("P0403", "EGR control circuit", "The driver circuit for the valve's motor or solenoid: the computer checks the current or voltage on its output pin against what it is driving, and sets this when the circuit is open or shorted.", "The valve's connector and wiring to the computer, the valve's motor or solenoid (its resistance), the supply and ground at the valve. A valve left unplugged on a stand sets this."),
    note("P0404", "EGR control circuit range/performance", "The valve's position does not follow the command: the computer compares the commanded opening with the position feedback, or the flow it expected, for longer than a short time.", "A sticking or sooty valve, a weak motor, a position sensor out of range, a mechanical bind. Compare commanded with actual here."),
    note("P0405", "EGR position sensor A circuit low", "The valve's position sensor voltage is below the lowest the computer accepts: a short to ground, an open supply, or a failed sensor.", "The sensor's 5 V reference and ground at its connector, then the signal wire; on a stand, a position sensor not plugged in."),
    note("P0406", "EGR position sensor A circuit high", "The valve's position sensor voltage is above the highest the computer accepts: a short to the supply, an open ground, or a failed sensor.", "The sensor's ground and signal wire, then the sensor."),
    note("P0407", "EGR position sensor B circuit low", "As P0405, for the second EGR position sensor (a second valve, or a second sensor on the same one).", "As P0405, at sensor B's connector."),
    note("P0408", "EGR position sensor B circuit high", "As P0406, for the second EGR position sensor.", "As P0406, at sensor B's connector."),
    note("P0409", "EGR position sensor A circuit", "The position sensor's signal is outside its range or erratic, with no more exact fault found.", "The sensor's connector, wiring and 5 V reference; then the sensor."),
    note("P0487", "EGR throttle position control circuit", "The circuit of the motor that moves the intake or EGR throttle (diesels throttle the intake to pull exhaust in) is open or shorted.", "The throttle's connector and wiring, its motor, its supply."),
    note("P0488", "EGR throttle position control range/performance", "The EGR (intake) throttle does not reach the position the computer commands.", "A sticking or sooty throttle plate, a weak motor, the position feedback."),
    note("P0489", "EGR control circuit low", "The EGR valve's driver output reads low (short to ground) when the computer expects it high.", "The wiring from the computer to the valve for a short to ground, then the valve's motor or solenoid."),
    note("P0490", "EGR control circuit high", "The EGR valve's driver output reads high (short to supply, or open) when the computer expects it low.", "The wiring for a short to the supply or an open circuit, then the valve."),
    note("P2141", "EGR throttle position control circuit low", "The EGR throttle's driver circuit reads low.", "As P0489, at the throttle's connector."),
    note("P2142", "EGR throttle position control circuit high", "The EGR throttle's driver circuit reads high.", "As P0490, at the throttle's connector."),
    note("P2413", "EGR system performance", "The EGR system as a whole did not do what the monitor expected over a test, the valve and the flow taken together.", "Compare commanded with actual and the EGR temperature here; then the cooler and the passages."),
    note("P2457", "EGR cooling system performance", "The temperature after the EGR cooler (the EGR temperature sensor) did not fall as the cooler should make it, or the cooler's bypass did not move.", "A clogged or leaking EGR cooler (coolant loss, white smoke), the cooler's bypass flap and its actuator, the EGR temperature sensor, coolant flow through the cooler."),
];

/// The note for a code, if it is one of the EGR codes above.
pub fn code_note(code: &str) -> Option<&'static CodeNote> {
    let c = code.trim().to_uppercase();
    CODES.iter().find(|n| n.code == c)
}

/// An EGR code the vehicle holds: its note, where it is held (stored, pending or permanent) and by which module.
pub type HeldCode = (&'static CodeNote, &'static str, String);

/// The EGR codes the vehicle holds.
pub fn read_codes(link: &mut dyn Link) -> Result<Vec<HeldCode>, ObdError> {
    let mut out = Vec::new();
    for (kind, word) in [
        (DtcKind::Stored, "stored"),
        (DtcKind::Pending, "pending"),
        (DtcKind::Permanent, "permanent"),
    ] {
        for (from, module, codes) in j1979::dtcs(link, kind)? {
            for c in codes {
                if let Some(n) = code_note(&c) {
                    out.push((n, word, format!("{module} {from}")));
                }
            }
        }
    }
    Ok(out)
}

/// Each held EGR code in words.
pub fn judge_codes(held: &[HeldCode]) -> Vec<Finding> {
    if held.is_empty() {
        return vec![f(Kind::Ok, "No EGR code is stored, pending or permanent.")];
    }
    held.iter()
        .map(|(n, word, who)| {
            f(
                Kind::Problem,
                format!(
                    "{} ({word}, {who}): {}. What it checks: {} Look first: {}",
                    n.code, n.name, n.checks, n.look
                ),
            )
        })
        .collect()
}

/// Everything the EGR card and `icarus obd egr` show.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Check {
    pub snapshot: Snapshot,
    pub live: Vec<Finding>,
    pub tests: Vec<Finding>,
    pub codes: Vec<Finding>,
}

impl Check {
    pub fn all(&self) -> impl Iterator<Item = &Finding> {
        self.live.iter().chain(&self.tests).chain(&self.codes)
    }

    /// How many findings are problems.
    pub fn problems(&self) -> usize {
        self.all().filter(|x| x.kind == Kind::Problem).count()
    }

    /// The sections with their findings.
    pub fn sections(&self) -> [(&'static str, &[Finding]); 3] {
        [
            ("Commanded against actual, and temperature", &self.live),
            ("The engine computer's own EGR tests (Mode 06)", &self.tests),
            ("EGR trouble codes", &self.codes),
        ]
    }

    /// The whole answer as text, a section at a time.
    pub fn text(&self) -> String {
        let mut s = String::new();
        for (title, list) in self.sections() {
            s.push_str(&format!("{title}:\n"));
            for x in list {
                s.push_str(&format!("  [{}] {}\n", x.kind.label(), x.text));
            }
        }
        s
    }
}

/// Reads the vehicle's EGR (live values, Mode 06, codes) and judges it. Reads only.
pub fn check(link: &mut dyn Link) -> Result<Check, ObdError> {
    let snapshot = read_snapshot(link)?;
    let live = judge_snapshot(&snapshot);
    let tests = judge_tests(&mode06::read(link)?);
    let codes = judge_codes(&read_codes(link)?);
    Ok(Check {
        snapshot,
        live,
        tests,
        codes,
    })
}

/// What a factory computer expects outside its vehicle, so its EGR works on an engine stand: (heading, items). The same
/// list as docs/EGR-STAND.md, which a test keeps in step.
pub static STAND_CHECKLIST: &[(&str, &[&str])] = &[
    (
        "Power and the computer's own conditions",
        &[
            "A steady supply of the vehicle's voltage (12 V or 24 V) that holds up while the starter turns, an ignition-switched feed and the main relay as the vehicle wires them, and every ground to the computer and to the engine block. A sagging supply sets codes and can stop tests.",
            "The immobilizer: a computer taken from a vehicle expects its own key and immobilizer module as a set, and will not run the engine without them. Keep the set together (the maker's way). Icarus does not bypass an immobilizer.",
        ],
    ),
    (
        "The other modules it listens to",
        &[
            "Messages the computer expects on the CAN bus from modules that are not on the stand: vehicle speed (the ABS or stability module), the transmission module, the instrument cluster, the body module and the gateway. A missing one sets U-codes and can limit torque or hold the engine in a limp mode, which keeps the EGR closed. Fit the modules, or feed the messages with a bus simulator.",
            "The bus wired with 120 ohm termination at both ends (about 60 ohms across the two wires with everything off).",
        ],
    ),
    (
        "Sensors the EGR strategy reads",
        &[
            "Coolant temperature (EGR is held off until the engine is warm), intake air temperature, boost or manifold pressure, mass air flow, and barometric pressure, each present, plugged in and reading believable values.",
            "The EGR valve's position sensor, and the EGR temperature sensor after the cooler: an unplugged sensor reads at an end of its range (this tool says so) and sets a circuit code that holds the monitor off.",
            "Exhaust-side sensors where the engine has them: exhaust pressure or the pressure difference across the particulate filter, exhaust temperature, and the oxygen or lambda sensor.",
            "Crankshaft and camshaft position, and the accelerator pedal (both tracks) with the brake and clutch switches in a state the computer accepts.",
        ],
    ),
    (
        "Signals it expects from the driver and vehicle",
        &[
            "An accelerator pedal signal, so the computer sees light-load running: EGR is usually active only at part load, warm, and not at full throttle or often at idle. A bare idle on a stand may never open the valve.",
            "A vehicle speed, or a speed it accepts as stopped, and the brake and clutch switch states.",
        ],
    ),
    (
        "EGR wiring and plumbing",
        &[
            "The valve's connector wired as on the vehicle (motor or solenoid drive, position feedback, supply and ground), and the intake throttle and the cooler's bypass flap actuator where the engine has them. An unplugged actuator sets a control circuit code.",
            "A vacuum-operated valve needs its vacuum supply (the engine-driven vacuum pump) and the electric vacuum solenoid that the computer drives, with the hoses connected.",
            "The EGR pipe from the exhaust to the intake whole and tight, the cooler clear and its coolant lines connected, and no leak between the valve and the intake.",
            "A pressure difference to move gas: EGR flows because exhaust pressure is higher than intake pressure. A free-flowing open exhaust and a no-load stand give little, so the computer sees insufficient flow even with a healthy valve. Some restriction after the turbine, and a load, give it something to work against.",
        ],
    ),
    (
        "Reading it with Icarus",
        &[
            "icarus obd egr: commanded against actual, EGR temperature, the engine computer's own EGR test results and each EGR code explained. The EGR card on the Live data page shows the same. Nothing in it changes the engine.",
            "Read with the engine warm, running at a steady part load; read again after fixing one thing at a time. Clearing codes does not make the monitor pass: it must run and pass.",
        ],
    ),
];

/// The checklist as text.
pub fn stand_checklist_text() -> String {
    let mut s = String::from(
        "EGR on an engine stand: what a factory computer expects outside its vehicle\n",
    );
    for (h, items) in STAND_CHECKLIST {
        s.push_str(&format!("\n{h}\n"));
        for i in *items {
            s.push_str(&format!("  - {i}\n"));
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::SimCar;

    #[test]
    fn pid_69_reads_commanded_actual_and_error_of_each_valve() {
        // valve A: all three parts; valve B: only the commanded opening (bit 3)
        let mut d = vec![0b0000_1111u8];
        d.extend(0x6666u16.to_be_bytes()); // 40.0 %
        d.extend(0x50E5u16.to_be_bytes()); // 31.6 %
        d.extend(0x651Fu16.to_be_bytes()); // -21.0 %
        d.extend(0x8000u16.to_be_bytes()); // B commanded 50.0 %
        d.extend([0; 6]);
        let v = parse_69(&d);
        assert_eq!(v.len(), 2);
        assert!((v[0].commanded.unwrap() - 40.0).abs() < 0.01);
        assert!((v[0].actual.unwrap() - 31.6).abs() < 0.01);
        assert!((v[0].error.unwrap() + 21.0).abs() < 0.01);
        assert_eq!(v[1].name, "EGR valve B");
        assert!((v[1].commanded.unwrap() - 50.0).abs() < 0.01);
        assert!(v[1].actual.is_none() && v[1].error.is_none());
        assert!(parse_69(&[]).is_empty() && parse_69(&[0, 0, 0]).is_empty());
        // a part the vehicle says it reports but whose bytes are cut short is left out
        assert!(parse_69(&[0x01, 0x66]).is_empty());
    }

    #[test]
    fn pid_6b_reads_the_sensors_that_report() {
        let t = parse_6b(&[0b0000_0101, 220, 0, 100, 0]);
        assert_eq!(
            t,
            vec![("bank 1 sensor 1", 180.0), ("bank 2 sensor 1", 60.0)]
        );
        assert!(parse_6b(&[0]).is_empty());
    }

    #[test]
    fn a_valve_that_does_not_follow_is_a_problem_and_one_that_does_is_ok() {
        let s = |c, a| Snapshot {
            valves: vec![Valve {
                name: "EGR valve A",
                commanded: Some(c),
                actual: Some(a),
                error: None,
            }],
            rpm: Some(1500.0),
            ..Default::default()
        };
        let lines = judge_snapshot(&s(40.0, 25.0));
        assert!(lines
            .iter()
            .any(|l| l.kind == Kind::Problem && l.text.contains("15.0 points less")));
        let lines = judge_snapshot(&s(40.0, 38.0));
        assert!(lines
            .iter()
            .any(|l| l.kind == Kind::Ok && l.text.contains("follows")));
        assert!(!lines.iter().any(|l| l.kind == Kind::Problem));
        let lines = judge_snapshot(&s(40.0, 60.0));
        assert!(lines
            .iter()
            .any(|l| l.kind == Kind::Problem && l.text.contains("more than commanded")));
        let lines = judge_snapshot(&s(0.0, 0.5));
        assert!(lines
            .iter()
            .any(|l| l.text.contains("closed, as commanded")));
    }

    #[test]
    fn the_standard_pair_gives_the_actual_opening_and_its_error_is_judged() {
        let s = Snapshot {
            commanded: Some(50.0),
            error: Some(-30.0),
            rpm: Some(900.0),
            ..Default::default()
        };
        let lines = judge_snapshot(&s);
        assert!(lines.iter().any(|l| l.text.contains("about 35.0 %")));
        assert!(lines
            .iter()
            .any(|l| l.kind == Kind::Problem && l.text.contains("less open than asked")));
        assert_eq!(error_line("x", 5.0).kind, Kind::Ok);
        assert_eq!(error_line("x", 15.0).kind, Kind::Watch);
        assert_eq!(error_line("x", 40.0).kind, Kind::Problem);
    }

    #[test]
    fn the_temperature_is_judged_by_coolant_and_by_the_ends_of_its_range() {
        let base = Snapshot {
            commanded: Some(40.0),
            coolant: Some(88.0),
            rpm: Some(1200.0),
            ..Default::default()
        };
        let with = |t| Snapshot {
            temps: vec![("bank 1 sensor 1", t)],
            ..base.clone()
        };
        let hot = judge_snapshot(&with(180.0));
        assert!(hot
            .iter()
            .any(|l| l.kind == Kind::Ok && l.text.contains("356 °F")));
        let cold = judge_snapshot(&with(95.0));
        assert!(cold
            .iter()
            .any(|l| l.kind == Kind::Watch && l.text.contains("little or no gas")));
        let open = judge_snapshot(&with(-40.0));
        assert!(open
            .iter()
            .any(|l| l.kind == Kind::Problem && l.text.contains("unplugged")));
        let short = judge_snapshot(&with(215.0));
        assert!(short
            .iter()
            .any(|l| l.kind == Kind::Problem && l.text.contains("shorted")));
    }

    #[test]
    fn an_engine_that_is_not_turning_is_said_so() {
        let s = Snapshot {
            commanded: Some(0.0),
            rpm: Some(0.0),
            ..Default::default()
        };
        assert!(judge_snapshot(&s)
            .iter()
            .any(|l| l.text.contains("not turning")));
        assert!(judge_snapshot(&Snapshot::default())[0]
            .text
            .contains("reports no EGR values"));
    }

    fn result(mid: u8, value: i64, min: i64, max: i64) -> TestResult {
        TestResult {
            mid,
            tid: 0x80,
            uasid: 0x01,
            value,
            min,
            max,
            legacy: false,
        }
    }

    #[test]
    fn mode_06_egr_results_are_judged_and_other_monitors_left_out() {
        let all = [
            result(0x31, 50, 10, 100),
            result(0x31, 5, 10, 100),
            result(0x32, 98, 10, 100),
            result(0x33, 11, 10, 100),
            result(0x21, 1, 10, 100),
        ];
        let j = judge_tests(&all);
        assert_eq!(j.len(), 4);
        assert_eq!(j[0].kind, Kind::Ok);
        assert!(j[1].kind == Kind::Problem && j[1].text.contains("below its minimum"));
        assert!(j[2].kind == Kind::Watch && j[2].text.contains("close to its maximum"));
        assert!(j[3].kind == Kind::Watch && j[3].text.contains("close to its minimum"));
        assert!(j[0].text.contains("EGR system, bank 1"));
        assert!(judge_tests(&[result(0x21, 1, 0, 2)])[0]
            .text
            .contains("No on-board EGR test"));
        let high = judge_test(&result(0x31, 200, 10, 100));
        assert!(high.text.contains("above its maximum"));
    }

    #[test]
    fn every_egr_code_is_explained_with_what_it_checks() {
        let mut seen = std::collections::HashSet::new();
        for n in CODES {
            assert!(seen.insert(n.code), "{}", n.code);
            assert!(
                n.checks.len() > 30 && n.look.len() > 10 && !n.name.is_empty(),
                "{}",
                n.code
            );
            assert!(crate::j1979::dtc_bytes(n.code).is_some(), "{}", n.code);
            assert!(code_note(&n.code.to_lowercase()).is_some());
        }
        for c in [
            "P0400", "P0401", "P0402", "P0403", "P0404", "P0405", "P0409", "P0488", "P2413",
            "P2457",
        ] {
            assert!(code_note(c).is_some(), "{c}");
        }
        assert!(code_note("P0171").is_none());
        assert!(judge_codes(&[])[0].text.contains("No EGR code"));
    }

    #[test]
    fn the_simulated_diesel_is_read_end_to_end() {
        let mut link = crate::elm::Elm::connect(Box::new(SimCar::diesel())).unwrap();
        let c = check(&mut link).unwrap();
        let s = &c.snapshot;
        assert!((s.commanded.unwrap() - 40.0).abs() < 0.5);
        assert_eq!(s.valves.len(), 1);
        assert!((s.valves[0].actual.unwrap() - 25.0).abs() < 0.1);
        assert_eq!(s.temps.len(), 1);
        assert!((s.temps[0].1 - 180.0).abs() < 0.5);
        let text = c.text();
        assert!(
            text.contains("opens 15.0 points less than commanded"),
            "{text}"
        );
        assert!(text.contains("EGR system, bank 1"), "{text}");
        assert!(text.contains("below its minimum"), "{text}");
        assert!(text.contains("close to its maximum"), "{text}");
        assert!(
            text.contains("P0401 (stored") && text.contains("EGR flow insufficient"),
            "{text}"
        );
        assert!(text.contains("P0404 (pending"), "{text}");
        assert!(text.contains("What it checks:"), "{text}");
        assert!(c.problems() >= 3, "{text}");
    }

    #[test]
    fn a_gasoline_vehicle_with_no_egr_values_says_so() {
        let mut link = crate::elm::Elm::connect(Box::new(SimCar::new())).unwrap();
        let c = check(&mut link).unwrap();
        assert!(!c.snapshot.any());
        assert!(c.live[0].text.contains("reports no EGR values"));
        assert!(c.tests[0].text.contains("No on-board EGR test"));
        assert!(c.codes[0].text.contains("No EGR code"));
        assert_eq!(c.problems(), 0);
    }

    #[test]
    fn the_stand_checklist_is_in_the_docs_and_asks_for_nothing_to_be_switched_off() {
        let doc = include_str!("../../../docs/EGR-STAND.md");
        for (h, items) in STAND_CHECKLIST {
            assert!(doc.contains(h), "{h}");
            for i in *items {
                assert!(doc.contains(i), "{i}");
            }
        }
        let text = stand_checklist_text().to_lowercase();
        for bad in ["delete", "disable", "block off", "suppress", "defeat"] {
            assert!(!text.contains(bad), "{bad}");
        }
    }
}
