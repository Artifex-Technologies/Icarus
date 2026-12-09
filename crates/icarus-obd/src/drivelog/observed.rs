//! Observed maps (ICA-264): a picture of what the tune does, reconstructed from recorded drives without reading the engine
//! computer's software. Nothing is sent to a vehicle: only recordings are read. Each table is the engine computer's
//! behavior as it was logged, per fuel blend when asked (`observe_by_fuel`), never its calibration itself: a cell holds
//! only the conditions that were driven, and a cell with fewer readings than the minimum is left blank, since a few
//! readings are not trustworthy.
//!
//! The tables, each over engine speed and engine load (the pedal for the drive-by-wire map), each cell the median of its
//! readings and how many:
//!
//! 1. ignition timing (Toyota's "Ignition advance (7E0 21 03)" when a recording holds it, else PID 0E), and knock retard
//!    (Toyota's "Knock feedback value" and "Knock correction, learned value", 700 22 105C);
//! 2. intake and exhaust cam timing: the VVT target angles (700 22 106F, 1071) and the change (actual) angles;
//! 3. commanded lambda (PID 44: where it goes rich is power enrichment) and each bank's front wide-band lambda;
//! 4. the commanded throttle (PID 4C, else throttle position) against the accelerator pedal (PID 49, 4A or Toyota's
//!    700 22 1059) and engine speed: the drive-by-wire map;
//! 5. shift points: each change of "Gear (700 22 1621)" with the road speed (corrected by the vehicle's saved speed
//!    factor, else as reported, which is said) and the pedal then, grouped by the change and a pedal band; and lock-up
//!    turning on and off, when a lock-up column is recorded;
//! 6. the limits seen: the speed limiter and the rev limit, as `limits` (`icarus logs limits`) finds them.
//!
//! The rows used are the comparison's (`compare`): the engine warm (coolant at `compare::WARM_C` or more, a reading held
//! for a minute at most) and running (over `RUNNING_RPM`). The engine maps (1-3) leave out fuel cut too (coasting as the
//! summary counts it, or lambda as the full-throttle summary counts it: commanded under `wot::FUEL_CUT_COMMANDED`, a front
//! sensor at `wot::FUEL_CUT_LAMBDA` or more): no fuel burns there, and Toyota's commanded lambda reads near 0.5 there.
//! Columns are found by their names and PIDs, never by their place: recordings differ. A table whose columns no recording
//! holds is skipped, and said so.

use super::{compare, limits, samples, series, wot, Cut, LeftOut, Series, RUNNING_RPM};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// A cell with fewer readings than this is thin: its count is shown, never its median (`--min-count` changes it).
pub const MIN_COUNT: usize = 10;
/// A group of shift points needs this many shifts (or the minimum count, when that is lower): shifts are few next to
/// rows.
pub const MIN_SHIFTS: usize = 3;
/// Two readings of the gear (or of lock-up) further apart than this (seconds) say nothing of when it changed between them.
pub const SHIFT_GAP_S: f64 = 5.0;

/// The engine speed bands (rpm) of the maps: from the engine running up.
pub const RPM: &[f64] = &[
    400.0, 800.0, 1200.0, 1600.0, 2000.0, 2400.0, 2800.0, 3200.0, 3600.0, 4000.0, 4500.0, 5000.0,
    5500.0, 6000.0, 6500.0, 7000.0,
];
/// The engine load bands (%); the top one reaches 101 so 100 % is in it.
pub const LOAD: &[f64] = &[
    0.0, 10.0, 20.0, 30.0, 40.0, 50.0, 60.0, 70.0, 80.0, 90.0, 101.0,
];
/// The pedal bands (%, as the pedal column reads) of the drive-by-wire map: finer where a pedal map bends most.
pub const PEDAL: &[f64] = &[
    0.0, 5.0, 10.0, 15.0, 20.0, 25.0, 30.0, 40.0, 50.0, 60.0, 70.0, 80.0, 90.0, 101.0,
];
/// The pedal bands (%) shift points are grouped by.
pub const SHIFT_PEDAL: &[f64] = &[0.0, 20.0, 30.0, 45.0, 60.0, 101.0];

/// Where a value's column is found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// A standard value (service 01) by its PID: the column the recorder names "{name} [{unit}]".
    Pid(u8),
    /// A module value by how its column's name begins (case ignored): "Knock feedback value (700 22 105C)", or the same
    /// value read from another module or ID: "Knock feedback value (".
    Named(&'static str),
}

impl Source {
    /// The column in `s`, when it has one (a module's raw answers, `[hex]`, are never one).
    pub fn column(self, s: &Series) -> Option<usize> {
        match self {
            Source::Pid(p) => {
                let pid = crate::j1979::pid(p)?;
                let name = pid.name.to_lowercase();
                let whole = format!("{name} [{}]", pid.unit.to_lowercase());
                s.names.iter().position(|n| {
                    let n = n.to_lowercase();
                    n == whole || n == name
                })
            }
            Source::Named(start) => {
                let start = start.to_lowercase();
                s.names.iter().position(|n| {
                    let n = n.to_lowercase();
                    n.starts_with(&start) && !n.ends_with("[hex]")
                })
            }
        }
    }

    /// In words, for what was looked for: "PID 0E (Timing advance)", "Knock feedback value (700 22 105C)".
    fn words(self) -> String {
        match self {
            Source::Pid(p) => match crate::j1979::pid(p) {
                Some(d) => format!("PID {p:02X} ({})", d.name),
                None => format!("PID {p:02X}"),
            },
            Source::Named(n) => n.trim_end_matches(" (").to_string(),
        }
    }
}

/// Which of a value's columns is read when a recording holds more than one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prefer {
    /// The first in the list that has readings.
    First,
    /// The one with the most readings (a bank's front sensor: a vehicle answers the voltage-type or the current-type
    /// value, as the full-throttle summary picks it).
    Most,
}

/// What a map's rows are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    Load,
    Pedal,
}

impl By {
    pub fn edges(self) -> &'static [f64] {
        match self {
            By::Load => LOAD,
            By::Pedal => PEDAL,
        }
    }

    /// The axis in words, as a heading says it.
    pub fn name(self) -> &'static str {
        match self {
            By::Load => "engine load",
            By::Pedal => "accelerator pedal",
        }
    }

    fn short(self) -> &'static str {
        match self {
            By::Load => "load",
            By::Pedal => "pedal",
        }
    }
}

/// One map: what it shows, the columns it reads, how many decimals, and what its rows are.
#[derive(Debug)]
pub struct Spec {
    /// Its name in files (`--csv`): "timing".
    pub id: &'static str,
    pub title: &'static str,
    pub sources: &'static [Source],
    pub prefer: Prefer,
    pub decimals: usize,
    pub by: By,
}

