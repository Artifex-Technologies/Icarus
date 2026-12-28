//! Labels for identifiers nothing has named (ICA-129): what the identifiers a sweep found (ICA-126, `discover::sweep`) are,
//! without another tool.
//!
//! **State.** `icarus obd checklist --step N --speed MPH` enters marks through `Checklist::enter` (the speed lock), and
//! `icarus obd dbc [FILE] --reads RUN --frames CAPTURE` runs `label_reads` (features, `guess_scalings`, `propose`) over the
//! unnamed bytes of a run kept by `obd suggest` and `map_frames` over a capture, shows the proposals and keeps them with
//! `store_in`. `icarus data proposals` lists them and `icarus data confirm SET N --name TEXT` writes one into the module-data
//! set its run was read with, under the name I type (`Proposal::field`, `layout`, `confirm_in`). Confirming in the window
//! (ICA-73) and Norn's ranking are not built. On top of what is already built (typed marks while reading, `icarus obd
//! suggest` and `icarus learn`, ICA-89; rules-first naming at r >= 0.98, `naming`, ICA-7) this adds
//!
//! - **per-field features** (`features`): how often a field changes, whether it only rises or only falls, whether it counts
//!   by a fixed step and wraps (a message counter), whether it is zero while the engine is off, and the lag at which it
//!   follows a standard value best;
//! - **scaling guesses** (`guess_scalings`) checked against standard values: x-40 in degrees C or F, rpm as x/4, km/h or
//!   mph against PID 0D, volts against PID 42, x/2.55 as percent, kPa or psi. A guess is made only where the field follows
//!   the standard value within the scaling's step (or 2 % of the value's range), so a different scaling does not fit;
//! - **a fixed, safe checklist for marks** (`Checklist`): shifting P-R-N-D with a foot on the brake, the parking brake set
//!   and the wheels chocked; during a short drive a passenger enters marks, or they are added afterward from the timeline;
//!   the lock while speed is above 0 or cannot be read is the rule of `Checklist::enter` and `Checklist::locked`: a library
//!   rule, until a screen or command enters marks through it;
//! - **passive mapping of broadcast frames** (`map_frames`) with a DBC file I downloaded myself (opendbc's Toyota file):
//!   read at runtime from my own copy only after its license is checked (`load_dbc`), never bundled, never inside a
//!   repository. A proposal made from it names the file's name and SHA-256 (never its folder) as its source.
//!
//! Every result is a **proposal** (`Proposal`): kept with the evidence it rests on, marked "unverified", in Icarus's state
//! folder (`proposals_dir`), never in the repository and never in a vehicle profile. It stays unverified until I confirm it
//! by typing its name; a value named that way is still "not checked" until I have seen it match the vehicle and mark it so
//! (`icarus obd data --check`). Norn is to rank only the ambiguous ones (ICA-72, not built). Nothing in this file sends a
//! request.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The fewest samples a field needs for any feature or guess.
pub const MIN_POINTS: usize = 20;
/// The least correlation of a field with a standard value for a lagged-correlation proposal.
pub const MIN_R: f64 = 0.98;
/// The fewest changes, all of them one way, that make a field a total or a level (`Kind::Total`). A value that changed once
/// moved only one way too, and a real drive holds hundreds of those (ICA-278).
pub const MIN_CHANGES: usize = 6;
/// A reference is used for a sample only when one lies within this many seconds.
pub const MAX_GAP: f64 = 3.0;
/// Below this engine speed (rpm) the engine counts as off.
pub const ENGINE_OFF_RPM: f64 = 50.0;

/// A field over time: (seconds, number).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Series {
    pub t: Vec<f64>,
    pub v: Vec<f64>,
}

impl Series {
    pub fn new(samples: &[(f64, f64)]) -> Series {
        Series {
            t: samples.iter().map(|s| s.0).collect(),
            v: samples.iter().map(|s| s.1).collect(),
        }
    }

    pub fn len(&self) -> usize {
        self.v.len()
    }

    pub fn is_empty(&self) -> bool {
        self.v.is_empty()
    }

    /// The value at `t` by linear interpolation, None when no sample lies within `MAX_GAP` on both sides (or at the end).
    pub fn at(&self, t: f64) -> Option<f64> {
        let i = self.t.partition_point(|x| *x <= t);
        match (i.checked_sub(1), self.t.get(i)) {
            (Some(a), Some(b)) => {
                let (ta, tb) = (self.t[a], *b);
                if tb - ta > 2.0 * MAX_GAP {
                    return None;
                }
                let w = if tb > ta { (t - ta) / (tb - ta) } else { 0.0 };
                Some(self.v[a] + (self.v[i] - self.v[a]) * w)
            }
            (Some(a), None) if t - self.t[a] <= MAX_GAP => Some(self.v[a]),
            (None, Some(b)) if *b - t <= MAX_GAP => Some(self.v[i]),
            _ => None,
        }
    }
}

/// Pearson's r of two equal-length lists; None when either does not vary.
pub fn pearson(a: &[f64], b: &[f64]) -> Option<f64> {
    let n = a.len().min(b.len());
    if n < 3 {
        return None;
    }
    let (ma, mb) = (
        a[..n].iter().sum::<f64>() / n as f64,
        b[..n].iter().sum::<f64>() / n as f64,
    );
    let (mut sab, mut saa, mut sbb) = (0.0, 0.0, 0.0);
    for i in 0..n {
        let (x, y) = (a[i] - ma, b[i] - mb);
        sab += x * y;
        saa += x * x;
        sbb += y * y;
    }
    (saa > 1e-12 && sbb > 1e-12).then(|| sab / (saa * sbb).sqrt())
}

fn median(mut v: Vec<f64>) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    Some(v[v.len() / 2])
}

// ---------------------------------------------------------------------------------------------------------------------
// Features

/// Which way a field only moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    Rising,
    Falling,
}

/// A field that counts by a fixed step.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Counter {
    pub step: f64,
    /// It jumped back down at least once: a counter that wraps.
    pub wraps: bool,
}

/// How a field follows a standard value best.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lagged {
    /// Seconds the field comes after the standard value (negative: before it).
    pub lag: f64,
    pub r: f64,
}

/// What a field's samples say of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Features {
    pub n: usize,
    pub distinct: usize,
    pub min: f64,
    pub max: f64,
    /// How many times it changed value, and how many times a second.
    pub changes: usize,
    pub rate: f64,
    /// Only rises, or only falls (never the other way), and moved at least `MIN_CHANGES` times.
    pub monotone: Option<Way>,
    pub counter: Option<Counter>,
    /// Zero while the engine is off, and hardly ever zero while it runs (at most one sample in ten: a road speed is zero at
    /// every stop, and a value that changed once during the drive began at zero too); Some(false) when it is not so; None
    /// without engine-off samples to judge by.
    pub zero_when_off: Option<bool>,
    pub lagged: Option<Lagged>,
}

