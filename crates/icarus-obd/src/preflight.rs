//! The flash gates (ICA-155): DESIGN's never-brick rules and flash conditions as code. Each gate is a pure check over
//! evidence somebody else gathered (`Evidence`): it names what it saw, and says in words why it passed or blocked. Any
//! reading that could not be taken (`Reading::Unreadable`) fails its gate, never passes it. Nothing here sends a frame,
//! writes a file or asks a person: no gate takes a confirmation as input, so a yes, a no or no answer at all changes
//! nothing in the report (a person's typed confirmation of a bench session is evidence the caller hands in, as a
//! plain `confirmed` flag, and is only one of that gate's conditions). Nothing may call a real write on the strength of
//! this alone: a write path asks `lock::writes_allowed` and its own allow-list as before; these gates only add refusals.
//!
//! The gates, by group:
//!
//! - **Image**: a verified double read of the whole module (SHA-256 equal, rule 1), an identity match (part number,
//!   software and calibration numbers, plus VIN and serial for a truck, ICA-143), trusted checksums, the calibration area
//!   only, and a tested way back to stock for this part number.
//! - **Vehicle**: parked, speed 0, engine off, ignition on.
//! - **Power**: the battery above 12.5 V and steady over a sampled window, never above 16.0 V (Toyota's window for this
//!   family is 13.5 V held, never below 11.8 V or above 16.0 V, T-SB-0134-16; a 14-16.8 V charger swing is refused), the
//!   computer's battery above 50% and on AC (a computer with no battery reading, a desktop without a UPS reader,
//!   fails), the power guard held. During a transfer `run_blocks` samples the voltage between blocks and stops at the
//!   next block boundary when it dips, rises too far or cannot be read.
//! - **Link**: wired (`port::Target::wired_on`, ICA-98), no other tester (MX+ unpaired, no talking Y-splitter device, no
//!   WiFlash, no foreign diagnostic request heard), Read-Only off (the session floor, ICA-192, included).
//! - **Bench first**: for a truck, at least `BENCH_PASSES` action-log records of passing bench write runs (ICA-22) for
//!   this exact part number and family, each with an image hash and all five screens (Review, Checks, Simulate, Write,
//!   Verify). Only `BENCH_PASS_LOG` lines count (`bench_runs`): ICA-194's `bench-baseline` lines never do, and a flag
//!   set by hand counts for nothing. For a bench ECU, the session must be recognized (`BenchSession`): none of 7B0, 780,
//!   7C0, 7C4 or 750 answering, my confirmation, and a VIN (09 02 or F190) that is no garage vehicle's. A 7E9 answer is
//!   data, not proof of a truck.

use crate::port::{Computer, Target};

/// Bench write passes wanted before the truck: my figure (decided 2026-11-27).
pub const BENCH_PASSES: usize = 3;
/// The battery must be above this (volts).
pub const VOLTS_ABOVE: f64 = 12.5;
/// And never above this (volts): the upper limit is no higher than Toyota's.
pub const VOLTS_MAX: f64 = 16.0;
/// Readings in the window, at least, and the window's span in milliseconds: Icarus's own figures.
pub const MIN_SAMPLES: usize = 5;
pub const MIN_SPAN_MS: u64 = 4000;
/// The readings may spread less than this (volts): Icarus's own figure, from no source.
pub const STEADY_SPREAD: f64 = 0.5;
/// The computer's battery must be above this percent.
pub const LAPTOP_ABOVE: u8 = 50;
/// The modules whose answer shows a vehicle, not a bench.
pub const VEHICLE_ADDRESSES: [u32; 5] = [0x7B0, 0x780, 0x7C0, 0x7C4, 0x750];
/// What ICA-22's bench write runs leave in the action log, with `key=value` words after it.
pub const BENCH_PASS_LOG: &str = "bench-write-pass";
/// The write screens, in order.
pub const SCREENS: [&str; 5] = ["review", "checks", "simulate", "write", "verify"];

/// A reading taken, or why it could not be.
#[derive(Clone, Debug, PartialEq)]
pub enum Reading<T> {
    Got(T),
    Unreadable(String),
}

impl<T> Reading<T> {
    pub fn unread(why: &str) -> Reading<T> {
        Reading::Unreadable(why.to_string())
    }
}

/// One gate's result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gate {
    pub group: &'static str,
    pub name: &'static str,
    pub passed: bool,
    /// What was seen.
    pub evidence: String,
    /// Why it passed or blocked, in words.
    pub reason: String,
}

/// Every gate's result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub gates: Vec<Gate>,
}

impl Report {
    pub fn passed(&self) -> bool {
        self.gates.iter().all(|g| g.passed)
    }
    pub fn blocked(&self) -> Vec<&Gate> {
        self.gates.iter().filter(|g| !g.passed).collect()
    }
    pub fn lines(&self) -> Vec<String> {
        self.gates
            .iter()
            .map(|g| {
                format!(
                    "{} {}: {} ({}) {}",
                    if g.passed { "ok     " } else { "BLOCKED" },
                    g.group,
                    g.name,
                    g.evidence,
                    g.reason
                )
            })
            .collect()
    }
}

/// `Ok(evidence)` passes; `Err((evidence, why))` blocks.
type Verdict = Result<String, (String, String)>;

fn judge<T>(
    group: &'static str,
    name: &'static str,
    r: &Reading<T>,
    f: impl FnOnce(&T) -> Verdict,
) -> Gate {
    let (passed, evidence, reason) = match r {
        Reading::Unreadable(why) => (
            false,
            "not read".to_string(),
            format!("cannot be read ({why}): a reading that cannot be taken fails"),
        ),
        Reading::Got(v) => match f(v) {
            Ok(e) => (true, e, "met".to_string()),
            Err((e, w)) => (false, e, w),
        },
    };
    Gate {
        group,
        name,
        passed,
        evidence,
        reason,
    }
}

/// What a module or an image says it is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModuleId {
    pub part_number: String,
    pub software_number: String,
    pub calibration_id: String,
    pub vin: Option<String>,
    pub serial: Option<String>,
}