/// Toyota's module values are named as the recorder writes them (module, service, ID); the standard values by PID.
pub const MAPS: &[Spec] = &[
    Spec {
        id: "timing",
        title: "Ignition timing (degrees before top dead center)",
        sources: &[Source::Named("Ignition advance (7E0 21 03)"), Source::Pid(0x0E)],
        prefer: Prefer::First,
        decimals: 1,
        by: By::Load,
    },
    Spec {
        id: "knock-feedback",
        title: "Knock retard: knock feedback value",
        sources: &[
            Source::Named("Knock feedback value (700 22 105C)"),
            Source::Named("Knock feedback value ("),
        ],
        prefer: Prefer::First,
        decimals: 1,
        by: By::Load,
    },
    Spec {
        id: "knock-learned",
        title: "Knock retard: knock correction, learned value",
        sources: &[
            Source::Named("Knock correction, learned value (700 22 105C)"),
            Source::Named("Knock correction, learned value ("),
        ],
        prefer: Prefer::First,
        decimals: 1,
        by: By::Load,
    },
    Spec {
        id: "intake-cam-target",
        title: "Intake cam timing, target angle (degrees)",
        sources: &[
            Source::Named("Intake VVT target angle B1 (700 22 106F)"),
            Source::Named("Intake VVT target angle"),
        ],
        prefer: Prefer::First,
        decimals: 1,
        by: By::Load,
    },
    Spec {
        id: "intake-cam-actual",
        title: "Intake cam timing, change (actual) angle (degrees)",
        sources: &[
            Source::Named("Intake VVT change angle"),
            Source::Named("Intake VVT actual angle"),
        ],
        prefer: Prefer::First,
        decimals: 1,
        by: By::Load,
    },
    Spec {
        id: "exhaust-cam-target",
        title: "Exhaust cam timing, target angle (degrees)",
        sources: &[
            Source::Named("Exhaust VVT target angle B1 (700 22 1071)"),
            Source::Named("Exhaust VVT target angle"),
        ],
        prefer: Prefer::First,
        decimals: 1,
        by: By::Load,
    },
    Spec {
        id: "exhaust-cam-actual",
        title: "Exhaust cam timing, change (actual) angle (degrees)",
        sources: &[
            Source::Named("Exhaust VVT change angle"),
            Source::Named("Exhaust VVT actual angle"),
        ],
        prefer: Prefer::First,
        decimals: 1,
        by: By::Load,
    },
    Spec {
        id: "commanded-lambda",
        title: "Commanded lambda (under 1.00 is richer than chemically correct: power enrichment where it drops)",
        sources: &[Source::Pid(0x44)],
        prefer: Prefer::First,
        decimals: 2,
        by: By::Load,
    },
    Spec {
        id: "wideband-bank1",
        title: "Wide-band lambda, bank 1 sensor 1 (measured)",
        sources: &[Source::Pid(0x24), Source::Pid(0x34)],
        prefer: Prefer::Most,
        decimals: 2,
        by: By::Load,
    },
    Spec {
        id: "wideband-bank2",
        title: "Wide-band lambda, bank 2 sensor 1 (measured)",
        sources: &[Source::Pid(0x28), Source::Pid(0x38)],
        prefer: Prefer::Most,
        decimals: 2,
        by: By::Load,
    },
    Spec {
        id: "pedal-throttle",
        title: "Throttle the engine computer commanded (%) for the pedal: the drive-by-wire map",
        sources: &[Source::Pid(0x4C), Source::Pid(0x11)],
        prefer: Prefer::First,
        decimals: 1,
        by: By::Pedal,
    },
];

/// The accelerator pedal: PID 49 (D), 4A (E), else Toyota's own.
pub const PEDAL_SOURCES: &[Source] = &[
    Source::Pid(0x49),
    Source::Pid(0x4A),
    Source::Named("Accelerator pedal (700 22 1059)"),
    Source::Named("Accelerator pedal ("),
];
/// The gear the transmission is in.
pub const GEAR_SOURCES: &[Source] = &[Source::Named("Gear (700 22 1621)"), Source::Named("Gear (")];
/// The torque converter's lock-up, on or off (Toyota writes it as words).
pub const LOCKUP_SOURCES: &[Source] = &[
    Source::Named("Lock up state (700 22 1620)"),
    Source::Named("Lock up state ("),
    Source::Named("Torque converter lock-up"),
    Source::Named("Torque converter lockup"),
    Source::Named("Lock-up"),
    Source::Named("Lockup"),
];

/// The column of `sources` that `prefer` picks among those with readings.
fn pick(s: &Series, sources: &[Source], prefer: Prefer) -> Option<usize> {
    let readings = |c: usize| s.cols[c].iter().flatten().filter(|v| v.is_finite()).count();
    let mut found = sources
        .iter()
        .filter_map(|src| src.column(s))
        .filter(|c| readings(*c) > 0);
    match prefer {
        Prefer::First => found.next(),
        Prefer::Most => found.min_by_key(|c| std::cmp::Reverse(readings(*c))),
    }
}

fn looked_for(sources: &[Source]) -> String {
    let mut seen: Vec<String> = vec![];
    for w in sources.iter().map(|s| s.words()) {
        if !seen
            .iter()
            .any(|x| w.starts_with(x.as_str()) || x.starts_with(&w))
        {
            seen.push(w);
        }
    }
    seen.join(", ")
}

/// One recording to read: its name, its text (its `# fuel:` line as worked out now) and what its road speed is
/// multiplied by for the real speed (`trip::basis_for`: the vehicle's saved tires), in words too.
#[derive(Clone, Debug)]
pub struct Input {
    pub name: String,
    pub text: String,
    pub speed_factor: f64,
    pub speed_from: String,
}

impl Input {
    /// A recording's file, read: its fuel line worked out from its vehicle's fuel log as it is now
    /// (`fuel::with_line_at_read`), its speed factor from its vehicle's saved tires.
    pub fn read(path: &Path) -> Result<Input, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let text = crate::fuel::with_line_at_read(&crate::garage::library(), Some(path), text);
        let basis = super::trip::basis_for(Some(path), &text);
        Ok(Input {
            name: path
                .file_name()
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string()),
            text,
            speed_factor: basis.speed_factor,
            speed_from: basis.speed_from,
        })
    }

    /// A recording given as text, its speed as read (`why`: why it is not corrected).
    pub fn as_read(name: &str, text: String, why: &str) -> Input {
        let b = super::trip::Basis::as_read(why);
        Input {
            name: name.to_string(),
            text,
            speed_factor: b.speed_factor,
            speed_from: b.speed_from,
        }
    }
}

/// The recordings a scan reads (`drivelog::scan`: a vehicle's, given its folder, else every recording a vehicle made),
/// read: those that read and hold rows, the names of those that do not, and what the scan says.
pub fn gather(vehicle: Option<&Path>) -> (Vec<Input>, Vec<String>, Option<String>) {
    let (paths, note) = super::scan(vehicle);
    let (inputs, unread) = read_paths(&paths);
    (inputs, unread, note)
}

/// Each file that reads and holds rows, and the names of those that do not.
pub fn read_paths(paths: &[PathBuf]) -> (Vec<Input>, Vec<String>) {
    let (mut out, mut unread) = (vec![], vec![]);
    for p in paths {
        match Input::read(p) {
            Ok(i) if series(&i.text).is_ok() => out.push(i),
            Ok(i) => unread.push(i.name),
            Err(_) => unread.push(p.file_name().map_or(p.display().to_string(), |f| {
                f.to_string_lossy().into_owned()
            })),
        }
    }
    (out, unread)
}