/// What a field is, from its features.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Constant,
    /// A message counter (by a fixed step, wrapping or not).
    Counter {
        wraps: bool,
    },
    /// Only rises or only falls with no fixed step: a total, a level, a slow drift.
    Total(Way),
    /// Zero with the engine off: something the running engine makes.
    EngineLinked,
    /// Moves, and follows a standard value (see `lagged`).
    Follows,
    /// Moves, with nothing to say what.
    Analog,
}

impl Features {
    pub fn kind(&self) -> Kind {
        if self.distinct <= 1 {
            Kind::Constant
        } else if let Some(c) = self.counter {
            Kind::Counter { wraps: c.wraps }
        } else if self.zero_when_off == Some(true) {
            Kind::EngineLinked
        } else if self.lagged.is_some_and(|l| l.r.abs() >= MIN_R) {
            Kind::Follows
        } else if let Some(w) = self.monotone {
            Kind::Total(w)
        } else {
            Kind::Analog
        }
    }
}

/// The lags tried, in seconds: from 1 s before to 1 s after the standard value, in tenths.
fn lags() -> impl Iterator<Item = f64> {
    (-10..=10).map(|i| f64::from(i) / 10.0)
}

/// A field's features. `rpm` (the engine speed over the same time) tells when the engine was off; `reference` is a standard
/// value to find the lag against.
pub fn features(s: &Series, rpm: Option<&Series>, reference: Option<&Series>) -> Option<Features> {
    let n = s.len();
    if n < MIN_POINTS || s.t.len() != n {
        return None;
    }
    let span = (s.t[n - 1] - s.t[0]).max(1e-9);
    let min = s.v.iter().copied().fold(f64::INFINITY, f64::min);
    let max = s.v.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let mut seen: Vec<f64> = s.v.clone();
    seen.sort_by(|a, b| a.total_cmp(b));
    seen.dedup();
    let diffs: Vec<f64> = s.v.windows(2).map(|w| w[1] - w[0]).collect();
    let changes = diffs.iter().filter(|d| **d != 0.0).count();
    let monotone = match (
        diffs.iter().any(|d| *d > 0.0),
        diffs.iter().any(|d| *d < 0.0),
    ) {
        _ if changes < MIN_CHANGES => None,
        (true, false) => Some(Way::Rising),
        (false, true) => Some(Way::Falling),
        _ => None,
    };
    // a counter: every change is the same step up (or down), or a jump back that wraps it
    let counter = {
        let mut steps: Vec<f64> = diffs.iter().copied().filter(|d| *d != 0.0).collect();
        steps.sort_by(|a, b| a.total_cmp(b));
        let mode = {
            let mut best = (0usize, 0.0f64);
            let mut i = 0;
            while i < steps.len() {
                let j = steps[i..].iter().take_while(|x| **x == steps[i]).count();
                if j > best.0 {
                    best = (j, steps[i]);
                }
                i += j;
            }
            best.1
        };
        let up = mode > 0.0;
        let wrap = |d: f64| if up { d < 0.0 } else { d > 0.0 };
        let wraps = diffs.iter().filter(|d| wrap(**d)).count();
        let fits = diffs
            .iter()
            .all(|d| *d == 0.0 || (*d - mode).abs() < 1e-9 || wrap(*d));
        // a wrap jumps back to near where the count began: the jump is about the whole span
        let wraps_back = diffs
            .iter()
            .filter(|d| wrap(**d))
            .all(|d| d.abs() >= 0.5 * (max - min));
        (mode != 0.0 && fits && wraps_back && changes >= 3 && mode.abs() <= (max - min) / 4.0)
            .then_some(Counter {
                step: mode,
                wraps: wraps > 0,
            })
    };
    let zero_when_off = rpm.and_then(|r| {
        let (mut off, mut on, mut on_nonzero) = (Vec::new(), 0usize, 0usize);
        for (t, v) in s.t.iter().zip(&s.v) {
            match r.at(*t) {
                Some(x) if x < ENGINE_OFF_RPM => off.push(*v),
                Some(_) => {
                    on += 1;
                    on_nonzero += usize::from(*v != 0.0);
                }
                None => {}
            }
        }
        (off.len() >= 3)
            .then(|| off.iter().all(|v| *v == 0.0) && on > 0 && on_nonzero * 10 >= on * 9)
    });
    let lagged = reference.and_then(|r| {
        lags()
            .filter_map(|lag| {
                let (mut a, mut b) = (Vec::new(), Vec::new());
                for (t, v) in s.t.iter().zip(&s.v) {
                    // the field comes `lag` after the reference: compare it with the reference `lag` earlier
                    if let Some(x) = r.at(*t - lag) {
                        a.push(*v);
                        b.push(x);
                    }
                }
                (a.len() >= MIN_POINTS)
                    .then(|| pearson(&a, &b).map(|r| Lagged { lag, r }))
                    .flatten()
            })
            .max_by(|a, b| a.r.abs().total_cmp(&b.r.abs()))
    });
    Some(Features {
        n,
        distinct: seen.len(),
        min,
        max,
        changes,
        rate: changes as f64 / span,
        monotone,
        counter,
        zero_when_off,
        lagged,
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Scalings

/// A scaling to try: the field's raw number turned into units, and the standard value it should equal in those units.
struct ScalingDef {
    name: &'static str,
    unit: &'static str,
    /// The standard value (PID) it is checked against.
    pid: u8,
    /// What the standard value is called.
    of: &'static str,
    scale: fn(f64) -> f64,
    /// The standard value's number (as the PID decodes it) turned into the same units.
    reference: fn(f64) -> f64,
    /// One step of the scaling's units: no error below this counts.
    step: f64,
}

fn same(x: f64) -> f64 {
    x
}
fn c_to_f(c: f64) -> f64 {
    c * 1.8 + 32.0
}
fn kmh_to_mph(k: f64) -> f64 {
    k * 0.621_371
}
fn kpa_to_psi(k: f64) -> f64 {
    k * 0.145_038
}

const SCALINGS: &[ScalingDef] = &[
    ScalingDef {
        name: "x-40",
        unit: "°C",
        pid: 0x05,
        of: "coolant temperature",
        scale: |x| x - 40.0,
        reference: same,
        step: 1.0,
    },
    ScalingDef {
        name: "x-40",
        unit: "°C",
        pid: 0x0F,
        of: "intake air temperature",
        scale: |x| x - 40.0,
        reference: same,
        step: 1.0,
    },
    ScalingDef {
        name: "x-40",
        unit: "°C",
        pid: 0x5C,
        of: "oil temperature",
        scale: |x| x - 40.0,
        reference: same,
        step: 1.0,
    },
    ScalingDef {
        name: "x-40",
        unit: "°F",
        pid: 0x05,
        of: "coolant temperature",
        scale: |x| x - 40.0,
        reference: c_to_f,
        step: 1.8,
    },
    ScalingDef {
        name: "x-40",
        unit: "°F",
        pid: 0x0F,
        of: "intake air temperature",
        scale: |x| x - 40.0,
        reference: c_to_f,
        step: 1.8,
    },
    ScalingDef {
        name: "x/4",
        unit: "rpm",
        pid: 0x0C,
        of: "engine speed",
        scale: |x| x / 4.0,
        reference: same,
        step: 0.25,
    },
    ScalingDef {
        name: "x",
        unit: "km/h",
        pid: 0x0D,
        of: "road speed",
        scale: same,
        reference: same,
        step: 1.0,
    },
    ScalingDef {
        name: "x",
        unit: "mph",
        pid: 0x0D,
        of: "road speed",
        scale: same,
        reference: kmh_to_mph,
        step: 0.62,
    },
    ScalingDef {
        name: "x/1000",
        unit: "V",
        pid: 0x42,
        of: "control module voltage",
        scale: |x| x / 1000.0,
        reference: same,
        step: 0.001,
    },
    ScalingDef {
        name: "x/10",
        unit: "V",
        pid: 0x42,
        of: "control module voltage",
        scale: |x| x / 10.0,
        reference: same,
        step: 0.1,
    },
    ScalingDef {
        name: "x/2.55",
        unit: "%",
        pid: 0x04,
        of: "engine load",
        scale: |x| x / 2.55,
        reference: same,
        step: 0.4,
    },
    ScalingDef {
        name: "x/2.55",
        unit: "%",
        pid: 0x11,
        of: "throttle position",
        scale: |x| x / 2.55,
        reference: same,
        step: 0.4,
    },
    ScalingDef {
        name: "x/2.55",
        unit: "%",
        pid: 0x2F,
        of: "fuel level",
        scale: |x| x / 2.55,
        reference: same,
        step: 0.4,
    },
    ScalingDef {
        name: "x",
        unit: "kPa",
        pid: 0x0B,
        of: "intake manifold pressure",
        scale: same,
        reference: same,
        step: 1.0,
    },
    ScalingDef {
        name: "x",
        unit: "psi",
        pid: 0x0B,
        of: "intake manifold pressure",
        scale: same,
        reference: kpa_to_psi,
        step: 0.15,
    },
    ScalingDef {
        name: "x/10",
        unit: "psi",
        pid: 0x0B,
        of: "intake manifold pressure",
        scale: |x| x / 10.0,
        reference: kpa_to_psi,
        step: 0.1,
    },
    ScalingDef {
        name: "x",
        unit: "kPa",
        pid: 0x33,
        of: "barometric pressure",
        scale: same,
        reference: same,
        step: 1.0,
    },
];

/// The scaling a proposal names, as a module-data value holds it: (mul, div, add), the value being raw * mul / div + add in
/// `unit`. None for a scaling Icarus does not have. A file kept before 2026-12-23 may say it with more words ("x-40, shown in
/// °F").
pub fn layout(scaling: &str, unit: &str) -> Option<(f64, f64, f64)> {
    let scaling = scaling.split(',').next().unwrap_or(scaling);
    let d = SCALINGS
        .iter()
        .find(|d| d.name == scaling && d.unit == unit)?;
    // every scaling is a straight line: what it adds at 0, and its slope, as the divisor it was written as when below 1
    let add = (d.scale)(0.0);
    let slope = (d.scale)(1.0) - add;
    let tidy = |x: f64| (x * 1e6).round() / 1e6;
    Some(if slope < 1.0 {
        (1.0, tidy(1.0 / slope), add)
    } else {
        (tidy(slope), 1.0, add)
    })
}

/// A scaling that fits.
#[derive(Clone, Debug, PartialEq)]
pub struct ScalingGuess {
    /// "x/4", "x-40": what turns the raw number into `unit`.
    pub scaling: &'static str,
    pub unit: &'static str,
    pub pid: u8,
    /// What the standard value is.
    pub of: &'static str,
    /// The median distance from the standard value in the scaling's units.
    pub error: f64,
    pub r: f64,
    pub points: usize,
}

/// The scalings that turn `raw` into one of the `refs` (standard values by PID, as the PID decodes them: °C, km/h, kPa, V,
/// rpm, percent): the median distance from the standard value is within one step of the scaling or 2 % of the value's range
/// (whichever is more), and the two move together (r of 0.9 or more). The best fit first. A standard value that never moved
/// proves nothing and gives no guess.
pub fn guess_scalings(raw: &Series, refs: &[(u8, Series)]) -> Vec<ScalingGuess> {
    let mut out = Vec::new();
    for d in SCALINGS {
        let Some((_, r)) = refs.iter().find(|(p, _)| *p == d.pid) else {
            continue;
        };
        let (mut a, mut b) = (Vec::new(), Vec::new());
        for (t, v) in raw.t.iter().zip(&raw.v) {
            if let Some(x) = r.at(*t) {
                a.push((d.scale)(*v));
                b.push((d.reference)(x));
            }
        }
        if a.len() < MIN_POINTS {
            continue;
        }
        let (lo, hi) = b
            .iter()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), x| {
                (l.min(*x), h.max(*x))
            });
        if hi - lo <= 1e-9 {
            continue;
        }
        let Some(err) = median(a.iter().zip(&b).map(|(x, y)| (x - y).abs()).collect()) else {
            continue;
        };
        let Some(corr) = pearson(&a, &b) else {
            continue;
        };
        if err <= d.step.max(0.02 * (hi - lo)) && corr >= 0.9 {
            out.push(ScalingGuess {
                scaling: d.name,
                unit: d.unit,
                pid: d.pid,
                of: d.of,
                error: err,
                r: corr,
                points: a.len(),
            });
        }
    }
    out.sort_by(|x, y| (x.error / x.r.max(1e-9)).total_cmp(&(y.error / y.r.max(1e-9))));
    out
}

// ---------------------------------------------------------------------------------------------------------------------
// The checklist

/// Who is entering a mark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Who {
    /// The person at the wheel.
    Driver,
    /// A passenger, while the vehicle moves.
    Passenger,
}