/// The area a write would touch and the calibration area, as (start, end) address ranges, end exclusive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Areas {
    pub write: Vec<(u32, u32)>,
    pub calibration: Vec<(u32, u32)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ImageEvidence {
    /// The SHA-256 of two independent whole-module reads.
    pub reads: Reading<[String; 2]>,
    pub module: Reading<ModuleId>,
    pub image: Reading<ModuleId>,
    pub checksums_trusted: Reading<bool>,
    pub areas: Reading<Areas>,
    /// Whether a way back to stock has been tested for this part number: (part number, tested).
    pub way_back: Reading<(String, bool)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VehicleEvidence {
    pub parked: Reading<bool>,
    pub speed_kph: Reading<f64>,
    pub engine_rpm: Reading<f64>,
    pub ignition_on: Reading<bool>,
}

/// A battery reading and when it was taken (milliseconds from the first).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VoltSample {
    pub at_ms: u64,
    pub volts: f64,
}

/// This computer's own power.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LaptopPower {
    pub percent: u8,
    pub on_ac: bool,
}

/// From `bench::Laptop` (the Linux power_supply reader): both numbers or it is unreadable (a desktop has no battery).
pub fn laptop_reading(l: &crate::bench::Laptop) -> Reading<LaptopPower> {
    match (l.battery_percent, l.on_ac) {
        (Some(percent), Some(on_ac)) => Reading::Got(LaptopPower { percent, on_ac }),
        _ => Reading::unread("no battery and mains reading (a desktop needs a UPS reader)"),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PowerEvidence {
    pub window: Reading<Vec<VoltSample>>,
    pub laptop: Reading<LaptopPower>,
    pub guard_held: Reading<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadOnlyState {
    /// ICA-192's session floor (`--read-only`, ICARUS_READ_ONLY).
    pub session_floor: bool,
    /// This vehicle's switch in the Read-Only list.
    pub vehicle_switch: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LinkEvidence {
    pub wired: Reading<bool>,
    pub mx_plus_unpaired: Reading<bool>,
    pub no_splitter_device: Reading<bool>,
    pub no_wiflash: Reading<bool>,
    /// Foreign diagnostic requests heard on the bus during the listen check.
    pub foreign_requests: Reading<u32>,
    pub read_only: Reading<ReadOnlyState>,
}

/// The wired reading for the connection's target, judged by where Linux puts it (rule 5): a Bluetooth, pty or
/// symlinked-rfcomm target is not wired.
pub fn wired_reading(target: &Target, pc: &dyn Computer) -> Reading<bool> {
    Reading::Got(target.wired_on(pc))
}

/// A bench write pass kept in the action log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BenchRun {
    pub part_number: String,
    pub family: String,
    pub image_sha256: String,
    /// The log's own time stamp (date and time) of the line: one run is one (image, time) pair.
    pub at: String,
}

/// The passing bench write runs among `lines` of the action log: only lines made as `<date> <time> BENCH_PASS_LOG ...
/// part=P family=F image=SHA256 screens=review+checks+simulate+write+verify result=pass`, with the token right after the
/// log's own time (so user text embedded further along in another line, such as a nickname, can never forge one),
/// never an ICA-194 `bench-baseline` line, which says it wrote nothing. Lines for the same image at the same time
/// count once: `bench_runs` returns distinct runs only.
pub fn bench_runs(lines: &[String]) -> Vec<BenchRun> {
    let mut out: Vec<BenchRun> = Vec::new();
    for l in lines {
        let mut t = l.split_whitespace();
        let (Some(date), Some(time), Some(tag)) = (t.next(), t.next(), t.next()) else {
            continue;
        };
        if tag != BENCH_PASS_LOG {
            continue;
        }
        let words: Vec<(&str, &str)> = t.filter_map(|w| w.split_once('=')).collect();
        let get = |k: &str| words.iter().find(|w| w.0 == k).map(|w| w.1);
        let (Some(part), Some(family), Some(image), Some(screens), Some("pass")) = (
            get("part"),
            get("family"),
            get("image"),
            get("screens"),
            get("result"),
        ) else {
            continue;
        };
        let hex = image.len() == 64 && image.bytes().all(|b| b.is_ascii_hexdigit());
        let all = SCREENS
            .iter()
            .all(|s| screens.split('+').any(|x| x.eq_ignore_ascii_case(s)));
        if hex && all && !part.is_empty() && !family.is_empty() {
            let run = BenchRun {
                part_number: part.to_string(),
                family: family.to_string(),
                image_sha256: image.to_ascii_lowercase(),
                at: format!("{date} {time}"),
            };
            if !out.contains(&run) {
                out.push(run);
            }
        }
    }
    out
}

/// What a bench ECM has to show to be taken as one (ICA-193).
#[derive(Clone, Debug, PartialEq)]
pub struct BenchSession {
    /// Which of `VEHICLE_ADDRESSES` answered (address, answered); one missing from the list was not asked.
    pub presence: Vec<(u32, bool)>,
    /// My typed confirmation.
    pub confirmed: bool,
    /// The VIN it gave (09 02 or F190). One that gave none cannot show it differs from the garage's: it blocks.
    pub vin: Reading<Option<String>>,
    /// Every garage vehicle's VIN.
    pub garage_vins: Vec<String>,
}

/// What the write is for, as one value that drives both the identity gate and the bench gate: there is no way to ask
/// for the truck's bench passes and skip its identity match, or the reverse.
#[derive(Clone, Debug, PartialEq)]
pub enum Subject {
    /// A spare ECU on the bench: the session must be recognized. The image needs no VIN or serial.
    Bench(BenchSession),
    /// The truck (its VIN and serial, ICA-143): the module and the image must both carry exactly these, and bench
    /// passes come first.
    Truck { vin: String, serial: String },
}

#[derive(Clone, Debug, PartialEq)]
pub struct BenchEvidence {
    pub part_number: String,
    pub family: String,
    /// The passing runs found in the action log (`bench_runs`).
    pub runs: Vec<BenchRun>,
    /// A bench flag set by hand: never counted, kept only so a test can show it counts for nothing.
    pub flag_set_by_hand: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Evidence {
    pub subject: Subject,
    pub image: ImageEvidence,
    pub vehicle: VehicleEvidence,
    pub power: PowerEvidence,
    pub link: LinkEvidence,
    pub bench: BenchEvidence,
}

fn same(a: &str, b: &str) -> bool {
    !a.trim().is_empty() && a.trim().eq_ignore_ascii_case(b.trim())
}

fn ranges(r: &[(u32, u32)]) -> String {
    r.iter()
        .map(|(a, b)| format!("{a:#X}-{b:#X}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Every gate over `e`.
pub fn evaluate(e: &Evidence) -> Report {
    let mut gates = Vec::new();
    gates.extend(image_gates(&e.image, &e.bench.part_number, &e.subject));
    gates.extend(vehicle_gates(&e.vehicle));
    gates.extend(power_gates(&e.power));
    gates.extend(link_gates(&e.link));
    gates.extend(bench_gates(&e.bench, &e.subject));
    Report { gates }
}

fn image_gates(i: &ImageEvidence, part_number: &str, subject: &Subject) -> Vec<Gate> {
    let mut g = vec![judge("image", "double read", &i.reads, |r| {
        let hex = |h: &str| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit());
        if hex(&r[0]) && hex(&r[1]) && r[0].eq_ignore_ascii_case(&r[1]) {
            Ok(format!(
                "both reads SHA-256 {}",
                r[0].get(..12).unwrap_or("")
            ))
        } else {
            Err((
                format!("{} / {}", r[0].chars().take(64).collect::<String>(), r[1].chars().take(64).collect::<String>()),
                "the two whole-module reads do not match as two equal SHA-256 hashes (64 hex digits): no verified backup".into(),
            ))
        }
    })];
    let both = match (&i.module, &i.image) {
        (Reading::Got(m), Reading::Got(im)) => Reading::Got((m, im)),
        (Reading::Unreadable(w), _) | (_, Reading::Unreadable(w)) => Reading::Unreadable(w.clone()),
    };
    g.push(judge("image", "identity", &both, |(m, im)| {
        let mut bad = Vec::new();
        if !same(&m.part_number, &im.part_number) {
            bad.push("part number");
        }
        if !same(&m.software_number, &im.software_number) {
            bad.push("software number");
        }
        if !same(&m.calibration_id, &im.calibration_id) {
            bad.push("calibration ID");
        }
        if let Subject::Truck { vin, serial } = subject {
            let is = |a: &Option<String>, want: &str| a.as_deref().is_some_and(|a| same(a, want));
            if !is(&m.vin, vin) || !is(&im.vin, vin) {
                bad.push("VIN (the truck's needs one on both sides, equal to the truck's)");
            }
            if !is(&m.serial, serial) || !is(&im.serial, serial) {
                bad.push("serial (the truck's needs one on both sides, equal to the truck's)");
            }
        }
        let ev = format!(
            "module {} / {}, image {} / {}",
            m.part_number, m.calibration_id, im.part_number, im.calibration_id
        );
        if bad.is_empty() {
            Ok(ev)
        } else {
            Err((ev, format!("does not match: {}", bad.join(", "))))
        }
    }));
    g.push(judge(
        "image",
        "trusted checksums",
        &i.checksums_trusted,
        |t| {
            if *t {
                Ok("checksums corrected and checked for the family".into())
            } else {
                Err((
                    "not trusted".into(),
                    "the image's checksums are not trusted for this family".into(),
                ))
            }
        },
    ));
    g.push(judge("image", "calibration area only", &i.areas, |a| {
        let ev = format!(
            "write {}; calibration {}",
            ranges(&a.write),
            ranges(&a.calibration)
        );
        let inside = |w: &(u32, u32)| {
            w.0 < w.1
                && a.calibration
                    .iter()
                    .any(|c| c.0 <= w.0 && w.1 <= c.1 && c.0 < c.1)
        };
        if !a.write.is_empty() && a.write.iter().all(inside) {
            Ok(ev)
        } else {
            Err((
                ev,
                "a write reaches outside the calibration area (or none is named)".into(),
            ))
        }
    }));
    g.push(judge("image", "way back to stock", &i.way_back, |w| {
        let ev = format!("part {} tested: {}", w.0, w.1);
        if w.1 && same(&w.0, part_number) {
            Ok(ev)
        } else {
            Err((
                ev,
                "no tested way back to stock for this part number".into(),
            ))
        }
    }));
    g
}

fn vehicle_gates(v: &VehicleEvidence) -> Vec<Gate> {
    let zero = |x: &f64| x.is_finite() && *x == 0.0;
    vec![
        judge("vehicle", "parked", &v.parked, |p| {
            if *p {
                Ok("parked".into())
            } else {
                Err(("not parked".into(), "the vehicle must be parked".into()))
            }
        }),
        judge("vehicle", "speed 0", &v.speed_kph, |s| {
            if zero(s) {
                Ok("0 mph".into())
            } else {
                Err((
                    format!("{:.1} mph", s * 0.621_371),
                    "the vehicle must be standing still".into(),
                ))
            }
        }),
        judge("vehicle", "engine off", &v.engine_rpm, |r| {
            if zero(r) {
                Ok("0 rpm".into())
            } else {
                Err((format!("{r:.0} rpm"), "the engine must be off".into()))
            }
        }),
        judge("vehicle", "ignition on", &v.ignition_on, |i| {
            if *i {
                Ok("ignition on".into())
            } else {
                Err(("ignition off".into(), "the ignition must be on".into()))
            }
        }),
    ]
}

/// The battery window judged by itself: Ok with what was seen, or why not.
pub fn battery_window(w: &[VoltSample]) -> Verdict {
    let ev = |lo: f64, hi: f64| format!("{} readings, {lo:.2}-{hi:.2} V", w.len());
    if w.len() < MIN_SAMPLES {
        return Err((
            format!("{} readings", w.len()),
            format!("at least {MIN_SAMPLES} readings are needed to call it steady"),
        ));
    }
    if w.iter().any(|s| !s.volts.is_finite()) {
        return Err((
            "a reading is not a number".into(),
            "unreadable reading".into(),
        ));
    }
    let lo = w.iter().map(|s| s.volts).fold(f64::INFINITY, f64::min);
    let hi = w.iter().map(|s| s.volts).fold(f64::NEG_INFINITY, f64::max);
    let first = w.iter().map(|s| s.at_ms).min().unwrap_or(0);
    let last = w.iter().map(|s| s.at_ms).max().unwrap_or(0);
    if last - first < MIN_SPAN_MS {
        return Err((
            ev(lo, hi),
            format!(
                "the readings span {} ms: at least {MIN_SPAN_MS} ms are needed",
                last - first
            ),
        ));
    }
    if hi > VOLTS_MAX {
        return Err((
            ev(lo, hi),
            format!("the battery rose to {hi:.2} V: above {VOLTS_MAX:.1} V (a charger's swing is refused)"),
        ));
    }
    if lo <= VOLTS_ABOVE {
        return Err((
            ev(lo, hi),
            format!("the battery fell to {lo:.2} V: it must stay above {VOLTS_ABOVE:.1} V"),
        ));
    }
    if hi - lo >= STEADY_SPREAD {
        return Err((
            ev(lo, hi),
            format!(
                "the readings spread {:.2} V: not steady (under {STEADY_SPREAD:.1} V wanted)",
                hi - lo
            ),
        ));
    }
    Ok(ev(lo, hi))
}

fn power_gates(p: &PowerEvidence) -> Vec<Gate> {
    vec![
        judge("power", "battery voltage", &p.window, |w| battery_window(w)),
        judge("power", "computer's battery and AC", &p.laptop, |l| {
            let ev = format!(
                "{}%, {}",
                l.percent,
                if l.on_ac { "on AC" } else { "on battery" }
            );
            if l.percent > LAPTOP_ABOVE && l.on_ac {
                Ok(ev)
            } else {
                Err((
                    ev,
                    format!("the computer needs more than {LAPTOP_ABOVE}% and mains power"),
                ))
            }
        }),
        judge("power", "power guard held", &p.guard_held, |h| {
            if *h {
                Ok("sleep, lid and power keys blocked".into())
            } else {
                Err(("not held".into(), "the computer is not kept awake".into()))
            }
        }),
    ]
}

fn link_gates(l: &LinkEvidence) -> Vec<Gate> {
    let yes = |b: &bool, ok: &str, bad: &str| {
        if *b {
            Ok(ok.to_string())
        } else {
            Err((bad.to_string(), format!("{bad}: never flash that way")))
        }
    };
    vec![
        judge("link", "wired", &l.wired, |b| {
            yes(b, "a cable on USB", "not a cable Linux puts on USB")
        }),
        judge("link", "MX+ unpaired", &l.mx_plus_unpaired, |b| {
            yes(b, "unpaired", "an MX+ is paired")
        }),
        judge("link", "no splitter device", &l.no_splitter_device, |b| {
            yes(b, "none", "a talking Y-splitter device")
        }),
        judge("link", "no WiFlash", &l.no_wiflash, |b| {
            yes(b, "none", "a WiFlash is there")
        }),
        judge("link", "no foreign tester", &l.foreign_requests, |n| {
            if *n == 0 {
                Ok("no foreign diagnostic request heard".into())
            } else {
                Err((
                    format!("{n} heard"),
                    "another tester is talking on the bus".into(),
                ))
            }
        }),
        judge("link", "Read-Only off", &l.read_only, |r| {
            if r.session_floor || r.vehicle_switch {
                Err((
                    format!("floor {}, switch {}", r.session_floor, r.vehicle_switch),
                    "Read-Only is on: no write".into(),
                ))
            } else {
                Ok("off".into())
            }
        }),
    ]
}

fn bench_gates(b: &BenchEvidence, subject: &Subject) -> Vec<Gate> {
    match subject {
        Subject::Truck { .. } => {
            let mut seen: Vec<(&str, &str)> = Vec::new();
            for r in b
                .runs
                .iter()
                .filter(|r| same(&r.part_number, &b.part_number) && same(&r.family, &b.family))
            {
                let k = (r.image_sha256.as_str(), r.at.as_str());
                if !seen.contains(&k) {
                    seen.push(k);
                }
            }
            let n = seen.len();
            let ev = format!(
                "{n} bench pass(es) for {} / {} of {BENCH_PASSES} wanted{}",
                b.part_number,
                b.family,
                if b.flag_set_by_hand {
                    " (a flag set by hand counts for nothing)"
                } else {
                    ""
                }
            );
            let (passed, reason) = if n >= BENCH_PASSES {
                (true, "met".to_string())
            } else {
                (
                    false,
                    format!("fewer than {BENCH_PASSES} bench write passes in the action log for this exact part number and family{}",
                        if b.flag_set_by_hand { " (a flag set by hand is no record)" } else { "" }),
                )
            };
            vec![Gate {
                group: "bench first",
                name: "bench passes before the truck",
                passed,
                evidence: ev,
                reason,
            }]
        }
        Subject::Bench(s) => vec![judge(
            "bench first",
            "bench session",
            &s.vin.clone(),
            |vin| {
                let asked: Vec<u32> = s.presence.iter().map(|p| p.0).collect();
                let missing: Vec<String> = VEHICLE_ADDRESSES
                    .iter()
                    .filter(|a| !asked.contains(a))
                    .map(|a| format!("{a:03X}"))
                    .collect();
                let answered: Vec<String> = s
                    .presence
                    .iter()
                    .filter(|p| p.1)
                    .map(|p| format!("{:03X}", p.0))
                    .collect();
                let ev = format!(
                    "answered: {}; VIN {}",
                    if answered.is_empty() {
                        "none".to_string()
                    } else {
                        answered.join(" ")
                    },
                    match vin {
                        Some(v) => crate::vin::masked(v),
                        None => "none given".into(),
                    }
                );
                if !missing.is_empty() {
                    return Err((
                        ev,
                        format!("not asked: {}: absence is not shown", missing.join(" ")),
                    ));
                }
                if !answered.is_empty() {
                    return Err((
                        ev,
                        "a vehicle's module answered: this is a vehicle, not a bench".into(),
                    ));
                }
                if !s.confirmed {
                    return Err((ev, "my confirmation was not given".into()));
                }
                let Some(v) = vin else {
                    return Err((
                        ev,
                        "it gave no VIN, so it cannot be shown to differ from every garage vehicle's".into(),
                    ));
                };
                let n = crate::vincheck::normal(v);
                if s.garage_vins
                    .iter()
                    .any(|g| crate::vincheck::normal(g) == n)
                {
                    return Err((ev, "its VIN is a garage vehicle's: not a bench ECU".into()));
                }
                Ok(ev)
            },
        )],
    }
}

/// What a transfer ended with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransferEnd {
    /// Every block went.
    Done,
    /// Stopped at a block boundary, after this many whole blocks, with why.
    Stopped { blocks: usize, why: String },
    /// A block itself failed.
    Failed { blocks: usize, why: String },
}

/// Whether a battery reading taken between blocks lets the next one go.
pub fn between_blocks(volts: &Reading<f64>) -> Result<(), String> {
    match volts {
        Reading::Unreadable(w) => Err(format!("the battery cannot be read ({w})")),
        Reading::Got(v) if !v.is_finite() => Err("the battery reading is not a number".into()),
        Reading::Got(v) if *v <= VOLTS_ABOVE => Err(format!(
            "the battery is at {v:.2} V: not above {VOLTS_ABOVE:.1} V"
        )),
        Reading::Got(v) if *v > VOLTS_MAX => Err(format!(
            "the battery is at {v:.2} V: above {VOLTS_MAX:.1} V"
        )),
        Reading::Got(_) => Ok(()),
    }
}

/// Runs `blocks` blocks through `block`, reading the battery with `volts` before each one (so before the first; none
/// is taken after the last, and a call with no blocks reads nothing): a block under way is never cut short, and the transfer stops at the next boundary
/// when the battery dips, rises too far or cannot be read. `block` is the caller's own step (a read in tests); this
/// function writes nothing itself.
pub fn run_blocks(
    blocks: usize,
    volts: &mut dyn FnMut() -> Reading<f64>,
    block: &mut dyn FnMut(usize) -> Result<(), String>,
) -> TransferEnd {
    for n in 0..blocks {
        if let Err(why) = between_blocks(&volts()) {
            return TransferEnd::Stopped { blocks: n, why };
        }
        if let Err(why) = block(n) {
            return TransferEnd::Failed { blocks: n, why };
        }
    }
    TransferEnd::Done
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sha(c: char) -> String {
        c.to_string().repeat(64)
    }

    fn id(vin: &str) -> ModuleId {
        ModuleId {
            part_number: "89661-00000".into(),
            software_number: "SW-1".into(),
            calibration_id: "TESTCAL000001".into(),
            vin: Some(vin.into()),
            serial: Some("SN1".into()),
        }
    }

    fn window(v: &[f64]) -> Vec<VoltSample> {
        v.iter()
            .enumerate()
            .map(|(i, v)| VoltSample {
                at_ms: i as u64 * 1000,
                volts: *v,
            })
            .collect()
    }

    fn truck() -> Subject {
        Subject::Truck {
            vin: crate::sim::VIN.into(),
            serial: "SN1".into(),
        }
    }

    fn run() -> BenchRun {
        BenchRun {
            part_number: "89661-00000".into(),
            family: "SIM".into(),
            image_sha256: sha('a'),
            at: "2026-12-05 10:00:00".into(),
        }
    }

    fn run_at(sec: u32) -> BenchRun {
        BenchRun {
            at: format!("2026-12-05 10:00:{sec:02}"),
            ..run()
        }
    }

    fn good(subject: Subject) -> Evidence {
        Evidence {
            subject,
            image: ImageEvidence {
                reads: Reading::Got([sha('a'), sha('a')]),
                module: Reading::Got(id(crate::sim::VIN)),
                image: Reading::Got(id(crate::sim::VIN)),
                checksums_trusted: Reading::Got(true),
                areas: Reading::Got(Areas {
                    write: vec![(0x1000, 0x2000)],
                    calibration: vec![(0x1000, 0x3000)],
                }),
                way_back: Reading::Got(("89661-00000".into(), true)),
            },
            vehicle: VehicleEvidence {
                parked: Reading::Got(true),
                speed_kph: Reading::Got(0.0),
                engine_rpm: Reading::Got(0.0),
                ignition_on: Reading::Got(true),
            },
            power: PowerEvidence {
                window: Reading::Got(window(&[13.5, 13.5, 13.6, 13.5, 13.5, 13.4])),
                laptop: Reading::Got(LaptopPower {
                    percent: 80,
                    on_ac: true,
                }),
                guard_held: Reading::Got(true),
            },
            link: LinkEvidence {
                wired: Reading::Got(true),
                mx_plus_unpaired: Reading::Got(true),
                no_splitter_device: Reading::Got(true),
                no_wiflash: Reading::Got(true),
                foreign_requests: Reading::Got(0),
                read_only: Reading::Got(ReadOnlyState {
                    session_floor: false,
                    vehicle_switch: false,
                }),
            },
            bench: BenchEvidence {
                part_number: "89661-00000".into(),
                family: "SIM".into(),
                runs: vec![run_at(1), run_at(2), run_at(3)],
                flag_set_by_hand: false,
            },
        }
    }

    fn blocked(e: &Evidence) -> Vec<String> {
        evaluate(e)
            .blocked()
            .iter()
            .map(|g| format!("{}: {}", g.name, g.reason))
            .collect()
    }

    fn only(e: &Evidence, name: &str) -> String {
        let b = blocked(e);
        assert_eq!(b.len(), 1, "{b:?}");
        assert!(b[0].starts_with(name), "{b:?}");
        b[0].clone()
    }

    #[test]
    fn everything_in_order_passes_and_every_gate_says_what_it_saw() {
        let r = evaluate(&good(truck()));
        assert!(r.passed(), "{:?}", r.lines());
        assert!(r
            .gates
            .iter()
            .all(|g| !g.evidence.is_empty() && !g.reason.is_empty()));
        assert_eq!(r.gates.len(), 5 + 4 + 3 + 6 + 1);
    }

    #[test]
    fn each_failing_condition_blocks_with_its_reason() {
        type Change = fn(&mut Evidence);
        let cases: Vec<(&str, &str, Change)> = vec![
            ("double read", "do not match", |e| {
                e.image.reads = Reading::Got([sha('a'), sha('b')])
            }),
            ("identity", "calibration ID", |e| {
                e.image.image = Reading::Got(ModuleId {
                    calibration_id: "OTHERCAL00009".into(),
                    ..id(crate::sim::VIN)
                })
            }),
            ("identity", "VIN", |e| {
                e.image.image = Reading::Got(ModuleId {
                    vin: None,
                    ..id(crate::sim::VIN)
                })
            }),
            ("identity", "serial", |e| {
                e.image.module = Reading::Got(ModuleId {
                    serial: Some("SN2".into()),
                    ..id(crate::sim::VIN)
                })
            }),
            ("trusted checksums", "not trusted", |e| {
                e.image.checksums_trusted = Reading::Got(false)
            }),
            ("calibration area only", "outside", |e| {
                e.image.areas = Reading::Got(Areas {
                    write: vec![(0x0, 0x2000)],
                    calibration: vec![(0x1000, 0x3000)],
                })
            }),
            ("way back", "no tested way back", |e| {
                e.image.way_back = Reading::Got(("89661-00000".into(), false))
            }),
            ("way back", "no tested way back", |e| {
                e.image.way_back = Reading::Got(("89661-99999".into(), true))
            }),
            ("parked", "parked", |e| {
                e.vehicle.parked = Reading::Got(false)
            }),
            ("speed 0", "standing", |e| {
                e.vehicle.speed_kph = Reading::Got(3.0)
            }),
            ("engine off", "engine", |e| {
                e.vehicle.engine_rpm = Reading::Got(750.0)
            }),
            ("ignition on", "ignition", |e| {
                e.vehicle.ignition_on = Reading::Got(false)
            }),
            ("computer's battery", "50%", |e| {
                e.power.laptop = Reading::Got(LaptopPower {
                    percent: 50,
                    on_ac: true,
                })
            }),
            ("computer's battery", "mains", |e| {
                e.power.laptop = Reading::Got(LaptopPower {
                    percent: 90,
                    on_ac: false,
                })
            }),
            ("power guard", "awake", |e| {
                e.power.guard_held = Reading::Got(false)
            }),
            ("wired", "USB", |e| e.link.wired = Reading::Got(false)),
            ("MX+", "paired", |e| {
                e.link.mx_plus_unpaired = Reading::Got(false)
            }),
            ("no splitter", "splitter", |e| {
                e.link.no_splitter_device = Reading::Got(false)
            }),
            ("no WiFlash", "WiFlash", |e| {
                e.link.no_wiflash = Reading::Got(false)
            }),
            ("no foreign", "another tester", |e| {
                e.link.foreign_requests = Reading::Got(2)
            }),
            ("Read-Only", "no write", |e| {
                e.link.read_only = Reading::Got(ReadOnlyState {
                    session_floor: true,
                    vehicle_switch: false,
                })
            }),
            ("Read-Only", "no write", |e| {
                e.link.read_only = Reading::Got(ReadOnlyState {
                    session_floor: false,
                    vehicle_switch: true,
                })
            }),
        ];
        for (name, word, change) in cases {
            let mut e = good(truck());
            change(&mut e);
            let b = only(&e, name);
            assert!(b.contains(word), "{name}: {b}");
        }
    }

    #[test]
    fn a_reading_that_cannot_be_taken_fails_its_gate() {
        type Change = fn(&mut Evidence);
        let u = |s: &str| s.to_string();
        let _ = u;
        let cases: Vec<(&str, Change)> = vec![
            ("double read", |e| e.image.reads = Reading::unread("x")),
            ("identity", |e| e.image.module = Reading::unread("x")),
            ("identity", |e| e.image.image = Reading::unread("x")),
            ("trusted checksums", |e| {
                e.image.checksums_trusted = Reading::unread("x")
            }),
            ("calibration area only", |e| {
                e.image.areas = Reading::unread("x")
            }),
            ("way back", |e| e.image.way_back = Reading::unread("x")),
            ("parked", |e| e.vehicle.parked = Reading::unread("x")),
            ("speed 0", |e| e.vehicle.speed_kph = Reading::unread("x")),
            ("engine off", |e| {
                e.vehicle.engine_rpm = Reading::unread("x")
            }),
            ("ignition on", |e| {
                e.vehicle.ignition_on = Reading::unread("x")
            }),
            ("battery voltage", |e| e.power.window = Reading::unread("x")),
            ("computer's battery", |e| {
                e.power.laptop = Reading::unread("x")
            }),
            ("power guard", |e| e.power.guard_held = Reading::unread("x")),
            ("wired", |e| e.link.wired = Reading::unread("x")),
            ("MX+", |e| e.link.mx_plus_unpaired = Reading::unread("x")),
            ("no splitter", |e| {
                e.link.no_splitter_device = Reading::unread("x")
            }),
            ("no WiFlash", |e| e.link.no_wiflash = Reading::unread("x")),
            ("no foreign", |e| {
                e.link.foreign_requests = Reading::unread("x")
            }),
            ("Read-Only", |e| e.link.read_only = Reading::unread("x")),
        ];
        for (name, change) in cases {
            let mut e = good(truck());
            change(&mut e);
            let b = only(&e, name);
            assert!(b.contains("cannot be read"), "{name}: {b}");
        }
        // NaN readings are no readings
        let mut e = good(truck());
        e.vehicle.speed_kph = Reading::Got(f64::NAN);
        only(&e, "speed 0");
        // a desktop: no battery and mains reading
        let l = laptop_reading(&crate::bench::Laptop::default());
        assert!(matches!(l, Reading::Unreadable(_)));
        let l = laptop_reading(&crate::bench::Laptop {
            on_ac: Some(true),
            battery_percent: Some(77),
        });
        assert_eq!(
            l,
            Reading::Got(LaptopPower {
                percent: 77,
                on_ac: true
            })
        );
    }

    #[test]
    fn unsteady_low_and_too_high_voltage_block() {
        let try_it = |v: &[f64]| {
            let mut e = good(truck());
            e.power.window = Reading::Got(window(v));
            blocked(&e)
        };
        assert!(try_it(&[13.5; 6]).is_empty());
        let b = try_it(&[13.0, 14.0, 13.2, 14.1, 13.0, 14.2]);
        assert!(b[0].contains("not steady"), "{b:?}");
        // a charger's swing
        let b = try_it(&[14.0, 15.0, 16.0, 16.8, 15.5, 14.0]);
        assert!(b[0].contains("above 16.0"), "{b:?}");
        let b = try_it(&[16.4; 6]);
        assert!(b[0].contains("above 16.0"), "{b:?}");
        let b = try_it(&[12.5; 6]);
        assert!(b[0].contains("12.5"), "{b:?}");
        let b = try_it(&[11.9; 6]);
        assert!(b[0].contains("fell"), "{b:?}");
        // too few readings, or too short a span
        assert!(try_it(&[13.5; 3])[0].contains("at least"));
        let mut e = good(truck());
        e.power.window = Reading::Got(
            (0..6)
                .map(|i| VoltSample {
                    at_ms: i * 100,
                    volts: 13.5,
                })
                .collect(),
        );
        assert!(blocked(&e)[0].contains("span"));
    }

    /// A transfer against the simulated bench ECM (ICA-151): the supply sags 0.3 V a reading from 12.8 V, and the
    /// transfer stops at the next block boundary, never inside a block. The blocks are harmless reads.
    #[test]
    fn a_mid_transfer_voltage_dip_stops_at_the_next_block_boundary() {
        use crate::link::Link as _;
        let t = Target::parse("sim:bench:volts=sag").unwrap();
        let (mut link, _) = crate::bench::connect(&t).unwrap();
        let mut done = Vec::new();
        let mut read_volts = || match link.voltage() {
            Some(v) => Reading::Got(v),
            None => Reading::unread("no ATRV"),
        };
        // the connect's reading is the supply's first (12.8 V): fresh ones follow it at 12.5, 12.2 ...
        let end = run_blocks(10, &mut read_volts, &mut |n| {
            done.push(n);
            Ok(())
        });
        match end {
            TransferEnd::Stopped { blocks, why } => {
                assert_eq!(blocks, done.len(), "no block begun after the stop");
                assert!(blocks < 10 && why.contains("V"), "{why}");
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(done, (0..done.len()).collect::<Vec<_>>());
        // steady supply: all blocks go; high supply: none begins; unreadable: none begins
        let (mut steady, _) = crate::bench::connect(&Target::parse("sim:bench").unwrap()).unwrap();
        let mut n = 0;
        let end = run_blocks(
            4,
            &mut || Reading::Got(steady.voltage().unwrap()),
            &mut |_| {
                n += 1;
                Ok(())
            },
        );
        assert_eq!((end, n), (TransferEnd::Done, 4));
        let end = run_blocks(4, &mut || Reading::Got(16.4), &mut |_| panic!("no block"));
        assert!(matches!(end, TransferEnd::Stopped { blocks: 0, .. }));
        let end = run_blocks(4, &mut || Reading::unread("x"), &mut |_| panic!("no block"));
        assert!(matches!(end, TransferEnd::Stopped { blocks: 0, .. }));
        // a block failing ends it, as failed
        let end = run_blocks(4, &mut || Reading::Got(13.5), &mut |n| {
            if n == 2 {
                Err("no".into())
            } else {
                Ok(())
            }
        });
        assert!(matches!(end, TransferEnd::Failed { blocks: 2, .. }));
    }

    /// The gates take no confirmation: whatever a scripted Decide answers (yes, no or nothing), the report is the same,
    /// because `evaluate` has no way to ask one.
    #[test]
    fn gate_results_do_not_depend_on_a_decide() {
        enum Decide {
            Yes,
            No,
            Absent,
        }
        impl Decide {
            fn answer(&self) -> Option<bool> {
                match self {
                    Decide::Yes => Some(true),
                    Decide::No => Some(false),
                    Decide::Absent => None,
                }
            }
        }
        let mut reports = Vec::new();
        for d in [Decide::Yes, Decide::No, Decide::Absent] {
            let _ = d.answer(); // asked of nobody: evaluate takes only the evidence
            let mut e = good(truck());
            e.power.laptop = Reading::Got(LaptopPower {
                percent: 40,
                on_ac: true,
            });
            reports.push(evaluate(&e));
        }
        assert_eq!(reports[0], reports[1]);
        assert_eq!(reports[1], reports[2]);
        assert!(!reports[0].passed());
    }

    #[cfg(unix)]
    #[test]
    fn a_bluetooth_pty_or_symlinked_rfcomm_target_fails_the_wired_gate() {
        let pc = crate::port::tests::laptop();
        let (_master, pty) = crate::port::tests::pty();
        for spec in [
            "bt:AA:BB:CC:DD:EE:FF",
            "tcp:127.0.0.1:35000",
            "/dev/rfcomm0",
            "/dev/obdlink",
            pty.as_str(),
        ] {
            let t = Target::parse(spec).unwrap();
            let mut e = good(truck());
            e.link.wired = wired_reading(&t, &pc);
            only(&e, "wired");
        }
        let t = Target::parse("/dev/ttyUSB0").unwrap();
        let mut e = good(truck());
        e.link.wired = wired_reading(&t, &pc);
        assert!(blocked(&e).is_empty());
    }

    fn line(rest: &str) -> String {
        format!("2026-12-05 10:00:00 {rest}")
    }

    fn pass_line_at(part: &str, family: &str, sec: u32) -> String {
        format!(
            "2026-12-05 10:00:{sec:02} {BENCH_PASS_LOG} part={part} family={family} image={} screens=review+checks+simulate+write+verify result=pass",
            sha('c')
        )
    }

    fn pass_line(part: &str, family: &str) -> String {
        pass_line_at(part, family, 0)
    }

    #[test]
    fn only_action_log_records_of_passing_bench_runs_count() {
        // a hand-set flag with no record fails
        let mut e = good(truck());
        e.bench.runs = vec![];
        e.bench.flag_set_by_hand = true;
        let b = only(&e, "bench passes");
        assert!(b.contains("by hand"), "{b}");
        // fewer than N fail, N pass
        for (n, ok) in [(0, false), (2, false), (3, true), (4, true)] {
            let lines: Vec<String> = (0..n)
                .map(|i| pass_line_at("89661-00000", "SIM", i))
                .collect();
            let mut e = good(truck());
            e.bench.runs = bench_runs(&lines);
            assert_eq!(blocked(&e).is_empty(), ok, "{n}");
        }
        // ICA-194's baseline lines count for nothing, whatever the label says
        let baseline = line(&format!(
            "{}: label x file baseline-20261205T100000Z.toml sha256 abcd",
            crate::bench::BASELINE_LOG
        ));
        let sneaky = line(&format!(
            "{}: label {BENCH_PASS_LOG} part=89661-00000 family=SIM",
            crate::bench::BASELINE_LOG
        ));
        assert!(bench_runs(&[baseline, sneaky]).is_empty());
        // another part number or family, a failed run, a missing screen or a bad hash do not count
        let others = vec![
            pass_line("89661-11111", "SIM"),
            pass_line("89661-00000", "OTHER"),
            pass_line("89661-00000", "SIM").replace("result=pass", "result=fail"),
            pass_line("89661-00000", "SIM").replace("+verify", ""),
            pass_line("89661-00000", "SIM").replace(&sha('c'), "abc"),
        ];
        let runs = bench_runs(&others);
        assert_eq!(runs.len(), 2);
        let mut e = good(truck());
        e.bench.runs = runs;
        assert!(!blocked(&e).is_empty());
    }

    #[test]
    fn a_bench_session_is_recognized_by_silence_confirmation_and_a_strange_vin() {
        let session = |answered: &[u32], confirmed: bool, vin: Option<&str>, garage: &[&str]| {
            Subject::Bench(BenchSession {
                presence: VEHICLE_ADDRESSES
                    .iter()
                    .map(|a| (*a, answered.contains(a)))
                    .collect(),
                confirmed,
                vin: Reading::Got(vin.map(str::to_string)),
                garage_vins: garage.iter().map(|s| s.to_string()).collect(),
            })
        };
        let bench_ok = |p: Subject| {
            let mut e = good(truck());
            e.subject = p;
            blocked(&e)
        };
        let donor = "1HGCM82633A004352";
        assert!(bench_ok(session(&[], true, Some(donor), &[crate::sim::VIN])).is_empty());
        // no VIN given: it cannot be shown to differ from the garage's
        assert!(bench_ok(session(&[], true, None, &[]))[0].contains("no VIN"));
        for a in VEHICLE_ADDRESSES {
            let b = bench_ok(session(&[a], true, Some(donor), &[]));
            assert!(b[0].contains("not a bench"), "{a:X}: {b:?}");
        }
        assert!(bench_ok(session(&[], false, Some(donor), &[]))[0].contains("confirmation"));
        // an ECU reporting a garage vehicle's VIN is not a bench session
        let b = bench_ok(session(
            &[],
            true,
            Some(crate::sim::VIN),
            &[crate::sim::VIN],
        ));
        assert!(b[0].contains("garage vehicle"), "{b:?}");
        // a presence list that left an address out proves nothing
        let mut p = BenchSession {
            presence: vec![(0x7B0, false)],
            confirmed: true,
            vin: Reading::Got(None),
            garage_vins: vec![],
        };
        assert!(bench_ok(Subject::Bench(p.clone()))[0].contains("not asked"));
        // a VIN that cannot be read fails
        p.presence = VEHICLE_ADDRESSES.iter().map(|a| (*a, false)).collect();
        p.vin = Reading::unread("no answer");
        assert!(bench_ok(Subject::Bench(p))[0].contains("cannot be read"));
    }

    #[test]
    fn one_run_logged_three_times_counts_once() {
        let one = pass_line("89661-00000", "SIM");
        let mut e = good(truck());
        e.bench.runs = bench_runs(&[one.clone(), one.clone(), one]);
        assert_eq!(e.bench.runs.len(), 1);
        let b = only(&e, "bench passes");
        assert!(b.contains("fewer than"), "{b}");
        // three runs at three times do count
        e.bench.runs = bench_runs(&[
            pass_line_at("89661-00000", "SIM", 1),
            pass_line_at("89661-00000", "SIM", 2),
            pass_line_at("89661-00000", "SIM", 3),
        ]);
        assert!(blocked(&e).is_empty());
        // identical records handed in directly count once as well
        e.bench.runs = vec![run(), run(), run()];
        only(&e, "bench passes");
    }

    #[test]
    fn a_bench_pass_token_embedded_in_another_line_is_no_record() {
        let img = sha('c');
        let tail = format!("part=89661-00000 family=SIM image={img} screens=review+checks+simulate+write+verify result=pass");
        let forged = [
            line(&format!("note: label x {BENCH_PASS_LOG} {tail}")),
            line(&format!("nickname {BENCH_PASS_LOG} {tail}")),
            format!("{BENCH_PASS_LOG} {tail}"),
            line(&format!(
                "clear: nickname was set to a {BENCH_PASS_LOG} {tail}"
            )),
        ];
        assert!(bench_runs(&forged).is_empty());
        assert_eq!(
            bench_runs(&[line(&format!("{BENCH_PASS_LOG} {tail}"))]).len(),
            1
        );
    }

    #[test]
    fn the_subject_drives_both_the_identity_and_the_bench_gates() {
        // a truck: the VIN and serial must be the truck's on both sides, not merely equal to each other
        let mut e = good(truck());
        let other = ModuleId {
            vin: Some("1HGCM82633A004352".into()),
            ..id(crate::sim::VIN)
        };
        e.image.module = Reading::Got(other.clone());
        e.image.image = Reading::Got(other);
        assert!(only(&e, "identity").contains("VIN"));
        let mut e = good(truck());
        e.image.module = Reading::Got(ModuleId {
            serial: None,
            ..id(crate::sim::VIN)
        });
        e.image.image = e.image.module.clone();
        assert!(only(&e, "identity").contains("serial"));
        // a truck has the VIN gate and the three-pass gate; a bench ECU session cannot skip the identity of the parts
        let mut e = good(truck());
        e.bench.runs.clear();
        only(&e, "bench passes");
        // a bench session with a mismatched part number still blocks on identity
        let mut e = good(Subject::Bench(BenchSession {
            presence: VEHICLE_ADDRESSES.iter().map(|a| (*a, false)).collect(),
            confirmed: true,
            vin: Reading::Got(Some("1HGCM82633A004352".into())),
            garage_vins: vec![crate::sim::VIN.into()],
        }));
        e.bench.runs.clear();
        e.image.image = Reading::Got(ModuleId {
            calibration_id: "OTHERCAL00009".into(),
            ..id(crate::sim::VIN)
        });
        only(&e, "identity");
    }

    #[test]
    fn the_double_read_gate_wants_hex_and_never_panics_on_odd_text() {
        let z = "z".repeat(64);
        let mut e = good(truck());
        e.image.reads = Reading::Got([z.clone(), z]);
        assert!(only(&e, "double read").contains("64 hex"));
        // 64 bytes of multibyte characters
        let m = "\u{e9}".repeat(32);
        assert_eq!(m.len(), 64);
        e.image.reads = Reading::Got([m.clone(), m]);
        only(&e, "double read");
    }

    #[test]
    fn a_transfer_with_no_blocks_reads_nothing() {
        let end = run_blocks(0, &mut || panic!("no reading"), &mut |_| panic!("no block"));
        assert_eq!(end, TransferEnd::Done);
    }
}