/// A cell's median and how many readings it holds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stat {
    pub median: f64,
    pub count: usize,
}

/// The median of some readings (the mean of the middle two of an even count); None for none.
pub fn median(v: &mut [f64]) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(f64::total_cmp);
    let n = v.len();
    Some(if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    })
}

fn stat(mut v: Vec<f64>) -> Option<Stat> {
    let count = v.len();
    median(&mut v).map(|median| Stat { median, count })
}

/// A cell's readings, keyed (row band, engine speed band).
type Samples = BTreeMap<(usize, usize), Vec<f64>>;

/// One map, read: its spec, the columns it was read from (each with how many recordings), and each side's cells, keyed
/// (row band, engine speed band).
#[derive(Clone, Debug)]
pub struct Map {
    pub spec: &'static Spec,
    pub columns: Vec<(String, usize)>,
    pub sides: Vec<BTreeMap<(usize, usize), Stat>>,
}

/// A change the transmission made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Change {
    Up(u8, u8),
    Down(u8, u8),
    /// Lock-up turned on, or off, in the gear then (when a gear is recorded).
    LockOn(Option<u8>),
    LockOff(Option<u8>),
}

fn ordinal(g: u8) -> String {
    match g {
        1 => "1st".into(),
        2 => "2nd".into(),
        3 => "3rd".into(),
        n => format!("{n}th"),
    }
}

impl Change {
    pub fn words(self) -> String {
        let lock = |on: &str, g: Option<u8>| match g {
            Some(g) => format!("lock-up {on} in {}", ordinal(g)),
            None => format!("lock-up {on}"),
        };
        match self {
            Change::Up(a, b) => format!("{a}-{b} upshift"),
            Change::Down(a, b) => format!("{a}-{b} downshift"),
            Change::LockOn(g) => lock("on", g),
            Change::LockOff(g) => lock("off", g),
        }
    }
}

/// One shift (or lock-up turning on or off) in a recording.
#[derive(Clone, Debug, PartialEq)]
pub struct Shift {
    pub file: String,
    /// The first reading of the new state (the recording's own time, seconds).
    pub at: f64,
    pub change: Change,
    /// Road speed then, km/h: the median from the last reading of the old state to the first of the new, corrected by the
    /// recording's speed factor; and as the vehicle reported it.
    pub kmh: f64,
    pub kmh_read: f64,
    /// The pedal then (the median over the same rows), %, as its column reads.
    pub pedal: Option<f64>,
    /// Engine speed at the last reading of the old state, and at the first of the new.
    pub rpm_before: Option<f64>,
    pub rpm_after: Option<f64>,
}

/// A limit `limits` found, in which recording, and that recording's speed factor.
#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    pub file: String,
    pub limit: limits::Limit,
    pub factor: f64,
}

/// The limits seen on one side.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LimitsSeen {
    /// The speed limiter and the rev limit, in each recording's order.
    pub seen: Vec<Seen>,
    /// Stretches of the throttle held back elsewhere.
    pub held: usize,
    /// Recordings that cannot tell, with why ("a.csv: it has no accelerator pedal column ...").
    pub cannot: Vec<String>,
    pub recordings: usize,
}

/// One side of what was observed: all the recordings, or the drives on one blend.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Side {
    /// "91 E0", or "These recordings" for one side.
    pub name: String,
    pub files: Vec<String>,
    pub rows: usize,
    /// Rows warm with the engine running.
    pub kept: usize,
    /// What some recordings lack, in words ("b.csv: no coolant temperature column, so no row of it is called warm").
    pub notes: Vec<String>,
    /// What the road speed is corrected by, each way once.
    pub speed_from: Vec<String>,
    /// The pedal column's lowest reading (its rest), when one was read.
    pub pedal_rest: Option<f64>,
}