/// One step of the fixed checklist: what is done, and what has to hold first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step {
    /// The mark's name, as `obd suggest` takes it.
    pub mark: &'static str,
    pub words: &'static str,
    /// Only with the vehicle standing: parked, with these precautions.
    pub parked_only: bool,
}

/// The checklist, in order. The shifts are made with a foot on the brake, the parking brake set and the wheels chocked,
/// engine running or not as the vehicle's own rule for moving the lever (never with the vehicle free to roll). The drive
/// steps are marked by a passenger or afterward from the timeline.
pub const STEPS: &[Step] = &[
    Step {
        mark: "park",
        words: "in P: foot on the brake, parking brake set, wheels chocked",
        parked_only: true,
    },
    Step {
        mark: "reverse",
        words: "shift to R: foot on the brake, parking brake set, wheels chocked",
        parked_only: true,
    },
    Step {
        mark: "neutral",
        words: "shift to N: foot on the brake, parking brake set, wheels chocked",
        parked_only: true,
    },
    Step {
        mark: "drive",
        words: "shift to D: foot on the brake, parking brake set, wheels chocked",
        parked_only: true,
    },
    Step {
        mark: "brake",
        words: "press and release the brake pedal",
        parked_only: false,
    },
    Step {
        mark: "left turn signal",
        words: "left turn signal on, then off",
        parked_only: false,
    },
    Step {
        mark: "right turn signal",
        words: "right turn signal on, then off",
        parked_only: false,
    },
    Step {
        mark: "headlights",
        words: "headlights on, then off",
        parked_only: false,
    },
    Step {
        mark: "door open",
        words: "open the driver's door, then close it",
        parked_only: true,
    },
];