/// Everything observed.
#[derive(Clone, Debug)]
pub struct Observed {
    pub sides: Vec<Side>,
    /// A cell under this many readings is thin.
    pub min_count: usize,
    pub maps: Vec<Map>,
    /// Maps no recording holds a reading for: (title, what was looked for).
    pub skipped: Vec<(&'static str, String)>,
    /// Each side's shifts and lock-up changes, in time order per recording.
    pub shifts: Vec<Vec<Shift>>,
    /// Why there are no shift points, or no lock-up: no recording has the column.
    pub shift_notes: Vec<String>,
    pub limits: Vec<LimitsSeen>,
}

/// What one recording gives.
struct One {
    name: String,
    rows: usize,
    kept: usize,
    notes: Vec<String>,
    /// For each of `MAPS`: the column read and its readings by cell.
    maps: Vec<Option<(String, Samples)>>,
    shifts: Vec<Shift>,
    has_gear: bool,
    has_lockup: bool,
    limits: Result<limits::Found, String>,
    factor: f64,
    speed_from: String,
    pedal_rest: Option<f64>,
}

/// Column `col`'s cells as written, for the rows `series` reads (those with a time): a state such as lock-up is written
/// as words, which `series` has no number for.
fn text_cells(text: &str, col: usize) -> Vec<Option<String>> {
    let mut lines = super::data_lines(text);
    lines.next();
    lines
        .filter_map(|l| {
            let f = super::split(l);
            f.first()?.trim().parse::<f64>().ok()?;
            Some(
                f.get(col + 1)
                    .map(|x| x.trim().to_string())
                    .filter(|x| !x.is_empty()),
            )
        })
        .collect()
}

/// Lock-up as read: on or off, in words or as a number.
fn lockup_state(cell: &str) -> Option<bool> {
    match cell.trim().to_lowercase().as_str() {
        "on" | "lock" | "locked" | "engaged" | "true" | "yes" => Some(true),
        "off" | "unlock" | "unlocked" | "released" | "false" | "no" => Some(false),
        other => {
            let x = other.parse::<f64>().ok()?;
            if x == 1.0 {
                Some(true)
            } else if x == 0.0 {
                Some(false)
            } else {
                None
            }
        }
    }
}

/// A gear reading as a gear (1 to 10); neutral, park or a reading that is no whole number is none.
fn gear_of(v: f64) -> Option<u8> {
    let r = v.round();
    ((1.0..=10.0).contains(&r) && (v - r).abs() < 0.05).then_some(r as u8)
}

/// Each change between two readings of a state in a row, both in rows kept and no further apart than `SHIFT_GAP_S`:
/// (the last row of the old state, the first of the new, old, new). A reading that is no state (None) or in a row not
/// kept breaks the chain.
fn transitions<T: Copy + PartialEq>(
    s: &Series,
    keep: &[bool],
    readings: &[(usize, Option<T>)],
) -> Vec<(usize, usize, T, T)> {
    let mut out = vec![];
    let mut prev: Option<(usize, T)> = None;
    for &(i, v) in readings {
        let now = v.filter(|_| keep[i]);
        if let (Some(b), Some((ia, a))) = (now, prev) {
            let dt = s.t[i] - s.t[ia];
            if a != b && (0.0..=SHIFT_GAP_S).contains(&dt) {
                out.push((ia, i, a, b));
            }
        }
        prev = now.map(|b| (i, b));
    }
    out
}

fn at(s: &Series, c: Option<usize>, i: usize) -> Option<f64> {
    s.cols
        .get(c?)?
        .get(i)
        .copied()
        .flatten()
        .filter(|v| v.is_finite())
}

/// The median of column `c` over rows `a..=b`.
fn median_over(s: &Series, c: Option<usize>, a: usize, b: usize) -> Option<f64> {
    let mut v: Vec<f64> = (a..=b).filter_map(|i| at(s, c, i)).collect();
    median(&mut v)
}

/// The nearest reading of column `c` at row `i` or before it (or after it, when none before), within `SHIFT_GAP_S`.
fn near(s: &Series, c: Option<usize>, i: usize, back: bool) -> Option<f64> {
    let within = |j: usize| (s.t[i] - s.t[j]).abs() <= SHIFT_GAP_S;
    if back {
        (0..=i)
            .rev()
            .take_while(|&j| within(j))
            .find_map(|j| at(s, c, j))
    } else {
        (i..s.t.len())
            .take_while(|&j| within(j))
            .find_map(|j| at(s, c, j))
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!(
        "{} {}",
        thousands(n as f64),
        if n == 1 { one } else { many }
    )
}

fn one(input: &Input) -> Result<One, String> {
    let s = series(&input.text).map_err(|e| format!("{}: {e}", input.name))?;
    let n = s.t.len();
    let name = &input.name;
    let rpm = Source::Pid(0x0C).column(&s);
    let load = Source::Pid(0x04).column(&s);
    let coolant = compare::coolant_column(&s);
    let mut notes = vec![];
    if rpm.is_none() {
        notes.push(format!(
            "{name}: no engine speed column, so no row of it is used"
        ));
    }
    if coolant.is_none() {
        notes.push(format!(
            "{name}: no coolant temperature column, so no row of it can be called warm"
        ));
    }
    if load.is_none() && rpm.is_some() {
        notes.push(format!(
            "{name}: no engine load column, so it is in no map over engine load"
        ));
    }
    let warm = compare::warm_rows(&s, coolant);
    let keep: Vec<bool> = (0..n)
        .map(|i| warm[i] && at(&s, rpm, i).is_some_and(|r| r > RUNNING_RPM))
        .collect();
    let kept = keep.iter().filter(|k| **k).count();
    // fuel cut: coasting as the summary counts it, or lambda as the full-throttle summary counts it
    let left = LeftOut::of(&s);
    let commanded = Source::Pid(0x44).column(&s);
    let fronts: Vec<usize> = [0x24, 0x28, 0x34, 0x38]
        .iter()
        .filter_map(|p| Source::Pid(*p).column(&s))
        .collect();
    let cut: Vec<bool> = (0..n)
        .map(|i| {
            left.fuel_cut[i]
                || at(&s, commanded, i).is_some_and(|l| l < wot::FUEL_CUT_COMMANDED)
                || fronts
                    .iter()
                    .any(|c| at(&s, Some(*c), i).is_some_and(|l| l >= wot::FUEL_CUT_LAMBDA))
        })
        .collect();
    let pedal = pick(&s, PEDAL_SOURCES, Prefer::First);
    let pedal_rest = pedal.and_then(|c| {
        s.cols[c]
            .iter()
            .flatten()
            .copied()
            .filter(|v| v.is_finite())
            .reduce(f64::min)
    });
    let maps = MAPS
        .iter()
        .map(|spec| {
            let col = pick(&s, spec.sources, spec.prefer)?;
            let rows = match spec.by {
                By::Load => load,
                By::Pedal => pedal,
            }?;
            let x = rpm?;
            let v = |i: usize| s.cols[col][i];
            let cells = samples(
                &s,
                &[(rows, Cut(spec.by.edges())), (x, Cut(RPM))],
                |i| keep[i] && (spec.by == By::Pedal || !cut[i]),
                &v,
            );
            let cells: Samples = cells.into_iter().map(|(k, v)| ((k[0], k[1]), v)).collect();
            Some((s.names[col].clone(), cells))
        })
        .collect();
    // shifts: each change of the gear, and of lock-up
    let speed = Source::Pid(0x0D).column(&s);
    let gear = pick(&s, GEAR_SOURCES, Prefer::First);
    let gears: Vec<(usize, Option<u8>)> = match gear {
        Some(g) => (0..n)
            .filter_map(|i| at(&s, Some(g), i).map(|v| (i, gear_of(v))))
            .collect(),
        None => vec![],
    };
    let lock_col = LOCKUP_SOURCES
        .iter()
        .filter_map(|src| src.column(&s))
        .map(|c| {
            (
                c,
                text_cells(&input.text, c)
                    .into_iter()
                    .enumerate()
                    .filter_map(|(i, v)| Some((i, lockup_state(&v?))))
                    .collect::<Vec<_>>(),
            )
        })
        .find(|(_, r)| r.iter().any(|x| x.1.is_some()));
    let shift_at = |ia: usize, ib: usize, change: Change| -> Option<Shift> {
        let kmh_read = median_over(&s, speed, ia, ib)?;
        Some(Shift {
            file: name.clone(),
            at: s.t[ib],
            change,
            kmh: kmh_read * input.speed_factor,
            kmh_read,
            pedal: median_over(&s, pedal, ia, ib),
            rpm_before: near(&s, rpm, ia, true),
            rpm_after: near(&s, rpm, ib, false),
        })
    };
    let mut shifts: Vec<Shift> = transitions(&s, &keep, &gears)
        .into_iter()
        .filter_map(|(ia, ib, a, b)| {
            shift_at(
                ia,
                ib,
                if b > a {
                    Change::Up(a, b)
                } else {
                    Change::Down(a, b)
                },
            )
        })
        .collect();
    if let Some((_, locks)) = &lock_col {
        // the gear then: its last reading at or before the change
        let gear_then = |i: usize| {
            gears
                .iter()
                .rev()
                .find(|(j, _)| *j <= i && s.t[i] - s.t[*j] <= SHIFT_GAP_S)
                .and_then(|(_, g)| *g)
        };
        let lock_rows: Vec<(usize, Option<bool>)> =
            locks.iter().filter(|(i, _)| *i < n).copied().collect();
        shifts.extend(transitions(&s, &keep, &lock_rows).into_iter().filter_map(
            |(ia, ib, _, on)| {
                let g = gear_then(ib);
                shift_at(
                    ia,
                    ib,
                    if on {
                        Change::LockOn(g)
                    } else {
                        Change::LockOff(g)
                    },
                )
            },
        ));
        shifts.sort_by(|a, b| a.at.total_cmp(&b.at));
    }
    if gear.is_some() && speed.is_none() {
        notes.push(format!(
            "{name}: no vehicle speed column, so its shifts have no speed and are left out"
        ));
    }
    Ok(One {
        name: name.clone(),
        rows: n,
        kept,
        notes,
        maps,
        shifts,
        has_gear: gear.is_some(),
        has_lockup: lock_col.is_some(),
        limits: limits::find(&s),
        factor: input.speed_factor,
        speed_from: input.speed_from.clone(),
        pedal_rest,
    })
}

/// What was observed in these recordings, as one side.
pub fn observe(inputs: Vec<Input>, min_count: usize) -> Result<Observed, String> {
    if inputs.is_empty() {
        return Err("no recordings to read".into());
    }
    observe_sides(vec![("These recordings".into(), inputs)], min_count)
}

/// What was observed, each blend its own side (the highest octane first, as `compare::by_fuel` groups them), and the
/// names of the recordings left out because their blend is not known.
pub fn observe_by_fuel(
    inputs: Vec<Input>,
    min_count: usize,
) -> Result<(Observed, Vec<String>), String> {
    // grouped by their `#` lines alone, each keyed by its place
    let heads: Vec<(String, String)> = inputs
        .iter()
        .enumerate()
        .map(|(i, r)| (i.to_string(), super::hashes(&r.text).join("\n")))
        .collect();
    let (pools, unknown) = compare::by_fuel(heads);
    let index = |k: &str| k.parse::<usize>().unwrap_or(usize::MAX);
    let unknown: Vec<String> = unknown
        .iter()
        .filter_map(|k| inputs.get(index(k)).map(|r| r.name.clone()))
        .collect();
    if pools.is_empty() {
        return Err(format!(
            "observing by fuel needs drives with a known blend; none of the {} has one (no fuel log then, or the first \
             tank logged)",
            plural(inputs.len(), "recording", "recordings")
        ));
    }
    let mut slots: Vec<Option<Input>> = inputs.into_iter().map(Some).collect();
    let sides = pools
        .into_iter()
        .map(|(blend, recs)| {
            let mut side: Vec<Input> = recs
                .iter()
                .filter_map(|(k, _)| slots.get_mut(index(k)).and_then(Option::take))
                .collect();
            side.sort_by(|a, b| a.name.cmp(&b.name));
            (blend, side)
        })
        .collect();
    Ok((observe_sides(sides, min_count)?, unknown))
}

/// What was observed, each side (its name and its recordings) pooled.
pub fn observe_sides(
    sides: Vec<(String, Vec<Input>)>,
    min_count: usize,
) -> Result<Observed, String> {
    let mut read: Vec<(Side, Vec<One>)> = vec![];
    for (name, inputs) in sides {
        let mut side = Side {
            name,
            ..Default::default()
        };
        let mut ones = vec![];
        for i in &inputs {
            match one(i) {
                Ok(o) => {
                    side.files.push(o.name.clone());
                    side.rows += o.rows;
                    side.kept += o.kept;
                    side.notes.extend(o.notes.iter().cloned());
                    if !side.speed_from.contains(&o.speed_from) {
                        side.speed_from.push(o.speed_from.clone());
                    }
                    side.pedal_rest = match (side.pedal_rest, o.pedal_rest) {
                        (Some(a), Some(b)) => Some(a.min(b)),
                        (a, b) => a.or(b),
                    };
                    ones.push(o);
                }
                Err(e) => side.notes.push(e),
            }
        }
        read.push((side, ones));
    }
    if read.iter().all(|(_, o)| o.is_empty()) {
        return Err("none of the recordings has rows to read".into());
    }
    let mut maps = vec![];
    let mut skipped = vec![];
    for (k, spec) in MAPS.iter().enumerate() {
        let mut columns: BTreeMap<String, usize> = BTreeMap::new();
        let mut per_side = vec![];
        for (_, ones) in &read {
            let mut pooled: Samples = BTreeMap::new();
            for o in ones {
                if let Some((col, cells)) = &o.maps[k] {
                    *columns.entry(col.clone()).or_default() += 1;
                    for (key, v) in cells {
                        pooled.entry(*key).or_default().extend(v);
                    }
                }
            }
            per_side.push(
                pooled
                    .into_iter()
                    .filter_map(|(key, v)| Some((key, stat(v)?)))
                    .collect(),
            );
        }
        if columns.is_empty() {
            skipped.push((spec.title, looked_for(spec.sources)));
            continue;
        }
        maps.push(Map {
            spec,
            columns: columns.into_iter().collect(),
            sides: per_side,
        });
    }
    let all = || read.iter().flat_map(|(_, o)| o.iter());
    let mut shift_notes = vec![];
    if !all().any(|o| o.has_gear) {
        shift_notes.push(format!(
            "Shift points: skipped, no recording has a gear column (looked for: {}).",
            looked_for(GEAR_SOURCES)
        ));
    }
    if !all().any(|o| o.has_lockup) {
        shift_notes.push(format!(
            "Lock-up: not shown, no recording has a lock-up column with readings (looked for: {}).",
            looked_for(LOCKUP_SOURCES)
        ));
    }
    let shifts = read
        .iter()
        .map(|(_, ones)| ones.iter().flat_map(|o| o.shifts.iter().cloned()).collect())
        .collect();
    let limits = read
        .iter()
        .map(|(_, ones)| {
            let mut l = LimitsSeen {
                recordings: ones.len(),
                ..Default::default()
            };
            for o in ones {
                match &o.limits {
                    Ok(f) => {
                        for lim in &f.limits {
                            if lim.cause == limits::Cause::ThrottleLimit {
                                l.held += 1;
                            } else {
                                l.seen.push(Seen {
                                    file: o.name.clone(),
                                    limit: lim.clone(),
                                    factor: o.factor,
                                });
                            }
                        }
                    }
                    Err(why) => l.cannot.push(format!("{}: {why}", o.name)),
                }
            }
            l
        })
        .collect();
    Ok(Observed {
        sides: read.into_iter().map(|(s, _)| s).collect(),
        min_count,
        maps,
        skipped,
        shifts,
        shift_notes,
        limits,
    })
}

/// A whole number with thousands separated: 12,345.
fn thousands(v: f64) -> String {
    let n = v.round().max(0.0) as u64;
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// A band's edges as text: "20-30"; the top band's upper edge capped (101 % is 100 %).
fn band(edges: &[f64], k: usize) -> String {
    let hi = edges[k + 1];
    let hi = if hi == 101.0 { 100.0 } else { hi };
    format!("{}-{}", thousands(edges[k]), thousands(hi))
}

fn mph(kmh: f64) -> f64 {
    crate::units::customary("km/h", kmh).map_or(kmh, |c| c.0)
}

/// One side's shift points: (change, pedal band) to the median road speed (mph) and how many shifts.
type ShiftGroups = BTreeMap<(Change, usize), Stat>;

/// A table as text lines, the heading first: what the window draws and the command prints.
#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    /// What its cells are: "Median", "Readings".
    pub caption: String,
    pub lines: Vec<Vec<String>>,
    /// A grid of one side's medians: its cells are numbers (blank where thin), to be colored as a map.
    pub heat: bool,
}

/// One table's section: its title, notes (where it was read from), its tables, or why it has none.
#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub title: String,
    pub notes: Vec<String>,
    pub tables: Vec<Table>,
    pub empty: Option<String>,
}

impl Observed {
    fn thin(&self, st: Option<&Stat>, min: usize) -> bool {
        st.is_none_or(|s| s.count < min)
    }