/// A mark entered.
#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    /// Seconds from the start of the run.
    pub t: f64,
    pub name: String,
    pub who: Who,
    /// Added afterward from the timeline, not at the time.
    pub afterward: bool,
}

/// The checklist's state: the marks entered so far.
#[derive(Clone, Debug, Default)]
pub struct Checklist {
    pub marks: Vec<Mark>,
}

impl Checklist {
    /// Whether the checklist's screen is locked: road speed above 0, or not readable (a speed nobody can read is one
    /// nobody can say is 0).
    pub fn locked(speed_kmh: Option<f64>) -> bool {
        !matches!(speed_kmh, Some(s) if s <= 0.0)
    }

    /// A mark of step `step` at `t`, as `who` enters it with the vehicle at `speed_kmh`. The driver's screen is locked
    /// while the speed is above 0 or unreadable; a passenger may mark any step that does not need the vehicle standing;
    /// a step that needs it (the shifts, the door) is refused to everyone while it moves.
    pub fn enter(
        &mut self,
        step: usize,
        t: f64,
        who: Who,
        speed_kmh: Option<f64>,
    ) -> Result<(), String> {
        let s = STEPS.get(step).ok_or("no such step")?;
        if Self::locked(speed_kmh) {
            if s.parked_only {
                return Err(format!(
                    "\"{}\" is for a standing vehicle: the checklist is locked while the speed is above 0 or cannot be read",
                    s.mark
                ));
            }
            if who == Who::Driver {
                return Err(
                    "the checklist is locked while the speed is above 0 or cannot be read: a passenger enters marks during a drive, or they are added afterward from the timeline"
                        .into(),
                );
            }
        }
        self.marks.push(Mark {
            t,
            name: s.mark.into(),
            who,
            afterward: false,
        });
        Ok(())
    }

    /// A mark added afterward from the timeline (the time of something seen in the run): no vehicle is moving for it.
    pub fn add_afterward(&mut self, step: usize, t: f64) -> Result<(), String> {
        let s = STEPS.get(step).ok_or("no such step")?;
        self.marks.push(Mark {
            t,
            name: s.mark.into(),
            who: Who::Passenger,
            afterward: true,
        });
        Ok(())
    }

    /// The marks as `naming::suggest_marks` takes them: (seconds, name).
    pub fn for_naming(&self) -> Vec<(f64, String)> {
        self.marks.iter().map(|m| (m.t, m.name.clone())).collect()
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Proposals

/// What is stored for a field nothing has named.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Proposal {
    /// "7E0 221F06 byte 1", "CAN 1A0 bytes 2-3".
    pub place: String,
    /// The module-data set the run was read with ("" for a capture's transcript, and for a broadcast frame's).
    #[serde(default)]
    pub set: String,
    /// What it is proposed to be: "engine speed", "message counter".
    pub what: String,
    /// Where the proposal comes from: "features and scalings from a drive", or the DBC file it was made from.
    pub source: String,
    #[serde(default)]
    pub scaling: Option<String>,
    #[serde(default)]
    pub unit: String,
    /// What it rests on, in words.
    pub evidence: Vec<String>,
    /// "unverified" until I confirm it (`confirm_in`), then "confirmed" with the day and the value it became.
    pub status: String,
    /// More than one proposal fits the place: for Norn to rank (ICA-72).
    #[serde(default)]
    pub ambiguous: bool,
    /// The file of reads it was made from (its sha256; "" for one kept before ICA-303): read again, it judges its own
    /// proposals anew (`drop_old_in`).
    #[serde(default)]
    pub run: String,
}

pub const UNVERIFIED: &str = "unverified";
/// An unconfirmed proposal that its own drive, read again, no longer makes. It keeps its place in the file, so the others'
/// numbers stay, and is not listed; made again, it is unverified again.
pub const DROPPED: &str = "not made again";

/// Where a proposal made from a module's answers sits: `byte` and `bytes` count the answer's data, after the echo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    /// The module's label ("7E0", "750.2A").
    pub module: String,
    /// The request ("22 1F06").
    pub request: String,
    pub byte: usize,
    pub bytes: usize,
}

impl Proposal {
    /// The module, request and bytes this proposal is about ("7E0 22 1F06 bytes 0-1"), or why it is about none: a broadcast
    /// frame's ("CAN 1A0 byte 3") is read by no request.
    pub fn field(&self) -> Result<Field, String> {
        if self.place.starts_with("CAN ") {
            return Err(
                "it is about a frame on the bus, which nothing asks for: it is only to read, and goes in no module-data set"
                    .into(),
            );
        }
        let read = || {
            let (head, at) = self.place.rsplit_once(" byte")?;
            let (module, request) = head.split_once(' ')?;
            let (first, last) = match at.strip_prefix("s ") {
                Some(range) => {
                    let (a, b) = range.split_once('-')?;
                    (a.parse().ok()?, b.parse().ok()?)
                }
                None => {
                    let at: usize = at.strip_prefix(' ')?.parse().ok()?;
                    (at, at)
                }
            };
            (first <= last && last < icarus_core::moddata::MAX_BYTES).then(|| Field {
                module: module.into(),
                request: request.into(),
                byte: first,
                bytes: last - first + 1,
            })
        };
        read().ok_or_else(|| {
            format!(
                "its place {:?} is not a module, a request and bytes of its answer, as Icarus writes one",
                self.place
            )
        })
    }

    /// What is proposed, in one line: "7E0 22 1F06 bytes 0-1: engine speed as x/4 rpm [unverified; read with the set truck;
    /// source: ...] (ambiguous)".
    pub fn line(&self) -> String {
        format!(
            "{}: {}{} [{}; {}source: {}]{}",
            self.place,
            self.what,
            self.scaling
                .as_ref()
                .map(|s| format!(" as {s} {}", self.unit))
                .unwrap_or_default(),
            self.status,
            if self.set.is_empty() {
                String::new()
            } else {
                format!("read with the set {}; ", self.set)
            },
            self.source,
            if self.ambiguous { " (ambiguous)" } else { "" }
        )
    }

    fn new(place: &str, what: &str, source: &str, evidence: Vec<String>) -> Proposal {
        Proposal {
            place: place.into(),
            set: String::new(),
            what: what.into(),
            source: source.into(),
            scaling: None,
            unit: String::new(),
            evidence,
            status: UNVERIFIED.into(),
            ambiguous: false,
            run: String::new(),
        }
    }
}

/// Proposals for one field from its features and scaling guesses. The first (best) scaling is the proposal; several guesses
/// that fit are all kept in the evidence and the proposal is marked ambiguous. A scaling that fits goes before a count: a
/// coolant temperature warming up a degree at a time goes up by one each time too (ICA-278).
pub fn propose(place: &str, f: &Features, guesses: &[ScalingGuess]) -> Vec<Proposal> {
    const SRC: &str = "features and scalings from a drive";
    let mut out = Vec::new();
    match f.kind() {
        Kind::Counter { wraps } if guesses.is_empty() => out.push(Proposal::new(
            place,
            "message counter",
            SRC,
            vec![format!(
                "changes by {:+} each time{}; {} values over {} samples",
                f.counter.map_or(0.0, |c| c.step),
                if wraps { " and wraps" } else { "" },
                f.distinct,
                f.n
            )],
        )),
        Kind::Constant => {}
        _ => {
            if let Some(g) = guesses.first() {
                let mut p = Proposal::new(
                    place,
                    g.of,
                    SRC,
                    vec![format!(
                        "as {} {}: median distance {:.2} {} from standard value {:02X} over {} samples (r {:.3})",
                        g.scaling, g.unit, g.error, g.unit, g.pid, g.points, g.r
                    )],
                );
                p.scaling = Some(g.scaling.into());
                p.unit = g.unit.into();
                if let Some(l) = f.lagged {
                    p.evidence
                        .push(format!("best lag {:+.1} s (r {:.3})", l.lag, l.r));
                }
                p.ambiguous = guesses.len() > 1;
                for other in &guesses[1..] {
                    p.evidence.push(format!(
                        "also fits {} as {} {}",
                        other.of, other.scaling, other.unit
                    ));
                }
                out.push(p);
            } else if f.kind() == Kind::EngineLinked {
                out.push(Proposal::new(
                    place,
                    "something the running engine makes",
                    SRC,
                    vec![format!("zero with the engine off, {} values", f.distinct)],
                ));
            } else if let Kind::Total(w) = f.kind() {
                out.push(Proposal::new(
                    place,
                    "a total or a level that only moves one way",
                    SRC,
                    vec![format!(
                        "only {} ({} to {})",
                        if w == Way::Rising { "rises" } else { "falls" },
                        f.min,
                        f.max
                    )],
                ));
            }
        }
    }
    out
}

/// Where proposals are kept: `$XDG_STATE_HOME/icarus/proposals`, else `~/.local/state/icarus/proposals` (through
/// `crate::env`). Never the repository.
pub fn proposals_dir() -> Option<PathBuf> {
    crate::env("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| crate::env("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .map(|d| d.join("icarus/proposals"))
}

/// A file with anything else in it is not one Icarus wrote, and is left as it is.
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(default, rename = "proposal")]
    proposals: Vec<Proposal>,
}

/// The file `name` is kept in, for a plain name only (it never leaves `dir`).
fn file_of(dir: &Path, name: &str) -> Result<PathBuf, String> {
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(format!("{name:?} is not a plain name for proposals"));
    }
    Ok(dir.join(format!("{name}.toml")))
}

/// Writes `proposals` over `path`, whole or not at all.
fn write(path: &Path, proposals: Vec<Proposal>) -> Result<(), String> {
    let text = toml::to_string_pretty(&File { proposals }).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("toml.new");
    std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
}

/// Whether two proposals say the same of the same place.
fn same_proposal(a: &Proposal, b: &Proposal) -> bool {
    (&a.set, &a.place, &a.what, &a.source) == (&b.set, &b.place, &b.what, &b.source)
}

/// What `store_in` did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stored {
    pub path: PathBuf,
    /// How many of the proposals given are kept there as given.
    pub kept: usize,
    /// How many were left out because the same one is confirmed there already.
    pub confirmed: usize,
}

/// Keeps `proposals` in `dir` as `NAME.toml`, added to the ones kept there. One for the same set, place, what and source
/// replaces the old one where it stood, so a number read in the list stays that proposal's; one I confirmed stays as it is.
/// Refused inside a git working tree, for a name that is not plain, for a proposal not marked unverified, and over a file
/// that cannot be read (it may hold confirmed ones).
pub fn store_in(dir: &Path, name: &str, proposals: &[Proposal]) -> Result<Stored, String> {
    let path = file_of(dir, name)?;
    if let Some(p) = proposals.iter().find(|p| p.status != UNVERIFIED) {
        return Err(format!(
            "{} {}: a proposal is stored unverified, and stays so until I confirm it",
            p.place, p.what
        ));
    }
    crate::backup::outside_repo(dir, "proposals")?;
    let mut all = load_in(dir, name)?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let (mut kept, mut confirmed) = (0, 0);
    for p in proposals {
        match all.iter_mut().find(|q| same_proposal(q, p)) {
            Some(q) if q.status != UNVERIFIED && q.status != DROPPED => {
                confirmed += 1;
                continue;
            }
            Some(q) => *q = p.clone(),
            None => all.push(p.clone()),
        }
        kept += 1;
    }
    write(&path, all)?;
    Ok(Stored {
        path,
        kept,
        confirmed,
    })
}