    fn min_shifts(&self) -> usize {
        self.min_count.min(MIN_SHIFTS)
    }

    /// What every table rests on, in words; `warm` is the coolant temperature as shown ("176 °F (80 °C)").
    pub fn intro(&self, warm: &str) -> Vec<String> {
        vec![
            format!(
                "Observed maps: what the engine computer did in these recordings, worked out from the values it reported. \
                 This is observed behavior, not the calibration itself: a table holds only the conditions that were \
                 driven, and a cell with fewer than {} readings is left blank, since so few are not trustworthy (its \
                 count is shown).",
                self.min_count
            ),
            format!(
                "Only rows with the engine warm (coolant {warm} or more) and running (over {RUNNING_RPM:.0} rpm). The \
                 engine maps leave out fuel cut too (coasting with the pedal at rest, commanded lambda under {}, or a \
                 front sensor at lambda {} or more): no fuel burns there. Each value is the median of its cell's \
                 readings; each band holds its lower edge and not its upper.",
                wot::FUEL_CUT_COMMANDED,
                wot::FUEL_CUT_LAMBDA
            ),
        ]
    }

    /// Each side in a line: its name, its recordings, its rows, and what its speed is corrected by; then what some of
    /// its recordings lack.
    pub fn side_lines(&self) -> Vec<String> {
        let mut v = vec![];
        let many = self.sides.len() > 1;
        for (k, s) in self.sides.iter().enumerate() {
            const SHOWN: usize = 8;
            let mut names = s
                .files
                .iter()
                .take(SHOWN)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            if s.files.len() > SHOWN {
                names.push_str(&format!(" and {} more", s.files.len() - SHOWN));
            }
            let head = if many {
                format!("{}. {}: ", k + 1, s.name)
            } else {
                String::new()
            };
            v.push(format!(
                "{head}{} ({names}), {} of {} warm with the engine running; road speed: {}.",
                plural(s.files.len(), "recording", "recordings"),
                thousands(s.kept as f64),
                plural(s.rows, "row", "rows"),
                if s.speed_from.is_empty() {
                    "none read".to_string()
                } else {
                    s.speed_from.join("; ")
                }
            ));
            for n in &s.notes {
                v.push(format!("  {n}."));
            }
        }
        v
    }