/// Marks the unconfirmed proposals of `NAME.toml` made from the drive `run` that reading it again (`found`) no longer makes
/// (`DROPPED`), and says how many (ICA-303). Those about frames on the bus are judged only when `frames` were read too.
pub fn drop_old_in(
    dir: &Path,
    name: &str,
    run: &str,
    frames: bool,
    found: &[Proposal],
) -> Result<usize, String> {
    let path = file_of(dir, name)?;
    crate::backup::outside_repo(dir, "proposals")?;
    let mut all = load_in(dir, name)?;
    let mut dropped = 0;
    for q in &mut all {
        let judged = !run.is_empty()
            && q.run == run
            && q.status == UNVERIFIED
            && (frames || !q.place.starts_with("CAN "));
        if judged && !found.iter().any(|p| same_proposal(q, p)) {
            q.status = DROPPED.into();
            dropped += 1;
        }
    }
    if dropped > 0 {
        write(&path, all)?;
    }
    Ok(dropped)
}

/// The proposals kept as `NAME.toml` in `dir`, in the order they are numbered (from 1); none when there is no such file.
pub fn load_in(dir: &Path, name: &str) -> Result<Vec<Proposal>, String> {
    let path = file_of(dir, name)?;
    match std::fs::read_to_string(&path) {
        Ok(t) => toml::from_str::<File>(&t)
            .map(|f| f.proposals)
            .map_err(|e| {
                format!(
                    "{}: not a file of proposals ({}). It is left as it is: move it away to begin a new one, or keep them \
                     under another name (--store NAME)",
                    path.display(),
                    e.message()
                )
            }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// The names proposals are kept under in `dir`, sorted.
pub fn names_in(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(dir)
        .map(|d| {
            d.flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "toml"))
                .filter_map(|p| p.file_stem()?.to_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

/// Proposal `n` (from 1) of `NAME.toml`.
pub fn get_in(dir: &Path, name: &str, n: usize) -> Result<Proposal, String> {
    let all = load_in(dir, name)?;
    if all.is_empty() {
        return Err(no_such(dir, name));
    }
    n.checked_sub(1)
        .and_then(|i| all.get(i))
        .cloned()
        .ok_or_else(|| format!("no proposal {n}: {name} holds 1 to {}", all.len()))
}

/// That nothing is kept as `name`, and what is.
pub fn no_such(dir: &Path, name: &str) -> String {
    let names = names_in(dir);
    if names.is_empty() {
        "no proposals kept yet (icarus obd dbc --reads RUN makes them, RUN being a file icarus obd suggest kept)".into()
    } else {
        format!(
            "no proposals are kept as {name}: --store takes {}",
            names.join(", ")
        )
    }
}

/// Marks proposal `n` of `NAME.toml` confirmed, `became` saying the day and the value it is now; gives it back so marked.
/// Whether it may be is the caller's to know: the set says whether those bytes are named.
pub fn confirm_in(dir: &Path, name: &str, n: usize, became: &str) -> Result<Proposal, String> {
    let mut p = get_in(dir, name, n)?;
    p.status = format!("confirmed {became}");
    let mut all = load_in(dir, name)?;
    all[n - 1] = p.clone();
    write(&file_of(dir, name)?, all)?;
    Ok(p)
}

// ---------------------------------------------------------------------------------------------------------------------
// Broadcast frames and a DBC file

/// A broadcast frame heard, passively.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub t: f64,
    pub id: u32,
    pub data: Vec<u8>,
}

/// A signal of a DBC message.
#[derive(Clone, Debug, PartialEq)]
pub struct Signal {
    pub name: String,
    pub start: usize,
    pub len: usize,
    /// Motorola byte order (`@0`).
    pub big_endian: bool,
    pub signed: bool,
    pub factor: f64,
    pub offset: f64,
    pub unit: String,
}

impl Signal {
    /// The physical value in `data`, None when the frame is too short.
    pub fn value(&self, data: &[u8]) -> Option<f64> {
        let mut raw: u64 = 0;
        let mut pos = self.start;
        for i in 0..self.len {
            let byte = *data.get(pos / 8)?;
            let bit = u64::from((byte >> (pos % 8)) & 1);
            if self.big_endian {
                raw = (raw << 1) | bit;
                pos = if pos.is_multiple_of(8) {
                    pos + 15
                } else {
                    pos - 1
                };
            } else {
                raw |= bit << i;
                pos += 1;
            }
        }
        let n = if self.signed && self.len < 64 && raw >> (self.len - 1) & 1 == 1 {
            (raw as i64 - (1i64 << self.len)) as f64
        } else {
            raw as f64
        };
        Some(n * self.factor + self.offset)
    }
}

/// A DBC message.
#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub id: u32,
    pub name: String,
    pub signals: Vec<Signal>,
}

/// A DBC file read from my own copy: where it is, its license, and its messages.
#[derive(Clone, Debug, PartialEq)]
pub struct Dbc {
    /// The file's name, without its folder (a path would carry my home folder): a proposal made from this names it.
    pub file: String,
    /// The SHA-256 of the file, in hex: which copy a proposal came from.
    pub sha256: String,
    pub license: String,
    pub messages: Vec<Message>,
}

/// The messages of a DBC file's text: `BO_ id name: dlc sender` and the `SG_` lines under it. A multiplexed signal is left
/// out, as is anything else this does not read.
pub fn parse_dbc(text: &str) -> Vec<Message> {
    let mut out: Vec<Message> = Vec::new();
    for line in text.lines() {
        let l = line.trim();
        if let Some(rest) = l.strip_prefix("BO_ ") {
            let mut w = rest.split_whitespace();
            let (Some(id), Some(name)) = (w.next(), w.next()) else {
                continue;
            };
            let Ok(id) = id.parse::<u64>() else { continue };
            out.push(Message {
                // bit 31 marks a 29-bit ID
                id: (id & 0x1FFF_FFFF) as u32,
                name: name.trim_end_matches(':').into(),
                signals: Vec::new(),
            });
        } else if let Some(rest) = l.strip_prefix("SG_ ") {
            let Some((head, tail)) = rest.split_once(':') else {
                continue;
            };
            if head.split_whitespace().count() != 1 {
                continue;
            }
            let t = tail.trim();
            let Some((layout, after)) = t.split_once(' ') else {
                continue;
            };
            let Some((start, rest)) = layout.split_once('|') else {
                continue;
            };
            let Some((len, order)) = rest.split_once('@') else {
                continue;
            };
            let (Ok(start), Ok(len)) = (start.parse::<usize>(), len.parse::<usize>()) else {
                continue;
            };
            let Some(scale) = after.trim().strip_prefix('(') else {
                continue;
            };
            let Some((nums, after)) = scale.split_once(')') else {
                continue;
            };
            let Some((f, o)) = nums.split_once(',') else {
                continue;
            };
            let (Ok(factor), Ok(offset)) = (f.trim().parse::<f64>(), o.trim().parse::<f64>())
            else {
                continue;
            };
            let unit = after
                .split('"')
                .nth(1)
                .map(str::to_string)
                .unwrap_or_default();
            if len == 0 || len > 64 {
                continue;
            }
            if let Some(m) = out.last_mut() {
                m.signals.push(Signal {
                    name: head.trim().into(),
                    start,
                    len,
                    big_endian: order.starts_with('0'),
                    signed: order.ends_with('-'),
                    factor,
                    offset,
                    unit,
                });
            }
        }
    }
    out
}

/// The license an SPDX identifier names, matched whole (never as part of a word): None for one I do not know. The two
/// copyleft kinds say so: I only read my own copy and copy nothing out of it.
fn spdx_license(id: &str) -> Option<&'static str> {
    Some(match id.to_ascii_lowercase().as_str() {
        "mit" => "MIT",
        "apache-2.0" => "Apache-2.0",
        "bsd-2-clause" | "bsd-3-clause" => "BSD",
        "cc0-1.0" => "CC0-1.0",
        "lgpl-2.1" | "lgpl-2.1-only" | "lgpl-2.1-or-later" | "lgpl-3.0" | "lgpl-3.0-only"
        | "lgpl-3.0-or-later" => {
            "LGPL (copyleft: read from my own copy only, nothing copied or bundled)"
        }
        "gpl-2.0" | "gpl-2.0-only" | "gpl-2.0-or-later" | "gpl-3.0" | "gpl-3.0-only"
        | "gpl-3.0-or-later" => {
            "GPL (copyleft: read from my own copy only, nothing copied or bundled)"
        }
        _ => return None,
    })
}

/// The license `text` states: an SPDX line whose every identifier I know (whole identifiers, joined by OR or AND), else
/// the wording of a license's own text.
fn license_of(text: &str) -> Option<&'static str> {
    let t = text.to_ascii_lowercase();
    if let Some(i) = t.find("spdx-license-identifier:") {
        let line = t[i + 24..].lines().next().unwrap_or("");
        let ids: Vec<&str> = line
            .split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '*' | '/'))
            .filter(|w| !w.is_empty() && !matches!(*w, "or" | "and"))
            .collect();
        if let Some(first) = ids.first() {
            return ids
                .iter()
                .all(|w| spdx_license(w).is_some())
                .then(|| spdx_license(first))
                .flatten();
        }
    }
    if t.contains("permission is hereby granted, free of charge") {
        Some("MIT")
    } else if t.contains("apache license") && t.contains("version 2.0") {
        Some("Apache-2.0")
    } else if t.contains("gnu lesser general public license") {
        spdx_license("lgpl-3.0")
    } else if t.contains("gnu general public license") {
        spdx_license("gpl-3.0")
    } else if t.contains("redistribution and use in source and binary forms") {
        Some("BSD")
    } else if t.contains("cc0 1.0") || t.contains("public domain dedication") {
        Some("CC0-1.0")
    } else {
        None
    }
}