    /// The maps no recording holds a reading for, a line each, and why there are no shift points when there are none.
    pub fn skipped_lines(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .skipped
            .iter()
            .map(|(title, looked)| {
                format!(
                    "{title}: skipped, no recording holds a reading of it (looked for: {looked})."
                )
            })
            .collect();
        if self.shift_section().is_none() {
            v.extend(self.shift_notes.iter().cloned());
        }
        v
    }

    fn value(&self, spec: &Spec, v: f64) -> String {
        format!("{v:.*}", spec.decimals)
    }

    /// A map's section: one side as a grid (high rows at the top, as a tuner's table is read; one grid of medians, one of
    /// counts), several sides as rows of cells side by side with each side's difference from the first.
    pub fn map_section(&self, m: &Map) -> Section {
        let spec = m.spec;
        let mut notes = vec![format!(
            "From {}.",
            m.columns
                .iter()
                .map(|(c, n)| format!("{c} ({})", plural(*n, "recording", "recordings")))
                .collect::<Vec<_>>()
                .join(", ")
        )];
        if spec.by == By::Pedal {
            let rest: Vec<String> = self
                .sides
                .iter()
                .filter_map(|s| s.pedal_rest.map(|r| format!("{r:.1} %")))
                .collect();
            if !rest.is_empty() {
                notes.push(format!(
                    "The pedal's rows are its column's own percent; it reads {} at rest (its lowest).",
                    rest.join(" / ")
                ));
            }
        }
        let title = format!(
            "{}, by engine speed (rpm) and {} (%)",
            spec.title,
            spec.by.name()
        );
        if m.sides.iter().all(|c| c.is_empty()) {
            return Section {
                title,
                notes,
                tables: vec![],
                empty: Some("No readings at those conditions.".into()),
            };
        }
        let tables = if self.sides.len() == 1 {
            let corner = format!(
                "{} % \\ rpm",
                match spec.by {
                    By::Load => "Load",
                    By::Pedal => "Pedal",
                }
            );
            self.grids(&m.sides[0], spec.by.edges(), RPM, &corner, |st| {
                self.value(spec, st.median)
            })
        } else {
            vec![self.long(
                &m.sides,
                "Engine speed, ".to_string() + spec.by.short(),
                |(y, x)| {
                    format!(
                        "{} rpm, {} {} %",
                        band(RPM, *x),
                        spec.by.short(),
                        band(spec.by.edges(), *y)
                    )
                },
                self.min_count,
                |v| self.value(spec, v),
                |d| format!("{d:+.*}", spec.decimals),
            )]
        };
        Section {
            title,
            notes,
            tables,
            empty: None,
        }
    }

    /// One side's cells as two grids: medians (blank where thin) and readings. Rows from the highest band down, columns
    /// from the lowest; only the bands from the first to the last with readings.
    fn grids(
        &self,
        cells: &BTreeMap<(usize, usize), Stat>,
        rows: &[f64],
        cols: &[f64],
        corner: &str,
        shown: impl Fn(&Stat) -> String,
    ) -> Vec<Table> {
        self.grids_with(
            cells,
            corner,
            self.min_count,
            |y| band(rows, y),
            |x| thousands(cols[x]),
            shown,
        )
    }

    fn grids_with(
        &self,
        cells: &BTreeMap<(usize, usize), Stat>,
        corner: &str,
        min: usize,
        row_label: impl Fn(usize) -> String,
        col_label: impl Fn(usize) -> String,
        shown: impl Fn(&Stat) -> String,
    ) -> Vec<Table> {
        let ys: BTreeSet<usize> = cells.keys().map(|k| k.0).collect();
        let xs: BTreeSet<usize> = cells.keys().map(|k| k.1).collect();
        let (Some(&y0), Some(&y1), Some(&x0), Some(&x1)) =
            (ys.first(), ys.last(), xs.first(), xs.last())
        else {
            return vec![];
        };
        let heading: Vec<String> = std::iter::once(corner.to_string())
            .chain((x0..=x1).map(&col_label))
            .collect();
        let grid = |cell: &dyn Fn(Option<&Stat>) -> String| -> Vec<Vec<String>> {
            std::iter::once(heading.clone())
                .chain((y0..=y1).rev().map(|y| {
                    std::iter::once(row_label(y))
                        .chain((x0..=x1).map(|x| cell(cells.get(&(y, x)))))
                        .collect()
                }))
                .collect()
        };
        vec![
            Table {
                caption: format!("Median (blank: fewer than {min} readings)"),
                lines: grid(&|st| match st {
                    Some(s) if !self.thin(Some(s), min) => shown(s),
                    _ => String::new(),
                }),
                heat: true,
            },
            Table {
                caption: "Readings".into(),
                lines: grid(&|st| st.map_or(String::new(), |s| s.count.to_string())),
                heat: false,
            },
        ]
    }

    /// Several sides' cells side by side: a row a cell any side has readings in, each side's median and count ("thin"
    /// with its count under the minimum, "-" with none), and each side's difference from the first where neither is
    /// thin.
    #[allow(clippy::too_many_arguments)]
    fn long<K: Ord + Clone>(
        &self,
        sides: &[BTreeMap<K, Stat>],
        by: String,
        label: impl Fn(&K) -> String,
        min: usize,
        shown: impl Fn(f64) -> String,
        diff: impl Fn(f64) -> String,
    ) -> Table {
        let n = sides.len();
        let heading: Vec<String> = std::iter::once(by)
            .chain(
                self.sides
                    .iter()
                    .enumerate()
                    .map(|(i, s)| format!("{}. {}", i + 1, s.name)),
            )
            .chain((2..=n).map(|i| format!("Difference {i} - 1")))
            .collect();
        let keys: BTreeSet<&K> = sides.iter().flat_map(|m| m.keys()).collect();
        let lines = std::iter::once(heading)
            .chain(keys.into_iter().map(|k| {
                let st = |f: usize| sides[f].get(k);
                let good = |f: usize| st(f).filter(|s| s.count >= min).map(|s| s.median);
                std::iter::once(label(k))
                    .chain((0..n).map(|f| match st(f) {
                        None => "-".to_string(),
                        Some(s) if s.count < min => format!("thin ({})", s.count),
                        Some(s) => format!("{} ({})", shown(s.median), s.count),
                    }))
                    .chain((1..n).map(|f| match (good(f), good(0)) {
                        (Some(a), Some(b)) => diff(a - b),
                        _ => "-".to_string(),
                    }))
                    .collect()
            }))
            .collect();
        Table {
            caption: format!(
                "Median (readings); thin: fewer than {min} readings; differences only where neither is thin"
            ),
            lines,
            heat: false,
        }
    }

    /// Each side's shift points grouped: (change, pedal band) to the road speeds (mph) of its shifts, and how many shifts
    /// had no pedal reading.
    fn shift_groups(&self) -> (Vec<ShiftGroups>, usize) {
        let mut no_pedal = 0;
        let groups = self
            .shifts
            .iter()
            .map(|list| {
                let mut g: BTreeMap<(Change, usize), Vec<f64>> = BTreeMap::new();
                for s in list {
                    match s.pedal.and_then(|p| Cut(SHIFT_PEDAL).band(p)) {
                        Some(b) => g.entry((s.change, b)).or_default().push(mph(s.kmh)),
                        None => no_pedal += 1,
                    }
                }
                g.into_iter()
                    .filter_map(|(k, v)| Some((k, stat(v)?)))
                    .collect()
            })
            .collect();
        (groups, no_pedal)
    }

    /// The shift points' section: the road speed at each kind of shift by pedal band, as one side's grids or several
    /// sides side by side. None when no recording has a gear column.
    pub fn shift_section(&self) -> Option<Section> {
        if self
            .shift_notes
            .iter()
            .any(|n| n.starts_with("Shift points"))
        {
            return None;
        }
        let title = "Shift points: road speed (mph) at each shift and lock-up change, by the pedal then (%)".to_string();
        let (groups, no_pedal) = self.shift_groups();
        let mut notes = vec![format!(
            "The gear is read in turn, so a shift falls between its last reading in the old gear and the first in the \
             new; the speed is the median over those rows (none further apart than {SHIFT_GAP_S:.0} s), the pedal \
             likewise, and a change of two gears may be two shifts made between two readings. Speed: {}. A group \
             needs {} shifts or more.",
            self.sides
                .iter()
                .flat_map(|s| s.speed_from.iter().cloned())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>()
                .join("; "),
            self.min_shifts()
        )];
        if no_pedal > 0 {
            notes.push(format!(
                "{} with no pedal reading left out of the table.",
                plural(no_pedal, "shift", "shifts")
            ));
        }
        notes.extend(self.shift_notes.iter().cloned());
        if groups.iter().all(|g| g.is_empty()) {
            return Some(Section {
                title,
                notes,
                tables: vec![],
                empty: Some("No shifts at those conditions.".into()),
            });
        }
        let min = self.min_shifts();
        let tables = if self.sides.len() == 1 {
            // the changes in order as rows, the pedal bands as columns
            let changes: Vec<Change> = groups[0]
                .keys()
                .map(|k| k.0)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            let cells: BTreeMap<(usize, usize), Stat> = groups[0]
                .iter()
                .map(|((c, b), st)| {
                    // the rows are drawn from the highest key down: the first change gets the highest
                    let row = changes.len() - 1 - changes.iter().position(|x| x == c).unwrap_or(0);
                    ((row, *b), *st)
                })
                .collect();
            let label = |y: usize| changes[changes.len() - 1 - y].words();
            self.grids_with(
                &cells,
                "Shift \\ pedal %",
                min,
                label,
                |x| band(SHIFT_PEDAL, x),
                |st| format!("{:.0}", st.median),
            )
        } else {
            vec![self.long(
                &groups,
                "Shift, pedal".into(),
                |(c, b): &(Change, usize)| {
                    format!("{}, pedal {} %", c.words(), band(SHIFT_PEDAL, *b))
                },
                min,
                |v| format!("{v:.0} mph"),
                |d| format!("{d:+.0} mph"),
            )]
        };
        let mut tables = tables;
        for t in &mut tables {
            t.caption = t
                .caption
                .replace("Readings", "Shifts")
                .replace("readings", "shifts");
        }
        Some(Section {
            title,
            notes,
            tables,
            empty: None,
        })
    }

    /// Every table's section in order: the maps, then the shift points.
    pub fn sections(&self) -> Vec<Section> {
        let mut v: Vec<Section> = self.maps.iter().map(|m| self.map_section(m)).collect();
        v.extend(self.shift_section());
        v
    }