/// Whether a license text is the one of the project whose file this is (opendbc, by comma.ai): an unrelated license file
/// that happens to lie in a folder above the file proves nothing about it.
fn names_the_project(text: &str) -> bool {
    let t = text.to_ascii_lowercase();
    t.contains("opendbc") || t.contains("comma.ai")
}

/// The license of a DBC file: from the file's own first lines (an SPDX line, or a license's wording), else from a license
/// file in its own folder, or in the folders above it up to the project's root (the folder named for opendbc), that names
/// the project. Err when none is found or the one found is not one I know: the file is not read then.
pub fn dbc_license(file: &Path) -> Result<String, String> {
    let head = std::fs::read_to_string(file)
        .map_err(|e| format!("{}: {e}", file.display()))?
        .lines()
        .take(40)
        .collect::<Vec<_>>()
        .join("\n");
    if let Some(l) = license_of(&head) {
        return Ok(l.into());
    }
    let path = file.canonicalize().map_err(|e| e.to_string())?;
    // the folders above the file up to the project's root: the highest one named for opendbc within four levels; with
    // none named so, only its own folder
    let up: Vec<&Path> = path.ancestors().skip(1).take(4).collect();
    let named = |d: &&Path| {
        d.file_name().is_some_and(|n| {
            n.to_string_lossy()
                .to_ascii_lowercase()
                .starts_with("opendbc")
        })
    };
    let dirs = match up.iter().rposition(named) {
        Some(root) => &up[..=root],
        None => &up[..up.len().min(1)],
    };
    for d in dirs.iter() {
        let Ok(rd) = std::fs::read_dir(d) else {
            continue;
        };
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_ascii_lowercase();
            if n.starts_with("license") || n.starts_with("licence") || n.starts_with("copying") {
                if let Ok(t) = std::fs::read_to_string(e.path()) {
                    let t: String = t.chars().take(4000).collect();
                    if names_the_project(&t) {
                        if let Some(l) = license_of(&t) {
                            return Ok(l.into());
                        }
                    }
                }
            }
        }
    }
    Err(format!(
        "no license I know found for {} (not in its own first lines, nor in a license file naming opendbc in its folder or the project's): it is not read",
        file.display()
    ))
}

/// A DBC file from my own copy, read now: outside any git working tree (it is never kept in a repository), its license
/// checked first, then parsed. Nothing is bundled and nothing is copied. Only the file's name and its SHA-256 are kept
/// (a proposal names them), never the folder it lies in.
pub fn load_dbc(file: &Path) -> Result<Dbc, String> {
    crate::backup::outside_repo(file, "a DBC file")?;
    let license = dbc_license(file)?;
    let bytes = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let text = String::from_utf8_lossy(&bytes);
    let messages = parse_dbc(&text);
    if messages.is_empty() {
        return Err(format!("{}: no messages in it I can read", file.display()));
    }
    Ok(Dbc {
        file: file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        sha256: icarus_core::moddata::sha256_hex(&bytes),
        license,
        messages,
    })
}