    /// The limits seen, as `limits` finds them in each recording: a line each, then what could not be told.
    pub fn limit_lines(&self) -> Vec<String> {
        let mut v = vec![
            "Limits seen (the speed limiter and the rev limit as icarus logs limits finds them in each recording; each \
             is what it looks like, not known):"
                .to_string(),
        ];
        let many = self.sides.len() > 1;
        for (k, l) in self.limits.iter().enumerate() {
            let head = if many {
                format!("{}. {}: ", k + 1, self.sides[k].name)
            } else {
                String::new()
            };
            if l.seen.is_empty() {
                v.push(format!(
                    "- {head}none found in {}",
                    plural(l.recordings, "recording", "recordings")
                ));
            }
            for s in &l.seen {
                let mut line = format!("- {head}{}: {}", s.file, limits::line(&s.limit));
                if let (Some(kmh), true) = (s.limit.kmh, (s.factor - 1.0).abs() > 1e-9) {
                    line.push_str(&format!(
                        "; {} corrected by the speed factor x{:.3}",
                        crate::units::both("km/h", kmh * s.factor, 0),
                        s.factor
                    ));
                }
                v.push(line);
            }
            if l.held > 0 {
                v.push(format!(
                    "- {head}the throttle held back {} elsewhere (traction or stability control, torque management, a \
                     fault mode: not a limit of the tune as such)",
                    match l.held {
                        1 => "once".to_string(),
                        n => format!("{n} times"),
                    }
                ));
            }
            for c in &l.cannot {
                v.push(format!("- {head}cannot be told from {c}"));
            }
        }
        v.push(
            "A limit has to last a few readings to show at a recording's pace; icarus logs limits FILE says how long."
                .into(),
        );
        v
    }
}

/// Lines of cells in columns: the first left-aligned, the rest right-aligned (numbers), each as wide as its widest.
fn grid_text(lines: &[Vec<String>]) -> String {
    let n = lines.iter().map(Vec::len).max().unwrap_or(0);
    let w: Vec<usize> = (0..n)
        .map(|c| {
            lines
                .iter()
                .filter_map(|l| l.get(c))
                .map(|s| s.chars().count())
                .max()
                .unwrap_or(0)
        })
        .collect();
    let mut out = String::new();
    for l in lines {
        let cells: Vec<String> = l
            .iter()
            .enumerate()
            .map(|(c, s)| {
                if c == 0 {
                    format!("{s:<width$}", width = w[c])
                } else {
                    format!("{s:>width$}", width = w[c])
                }
            })
            .collect();
        out.push_str(cells.join("  ").trim_end());
        out.push('\n');
    }
    out
}

/// Everything observed in words and tables; `warm` is the coolant temperature as shown ("176 °F (80 °C)").
pub fn words(o: &Observed, warm: &str) -> String {
    let mut out = o.intro(warm).join("\n");
    out.push_str("\n\n");
    for l in o.side_lines() {
        out.push_str(&l);
        out.push('\n');
    }
    for sec in o.sections() {
        out.push_str(&format!("\n{}:\n", sec.title));
        for n in &sec.notes {
            out.push_str(n);
            out.push('\n');
        }
        if let Some(e) = &sec.empty {
            out.push_str(e);
            out.push('\n');
        }
        for t in &sec.tables {
            out.push_str(&format!("\n{}:\n", t.caption));
            out.push_str(&if t.heat || o.sides.len() == 1 {
                grid_text(&t.lines)
            } else {
                compare::columns(&t.lines)
            });
        }
    }
    let skipped = o.skipped_lines();
    if !skipped.is_empty() {
        out.push('\n');
        for l in skipped {
            out.push_str(&l);
            out.push('\n');
        }
    }
    out.push('\n');
    for l in o.limit_lines() {
        out.push_str(&l);
        out.push('\n');
    }
    out
}

/// A CSV field: quoted when it holds a comma or a quote.
fn field(s: &str) -> String {
    if s.contains([',', '"', '\n']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn opt(v: Option<f64>, dec: usize) -> String {
    v.map_or(String::new(), |x| format!("{x:.dec$}"))
}

/// Writes the tables as CSV files into `dir` (made if missing): a file a map (`ID.csv`: a row a cell with readings, each
/// side's), the shifts one by one (`shifts.csv`) and grouped (`shift-points.csv`), and the limits seen (`limits.csv`).
/// Refused inside a git repository's working tree: tables worked out from a real vehicle's drives stay out of
/// repositories, as the drives do. The files written.
pub fn write_csv(o: &Observed, dir: &Path) -> Result<Vec<PathBuf>, String> {
    if let Some(t) = crate::backup::work_tree_of(dir) {
        return Err(format!(
            "{}: inside a git repository ({}): tables from a vehicle's drives stay out of repositories",
            dir.display(),
            t.display()
        ));
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut written = vec![];
    let mut put = |name: &str, text: String| -> Result<(), String> {
        let p = dir.join(name);
        std::fs::write(&p, text).map_err(|e| format!("{}: {e}", p.display()))?;
        written.push(p);
        Ok(())
    };
    for m in &o.maps {
        let by = m.spec.by.short();
        let mut t = format!("side,rpm_from,rpm_to,{by}_from,{by}_to,median,count,thin\n");
        for (k, cells) in m.sides.iter().enumerate() {
            for ((y, x), st) in cells {
                let edges = m.spec.by.edges();
                t.push_str(&format!(
                    "{},{},{},{},{},{:.*},{},{}\n",
                    field(&o.sides[k].name),
                    RPM[*x],
                    RPM[*x + 1],
                    edges[*y],
                    edges[*y + 1].min(100.0),
                    m.spec.decimals + 1,
                    st.median,
                    st.count,
                    if st.count < o.min_count { "yes" } else { "no" }
                ));
            }
        }
        put(&format!("{}.csv", m.spec.id), t)?;
    }
    if o.shift_section().is_some() {
        let mut each = String::from(
            "side,file,time_s,change,speed_mph,speed_kmh,speed_kmh_as_read,pedal_pct,rpm_before,rpm_after\n",
        );
        for (k, list) in o.shifts.iter().enumerate() {
            for s in list {
                each.push_str(&format!(
                    "{},{},{:.2},{},{:.1},{:.1},{:.1},{},{},{}\n",
                    field(&o.sides[k].name),
                    field(&s.file),
                    s.at,
                    field(&s.change.words()),
                    mph(s.kmh),
                    s.kmh,
                    s.kmh_read,
                    opt(s.pedal, 1),
                    opt(s.rpm_before, 0),
                    opt(s.rpm_after, 0)
                ));
            }
        }
        put("shifts.csv", each)?;
        let (groups, _) = o.shift_groups();
        let mut g = String::from("side,change,pedal_from,pedal_to,median_mph,count,thin\n");
        for (k, cells) in groups.iter().enumerate() {
            for ((c, b), st) in cells {
                g.push_str(&format!(
                    "{},{},{},{},{:.1},{},{}\n",
                    field(&o.sides[k].name),
                    field(&c.words()),
                    SHIFT_PEDAL[*b],
                    SHIFT_PEDAL[*b + 1].min(100.0),
                    st.median,
                    st.count,
                    if st.count < o.min_shifts() {
                        "yes"
                    } else {
                        "no"
                    }
                ));
            }
        }
        put("shift-points.csv", g)?;
    }
    let mut l = String::from(
        "side,file,time_s,limit,seconds,speed_mph_as_read,speed_kmh_as_read,speed_mph_corrected,rpm\n",
    );
    for (k, seen) in o.limits.iter().enumerate() {
        for s in &seen.seen {
            let what = match s.limit.cause {
                limits::Cause::SpeedLimiter => "speed limiter",
                limits::Cause::RevLimit => "rev limit",
                limits::Cause::ThrottleLimit => "throttle held back",
            };
            l.push_str(&format!(
                "{},{},{:.2},{what},{:.2},{},{},{},{}\n",
                field(&o.sides[k].name),
                field(&s.file),
                s.limit.at,
                s.limit.seconds,
                opt(s.limit.kmh.map(mph), 1),
                opt(s.limit.kmh, 1),
                opt(s.limit.kmh.map(|k| mph(k * s.factor)), 1),
                opt(s.limit.rpm, 0)
            ));
        }
    }
    put("limits.csv", l)?;
    Ok(written)
}

#[cfg(test)]
mod tests;