/// Passive mapping of broadcast frames: what the signals of the frames are, from the frames alone (their bytes' features and
/// scalings against `refs`, the standard values heard over the same time) and, with a DBC file, from its names, kept only
/// where the signal follows a standard value (r of `MIN_R` or more over `MIN_POINTS` samples or more). A proposal from the
/// DBC names the file; none is ever written into a profile.
pub fn map_frames(frames: &[Frame], refs: &[(u8, Series)], dbc: Option<&Dbc>) -> Vec<Proposal> {
    let mut out = Vec::new();
    let mut ids: Vec<u32> = frames.iter().map(|f| f.id).collect();
    ids.sort_unstable();
    ids.dedup();
    for id in ids {
        let of: Vec<&Frame> = frames.iter().filter(|f| f.id == id).collect();
        let place = |what: String| format!("CAN {id:03X} {what}");
        if let Some(m) = dbc.and_then(|d| d.messages.iter().find(|m| m.id == id)) {
            let d = dbc.expect("a message came from it");
            for sig in &m.signals {
                let s = Series::new(
                    &of.iter()
                        .filter_map(|f| sig.value(&f.data).map(|v| (f.t, v)))
                        .collect::<Vec<_>>(),
                );
                for (pid, r) in refs {
                    let (mut a, mut b) = (Vec::new(), Vec::new());
                    for (t, v) in s.t.iter().zip(&s.v) {
                        if let Some(x) = r.at(*t) {
                            a.push(*v);
                            b.push(x);
                        }
                    }
                    if a.len() < MIN_POINTS {
                        continue;
                    }
                    if let Some(c) = pearson(&a, &b).filter(|c| c.abs() >= MIN_R) {
                        let mut p = Proposal::new(
                            &place(format!("signal {}", sig.name)),
                            &format!("{} (standard value {pid:02X})", sig.name),
                            &format!(
                                "DBC file {} (sha256 {}, license {}), message {}",
                                d.file, d.sha256, d.license, m.name
                            ),
                            vec![format!(
                                "the DBC names it {} in {}; it follows standard value {pid:02X} over {} samples (r {c:.3})",
                                sig.name,
                                m.name,
                                a.len()
                            )],
                        );
                        p.unit = sig.unit.clone();
                        out.push(p);
                    }
                }
            }
            continue;
        }
        // no DBC for it: its bytes as fields of their own
        let samples: Vec<(f64, &[u8])> = of.iter().map(|f| (f.t, f.data.as_slice())).collect();
        out.extend(label_bytes(
            &format!("CAN {id:03X}"),
            &samples,
            &|_| false,
            refs,
        ));
    }
    out
}

/// The standard values of a run as `refs` for `features`, `guess_scalings` and `map_frames`: (PID, its reads as (seconds,
/// value in the units the PID decodes to)).
pub fn refs_of(standard: &[(u8, Vec<(f64, f64)>)]) -> Vec<(u8, Series)> {
    standard
        .iter()
        .map(|(pid, reads)| (*pid, Series::new(reads)))
        .collect()
}

/// Proposals for the bytes of one request's answers that nothing names (`named`: first byte and count of each named
/// value, left out), `reads` being (seconds, the answer's data): `label_bytes`. `place` is "7E0 22 1F06"; nothing is sent.
pub fn label_reads(
    place: &str,
    named: &[(usize, usize)],
    reads: &[(f64, Vec<u8>)],
    refs: &[(u8, Series)],
) -> Vec<Proposal> {
    let covered = |b: usize| named.iter().any(|(s, n)| b >= *s && b < s + n);
    let samples: Vec<(f64, &[u8])> = reads.iter().map(|(t, d)| (*t, d.as_slice())).collect();
    label_bytes(place, &samples, &covered, refs)
}

/// The proposals for the bytes of one message, `samples` being (seconds, its bytes). Each byte, and each two beside each
/// other, is a field of its own, run through `features`, `guess_scalings` and `propose`. A two-byte value need not begin on
/// an even byte. Bytes `covered` are left out. A byte and the two bytes it
/// is part of, or two pairs that share a byte, are one proposal when one of them says it all (ICA-278):
/// - two bytes whose first never moves are their second byte;
/// - two bytes that moved hardly more often than the first of them are that first byte, and what comes after it is another
///   value; when they moved clearly more often, all one way, they are one number, and neither byte is proposed by itself;
/// - a standard value found (a scaling fits) goes before a count or a total beside it;
/// - of two pairs proposed as the same thing, the one that changed more often stays.
fn label_bytes(
    place: &str,
    samples: &[(f64, &[u8])],
    covered: &dyn Fn(usize) -> bool,
    refs: &[(u8, Series)],
) -> Vec<Proposal> {
    let rpm = refs.iter().find(|(p, _)| *p == 0x0C).map(|(_, s)| s);
    let width = samples.iter().map(|s| s.1.len()).min().unwrap_or(0);
    // what the `bytes` bytes from `first` on did, and what they are proposed to be
    let field = |first: usize, bytes: usize| -> (usize, Option<Proposal>) {
        if first + bytes > width || (first..first + bytes).any(covered) {
            return (0, None);
        }
        let number = |d: &[u8]| {
            d[first..first + bytes]
                .iter()
                .fold(0.0, |n, b| n * 256.0 + f64::from(*b))
        };
        let s = Series::new(
            &samples
                .iter()
                .map(|(t, d)| (*t, number(d)))
                .collect::<Vec<_>>(),
        );
        let Some(f) = features(&s, rpm, None) else {
            return (0, None);
        };
        let at = match bytes {
            1 => format!("{place} byte {first}"),
            _ => format!("{place} bytes {first}-{}", first + bytes - 1),
        };
        let p = propose(&at, &f, &guess_scalings(&s, refs));
        (f.changes, p.into_iter().next())
    };
    let mut one: Vec<(usize, Option<Proposal>)> = (0..width).map(|b| field(b, 1)).collect();
    let mut two: Vec<(usize, Option<Proposal>)> = (0..width).map(|b| field(b, 2)).collect();
    let known = |p: &Option<Proposal>| p.as_ref().is_some_and(|p| p.scaling.is_some());
    let same = |a: &Option<Proposal>, b: &Option<Proposal>| match (a, b) {
        (Some(a), Some(b)) => (&a.what, &a.scaling, &a.unit) == (&b.what, &b.scaling, &b.unit),
        _ => false,
    };
    for b in 0..width.saturating_sub(1) {
        let (first, second) = (&one[b], &one[b + 1]);
        let says_more = if first.0 == 0 {
            second.1.is_none() || (known(&two[b].1) && !same(&two[b].1, &second.1))
        } else {
            known(&two[b].1)
                || (!known(&first.1) && !known(&second.1) && two[b].0 >= first.0 + MIN_CHANGES)
        };
        if !says_more {
            two[b].1 = None;
        } else if two[b].1.is_some() {
            for i in [b, b + 1] {
                if !known(&one[i].1) {
                    one[i].1 = None;
                }
            }
        }
    }
    for b in 1..width {
        if same(&two[b - 1].1, &two[b].1) {
            let less = if two[b].0 > two[b - 1].0 { b - 1 } else { b };
            two[less].1 = None;
        }
    }
    one.into_iter()
        .zip(two)
        .flat_map(|(o, t)| [o.1, t.1])
        .flatten()
        .collect()
}

/// A road speed in km/h from what is typed in mph (US units for the person at the wheel); None for text that is not a
/// number.
pub fn mph_to_kmh(mph: &str) -> Option<f64> {
    mph.trim()
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v >= 0.0)
        .map(|v| v * 1.609_344)
}

#[cfg(test)]
mod tests;
