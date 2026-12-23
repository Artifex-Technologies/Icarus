//! Observed maps (ICA-264): a picture of what the tune does, reconstructed from recorded drives without reading the engine
//! computer's software. Nothing is sent to a vehicle: only recordings are read. Each table is the engine computer's
//! behavior as it was logged, per fuel blend when asked (`observe_by_fuel`), never its calibration itself: a cell holds
//! only the conditions that were driven, and a cell with fewer readings than the minimum is left blank, since a few
//! readings are not trustworthy.
//!
//! The tables, each over engine speed and engine load (the pedal for the drive-by-wire map), each cell the median of its
//! readings and how many:
//!
//! 1. ignition timing (PID 0E; Toyota's "Ignition advance (7E0 21 03)" only when no recording holds PID 0E), and knock
//!    retard (Toyota's "Knock feedback value" and "Knock correction, learned value", 700 22 105C);
//! 2. intake and exhaust cam timing, bank 1: the VVT target angles (700 22 106F, 1071) and the change (actual) angles;
//! 3. commanded lambda (PID 44: where it goes rich is power enrichment) and each bank's front wide-band lambda;
//! 4. the commanded throttle (PID 4C, else throttle position) against the accelerator pedal (PID 49, 4A or Toyota's
//!    700 22 1059) and engine speed: the drive-by-wire map;
//! 5. shift points: each change of "Gear (700 22 1621)" with the road speed (corrected by the vehicle's saved speed
//!    factor, else as reported, which is said) and the pedal then (the drive-by-wire map's pedal), grouped by the change
//!    and a pedal band; and lock-up turning on and off, when an on/off lock-up column is recorded;
//! 6. the limits seen: the speed limiter and the rev limit, as `limits` (`icarus logs limits`) finds them.
//!
//! **One column a table.** A value may be in more than one column (PID 4C and PID 11, PID 49 and Toyota's 1059, which
//! rest at different readings), and recordings differ in which they hold. Each table reads one column for the whole run,
//! chosen across every recording (`Prefer`), never a column a recording; a recording that holds only another is not
//! pooled into it, and that is said. The pedal is chosen once, for the pedal map and the shift points alike. Columns are
//! found by their names and PIDs, never by their place; a table whose columns no recording holds is skipped, and said so.
//!
//! The rows used are the comparison's (`compare`): the engine warm (coolant at `compare::WARM_C` or more, a reading held
//! for a minute at most) and running (over `RUNNING_RPM`). The engine maps (1-3) leave out fuel cut too, and the rows
//! within `wot::FUEL_CUT_AROUND_S` either side of it (coasting as the summary counts it, or lambda as the full-throttle
//! summary counts it: commanded under `wot::FUEL_CUT_COMMANDED`, a front sensor at `wot::FUEL_CUT_LAMBDA` or more): no
//! fuel burns there, and Toyota's commanded lambda reads near 0.5 there.
//!
//! **Each file once.** A recording is read and reduced to what the tables need (`reduce`: the readings by cell of every
//! column a table could read, its shifts, its limits, its `#` lines), and its text let go before the next is read; the
//! sides (one, or a blend each) are pooled from those (`observe`, `observe_by_fuel`), so grouping them again needs no
//! file read again. A scan can be stopped between files (`gather`).

use super::{compare, limits, samples, series_keeping, wot, Cut, LeftOut, Series, RUNNING_RPM};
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
/// The pedal bands shift points are grouped by: points above the pedal's rest reading, the first of them the foot off it.
/// A sensor does not rest at 0 (my truck's D reads 15.7 %), so a band of its own percent from 0 to 20 would be shifts
/// while coasting and light-foot shifts in one (ICA-270).
pub const SHIFT_PEDAL: &[f64] = &[0.0, 2.0, 10.0, 20.0, 35.0, 101.0];
/// The pedal let up by this many points or more from one reading to the next is a lift, and the maps over engine load
/// leave out the rows from it to this long (seconds) after: the load falls at once, the timing and the fuel follow, and
/// a cell would show the change, not the map.
pub const LIFT: f64 = 5.0;
pub const LIFT_S: f64 = 1.0;
/// A lambda sensor's stop: its lowest reading, when it was read this often and twice as often as the next step up. A
/// value that really varied thins out toward its end; one held at the end of a sensor's range piles up there.
const STOP_READINGS: usize = 10;
const LAMBDA_STEP: f64 = 0.01;

/// Where a value's column is found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// A standard value (service 01) by its PID: the column the recorder names "{name} [{unit}]".
    Pid(u8),
    /// A module value by how its column's name begins (case ignored): "Knock feedback value (700 22 105C)", or the same
    /// value read from another module or ID: "Knock feedback value (".
    Named(&'static str),
    /// As `Named`, bank 1 only: a name that says bank 2 ("B2", "bank 2") is never it.
    Bank1(&'static str),
}

impl Source {
    /// Whether a column of this name is this value (a module's raw answers, `[hex]`, are never one).
    pub fn matches(self, name: &str) -> bool {
        let n = name.to_lowercase();
        if n.ends_with("[hex]") {
            return false;
        }
        match self {
            Source::Pid(p) => crate::j1979::pid(p).is_some_and(|pid| {
                let bare = pid.name.to_lowercase();
                n == bare || n == format!("{bare} [{}]", pid.unit.to_lowercase())
            }),
            Source::Named(start) => n.starts_with(&start.to_lowercase()),
            Source::Bank1(start) => {
                n.starts_with(&start.to_lowercase()) && !n.contains(" b2") && !n.contains("bank 2")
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
            Source::Named(n) | Source::Bank1(n) => n.trim_end_matches(" (").to_string(),
        }
    }
}

/// Which of a value's columns a table reads, chosen once across every recording of the run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prefer {
    /// The first source in the list that any recording holds a reading of (PID 0E before Toyota's ignition advance, an
    /// unscaled byte in some module-data sets; the commanded throttle, the map's own output, before the plate's
    /// position).
    First,
    /// The column with the most readings over all the recordings.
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

/// One map: what it shows, the columns it may read, how one is chosen, how many decimals, and what its rows are.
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
        sources: &[Source::Pid(0x0E), Source::Named("Ignition advance (7E0 21 03)")],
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
        prefer: Prefer::Most,
        decimals: 1,
        by: By::Load,
    },
    Spec {
        id: "knock-learned",
        title: "Knock learning: the timing the engine computer has learned it may add",
        sources: &[
            Source::Named("Knock correction, learned value (700 22 105C)"),
            Source::Named("Knock correction, learned value ("),
        ],
        prefer: Prefer::Most,
        decimals: 1,
        by: By::Load,
    },
    Spec {
        id: "intake-cam-target",
        title: "Intake cam timing, bank 1, target angle (degrees)",
        sources: &[
            Source::Named("Intake VVT target angle B1 (700 22 106F)"),
            Source::Bank1("Intake VVT target angle"),
        ],
        prefer: Prefer::Most,
        decimals: 1,
        by: By::Load,
    },
    Spec {
        id: "intake-cam-actual",
        title: "Intake cam timing, bank 1, change (actual) angle (degrees)",
        sources: &[
            Source::Bank1("Intake VVT change angle"),
            Source::Bank1("Intake VVT actual angle"),
        ],
        prefer: Prefer::Most,
        decimals: 1,
        by: By::Load,
    },
    Spec {
        id: "exhaust-cam-target",
        title: "Exhaust cam timing, bank 1, target angle (degrees)",
        sources: &[
            Source::Named("Exhaust VVT target angle B1 (700 22 1071)"),
            Source::Bank1("Exhaust VVT target angle"),
        ],
        prefer: Prefer::Most,
        decimals: 1,
        by: By::Load,
    },
    Spec {
        id: "exhaust-cam-actual",
        title: "Exhaust cam timing, bank 1, change (actual) angle (degrees)",
        sources: &[
            Source::Bank1("Exhaust VVT change angle"),
            Source::Bank1("Exhaust VVT actual angle"),
        ],
        prefer: Prefer::Most,
        decimals: 1,
        by: By::Load,
    },
    Spec {
        id: "commanded-lambda",
        title: "Commanded lambda (under 1.00 is richer than chemically correct: power enrichment where it drops)",
        sources: &[Source::Pid(0x44)],
        prefer: Prefer::Most,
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

/// The accelerator pedal: PID 49 (D), 4A (E), or Toyota's own; the one with the most readings over the run.
pub const PEDAL_SOURCES: &[Source] = &[
    Source::Pid(0x49),
    Source::Pid(0x4A),
    Source::Named("Accelerator pedal as the engine computer reads it ("),
    // the same request as recorded before ICA-268, on a scale that read low: never pooled with the one above
    Source::Named("Accelerator pedal (700 22 1059)"),
    Source::Named("Accelerator pedal ("),
];
/// The gear the transmission is in: the first of these any recording holds.
pub const GEAR_SOURCES: &[Source] = &[Source::Named("Gear (700 22 1621)"), Source::Named("Gear (")];
/// The torque converter's lock-up, on or off (Toyota writes it as words): the first of these any recording holds, and
/// only a column that is a state (`state_name`, every reading on or off), never a duty or a pressure.
pub const LOCKUP_SOURCES: &[Source] = &[
    Source::Named("Lock up state (700 22 1620)"),
    Source::Named("Lock up state ("),
    Source::Named("Torque converter lock-up"),
    Source::Named("Torque converter lockup"),
    Source::Named("Lock-up"),
    Source::Named("Lockup"),
];

/// Whether a column's name can be an on/off state: no unit (a duty, a pressure, a slip has one) and no word of a measure.
fn state_name(name: &str) -> bool {
    let n = name.to_lowercase();
    let unit = n
        .rsplit_once(" [")
        .map(|(_, u)| u.trim_end_matches(']').trim().to_string());
    unit.is_none_or(|u| u.is_empty())
        && ![
            "duty", "pressure", "solenoid", "current", "slip", "rate", "speed", "angle",
        ]
        .iter()
        .any(|w| n.contains(w))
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

/// The columns of `names` that `sources` find, each once, with the first source that finds it: (column, source).
fn candidates(names: &[String], sources: &[Source]) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = vec![];
    for (k, src) in sources.iter().enumerate() {
        for (c, n) in names.iter().enumerate() {
            if src.matches(n) && !out.iter().any(|x| x.0 == c) {
                out.push((c, k));
            }
        }
    }
    out
}

/// A column one recording holds, as the choosing across recordings needs it: its name, the first source that finds it,
/// how many readings it has, and its lowest reading (a pedal's rest).
#[derive(Clone, Debug, PartialEq)]
struct Col {
    name: String,
    source: usize,
    readings: usize,
    lowest: Option<f64>,
}

/// A column's name as recordings are pooled by it. Toyota's knock values carried no unit before ICA-268; they are the
/// same degrees, so a recording made before is pooled with one made after.
fn pooled_name(name: &str) -> String {
    let bare = name.strip_suffix(" []").unwrap_or(name);
    if bare.to_lowercase().starts_with("knock ") && bare.ends_with("(700 22 105C)") {
        format!("{bare} [°]")
    } else {
        name.to_string()
    }
}

impl Col {
    fn of(s: &Series, c: usize, source: usize) -> Col {
        let v = s.cols[c].iter().flatten().filter(|v| v.is_finite());
        Col {
            name: pooled_name(&s.names[c]),
            source,
            readings: v.clone().count(),
            lowest: v.copied().reduce(f64::min),
        }
    }
}

/// The column a table reads over the whole run: among `cols` (each recording's), the one `prefer` picks, by name.
fn choose<'a>(cols: impl Iterator<Item = &'a Col>, prefer: Prefer) -> Option<String> {
    // (lowest source, readings over all the recordings) by name
    let mut tally: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    for c in cols.filter(|c| c.readings > 0) {
        let t = tally.entry(&c.name).or_insert((c.source, 0));
        t.0 = t.0.min(c.source);
        t.1 += c.readings;
    }
    let key = |t: &(usize, usize)| match prefer {
        Prefer::First => (t.0, std::cmp::Reverse(t.1)),
        Prefer::Most => (0, std::cmp::Reverse(t.1)),
    };
    tally
        .iter()
        .min_by(|a, b| key(a.1).cmp(&key(b.1)).then(a.1 .0.cmp(&b.1 .0)))
        .map(|(n, _)| n.to_string())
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

/// A recording file read and reduced (`reduce`), its text let go.
pub fn reduce_path(path: &Path) -> Result<Reduced, String> {
    let input = Input::read(path)?;
    reduce(&input)
}

/// Each file reduced in turn (`reduce_path`), and the names of those that do not read or hold no rows; None when `stop`
/// says to stop, asked before each file (a newer scan has begun).
pub fn reduce_paths(
    paths: &[PathBuf],
    stop: &dyn Fn() -> bool,
) -> Option<(Vec<Reduced>, Vec<String>)> {
    let (mut out, mut unread) = (vec![], vec![]);
    for p in paths {
        if stop() {
            return None;
        }
        match reduce_path(p) {
            Ok(r) => out.push(r),
            Err(_) => unread.push(p.file_name().map_or(p.display().to_string(), |f| {
                f.to_string_lossy().into_owned()
            })),
        }
    }
    Some((out, unread))
}

/// The recordings a scan reads (`drivelog::scan`: a vehicle's, given its folder, else every recording a vehicle made),
/// each reduced: those that read and hold rows, the names of those that do not, and what the scan says. None when `stop`
/// says to stop.
#[allow(clippy::type_complexity)]
pub fn gather(
    vehicle: Option<&Path>,
    stop: &dyn Fn() -> bool,
) -> Option<(Vec<Reduced>, Vec<String>, Option<String>)> {
    let (paths, note) = super::scan(vehicle);
    let (reduced, unread) = reduce_paths(&paths, stop)?;
    Some((reduced, unread, note))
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

/// One column a map could read in one recording, with its readings by cell; for the pedal map, one for each pedal
/// column the recording holds (`pedal`).
#[derive(Clone, Debug)]
struct Cand {
    col: Col,
    pedal: Option<String>,
    cells: Samples,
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

    fn is_lockup(self) -> bool {
        matches!(self, Change::LockOn(_) | Change::LockOff(_))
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
    /// The pedal then (the median over the same rows), %, as the run's pedal column reads.
    pub pedal: Option<f64>,
    /// Engine speed at the last reading of the old state, and at the first of the new.
    pub rpm_before: Option<f64>,
    pub rpm_after: Option<f64>,
}

/// A shift as one recording gives it: the pedal then in each of its pedal columns (in the order of `Reduced::pedals`),
/// since which one the run reads is chosen across recordings.
#[derive(Clone, Debug)]
struct RawShift {
    shift: Shift,
    pedals: Vec<Option<f64>>,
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

/// One recording reduced to what the tables need: its text is not kept.
#[derive(Clone, Debug)]
pub struct Reduced {
    pub name: String,
    /// Its `#` lines: what a blend is told by.
    hashes: Vec<String>,
    rows: usize,
    kept: usize,
    notes: Vec<String>,
    /// The engine speed and engine load columns.
    rpm: Option<String>,
    load: Option<String>,
    /// For each of `MAPS`, each column it could read here.
    maps: Vec<Vec<Cand>>,
    pedals: Vec<Col>,
    gear: Option<Col>,
    lockup: Option<Col>,
    shifts: Vec<RawShift>,
    limits: Result<limits::Found, String>,
    factor: f64,
    speed_from: String,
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
    /// The run's pedal column's lowest reading here (its rest), when one was read.
    pub pedal_rest: Option<f64>,
}

/// One map, read: its spec, the one column it read and in how many recordings, its rows' and columns' own columns, the
/// recordings that hold only another of its columns (not pooled), and each side's cells keyed (row band, engine speed
/// band).
#[derive(Clone, Debug)]
pub struct Map {
    pub spec: &'static Spec,
    pub column: String,
    pub recordings: usize,
    /// (the rows' column: engine load or the pedal, the engine speed column).
    pub axes: (String, String),
    pub not_pooled: Vec<String>,
    pub sides: Vec<BTreeMap<(usize, usize), Stat>>,
    /// A lambda sensor's stop (`stop_of`): the reading, and how many there are.
    pub stop: Option<(f64, usize)>,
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
    /// The pedal column the run reads (the pedal map's rows, the shift points' bands).
    pub pedal: Option<String>,
    /// Each side's shifts and lock-up changes, in time order per recording.
    pub shifts: Vec<Vec<Shift>>,
    /// Why there are no shift points, or no lock-up, and recordings whose gear or lock-up column is another.
    pub shift_notes: Vec<String>,
    pub limits: Vec<LimitsSeen>,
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

/// The nearest reading of column `c` at row `i` or before it (`back`), or at it or after it, within `SHIFT_GAP_S`.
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

/// The rows `within` seconds or less either side of a row `marked` marks (the rows marked too).
fn around(t: &[f64], marked: &[bool], within: f64) -> Vec<bool> {
    let n = t.len();
    let mut out = vec![false; n];
    let mut last: Option<f64> = None;
    for i in 0..n {
        if marked[i] {
            last = Some(t[i]);
        }
        out[i] = last.is_some_and(|l| (t[i] - l).abs() <= within);
    }
    let mut next: Option<f64> = None;
    for i in (0..n).rev() {
        if marked[i] {
            next = Some(t[i]);
        }
        if next.is_some_and(|x| (x - t[i]).abs() <= within) {
            out[i] = true;
        }
    }
    out
}

/// The rows from each lift of the pedal to `LIFT_S` after it.
fn after_lifts(s: &Series, pedal: Option<usize>) -> Vec<bool> {
    let mut out = vec![false; s.t.len()];
    let mut last: Option<(f64, f64)> = None;
    let mut lifted: Option<f64> = None;
    for (i, &t) in s.t.iter().enumerate() {
        if let Some(p) = at(s, pedal, i) {
            if last.is_some_and(|(t0, p0)| t - t0 <= wot::GAP_S && p0 - p >= LIFT) {
                lifted = Some(t);
            }
            last = Some((t, p));
        }
        out[i] = lifted.is_some_and(|l| t - l <= LIFT_S);
    }
    out
}

/// Where a lambda sensor's readings stop, when they pile up at their lowest (`STOP_READINGS`): that reading, and how many.
fn stop_of<'a>(cells: impl Iterator<Item = &'a Samples> + Clone) -> Option<(f64, usize)> {
    let all = || cells.clone().flat_map(|c| c.values().flatten().copied());
    let lowest = all().reduce(f64::min).filter(|l| *l < 1.0)?;
    let near = |x: f64| all().filter(|v| (v - x).abs() < LAMBDA_STEP / 2.0).count();
    let n = near(lowest);
    (n >= STOP_READINGS && n >= 2 * near(lowest + LAMBDA_STEP)).then_some((lowest, n))
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!(
        "{} {}",
        thousands(n as f64),
        if n == 1 { one } else { many }
    )
}

/// One recording reduced to what the tables need, its text read once: the readings by cell of every column a table could
/// read (each with every pedal column, for the pedal map), its pedal, gear and lock-up columns, its shifts, its limits.
pub fn reduce(input: &Input) -> Result<Reduced, String> {
    let name = &input.name;
    // lock-up is written as words: those cells are kept as written, in the same pass
    let maybe_lockup = |n: &str| state_name(n) && LOCKUP_SOURCES.iter().any(|src| src.matches(n));
    let (s, written) =
        series_keeping(&input.text, &maybe_lockup).map_err(|e| format!("{name}: {e}"))?;
    let n = s.t.len();
    let first = |src: Source| s.names.iter().position(|c| src.matches(c));
    let rpm = first(Source::Pid(0x0C));
    let load = first(Source::Pid(0x04));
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
    // fuel cut, and the rows a second either side of it: coasting as the summary counts it, or lambda as the
    // full-throttle summary counts it
    let left = LeftOut::of(&s);
    let commanded = first(Source::Pid(0x44));
    let fronts: Vec<usize> = [0x24, 0x28, 0x34, 0x38]
        .iter()
        .filter_map(|p| first(Source::Pid(*p)))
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
    let near_cut = around(&s.t, &cut, wot::FUEL_CUT_AROUND_S);
    let cols_of = |sources: &[Source]| -> Vec<(usize, Col)> {
        candidates(&s.names, sources)
            .into_iter()
            .map(|(c, k)| (c, Col::of(&s, c, k)))
            .filter(|(_, c)| c.readings > 0)
            .collect()
    };
    let pedals = cols_of(PEDAL_SOURCES);
    let lifted = after_lifts(
        &s,
        pedals.iter().max_by_key(|(_, c)| c.readings).map(|p| p.0),
    );
    let maps = MAPS
        .iter()
        .map(|spec| {
            let mut out = vec![];
            for (col, c) in cols_of(spec.sources) {
                let v = |i: usize| s.cols[col][i];
                let rows: Vec<(Option<usize>, Option<String>)> = match spec.by {
                    By::Load => vec![(load, None)],
                    By::Pedal => pedals
                        .iter()
                        .map(|(p, pc)| (Some(*p), Some(pc.name.clone())))
                        .collect(),
                };
                for (y, pedal) in rows {
                    let cells = match (y, rpm) {
                        (Some(y), Some(x)) => samples(
                            &s,
                            &[(y, Cut(spec.by.edges())), (x, Cut(RPM))],
                            |i| keep[i] && (spec.by == By::Pedal || !(near_cut[i] || lifted[i])),
                            &v,
                        )
                        .into_iter()
                        .map(|(k, v)| ((k[0], k[1]), v))
                        .collect(),
                        _ => Samples::new(),
                    };
                    out.push(Cand {
                        col: c.clone(),
                        pedal,
                        cells,
                    });
                }
            }
            out
        })
        .collect();
    // shifts: each change of the gear, and of lock-up, in this recording's first gear and lock-up columns
    let speed = first(Source::Pid(0x0D));
    let gear = cols_of(GEAR_SOURCES)
        .into_iter()
        .min_by_key(|(_, c)| (c.source, std::cmp::Reverse(c.readings)));
    let gears: Vec<(usize, Option<u8>)> = match &gear {
        Some((g, _)) => (0..n)
            .filter_map(|i| at(&s, Some(*g), i).map(|v| (i, gear_of(v))))
            .collect(),
        None => vec![],
    };
    // lock-up: a column that is a state, every reading of it on or off, the first source first
    let lockup = written
        .iter()
        .filter_map(|(c, cells)| {
            let source = LOCKUP_SOURCES
                .iter()
                .position(|src| src.matches(&s.names[*c]))?;
            let read: Vec<(usize, Option<bool>)> = cells
                .iter()
                .enumerate()
                .filter_map(|(i, v)| Some((i, lockup_state(v.as_ref()?))))
                .collect();
            let states = read.iter().filter(|r| r.1.is_some()).count();
            (states > 0 && states == read.len()).then(|| {
                let col = Col {
                    name: s.names[*c].clone(),
                    source,
                    readings: states,
                    lowest: None,
                };
                (col, read)
            })
        })
        .min_by_key(|(c, _)| c.source);
    let shift_at = |ia: usize, ib: usize, change: Change| -> Option<RawShift> {
        let kmh_read = median_over(&s, speed, ia, ib)?;
        Some(RawShift {
            shift: Shift {
                file: name.clone(),
                at: s.t[ib],
                change,
                kmh: kmh_read * input.speed_factor,
                kmh_read,
                pedal: None,
                rpm_before: near(&s, rpm, ia, true),
                rpm_after: near(&s, rpm, ib, false),
            },
            pedals: pedals
                .iter()
                .map(|(p, _)| median_over(&s, Some(*p), ia, ib))
                .collect(),
        })
    };
    let mut shifts: Vec<RawShift> = transitions(&s, &keep, &gears)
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
    if let Some((_, locks)) = &lockup {
        // the gear then: its last reading at or before the change
        let gear_then = |i: usize| {
            gears
                .iter()
                .rev()
                .find(|(j, _)| *j <= i && s.t[i] - s.t[*j] <= SHIFT_GAP_S)
                .and_then(|(_, g)| *g)
        };
        shifts.extend(
            transitions(&s, &keep, locks)
                .into_iter()
                .filter_map(|(ia, ib, _, on)| {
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
                }),
        );
        shifts.sort_by(|a, b| a.shift.at.total_cmp(&b.shift.at));
    }
    if gear.is_some() && speed.is_none() {
        notes.push(format!(
            "{name}: no vehicle speed column, so its shifts have no speed and are left out"
        ));
    }
    Ok(Reduced {
        name: name.clone(),
        hashes: super::hashes(&input.text)
            .into_iter()
            .map(str::to_string)
            .collect(),
        rows: n,
        kept,
        notes,
        rpm: rpm.map(|c| s.names[c].clone()),
        load: load.map(|c| s.names[c].clone()),
        maps,
        pedals: pedals.into_iter().map(|(_, c)| c).collect(),
        gear: gear.map(|(_, c)| c),
        lockup: lockup.map(|(c, _)| c),
        shifts,
        limits: limits::find(&s),
        factor: input.speed_factor,
        speed_from: input.speed_from.clone(),
    })
}

/// What was observed in these recordings, as one side.
pub fn observe(files: &[Reduced], min_count: usize) -> Result<Observed, String> {
    if files.is_empty() {
        return Err("no recordings to read".into());
    }
    observe_sides(
        vec![("These recordings".into(), files.iter().collect())],
        min_count,
    )
}

/// What was observed, each blend its own side (the highest octane first, as `compare::by_fuel` groups them, by the
/// recordings' `#` lines alone), and the names of the recordings left out because their blend is not known.
pub fn observe_by_fuel(
    files: &[Reduced],
    min_count: usize,
) -> Result<(Observed, Vec<String>), String> {
    let heads: Vec<(String, String)> = files
        .iter()
        .enumerate()
        .map(|(i, r)| (i.to_string(), r.hashes.join("\n")))
        .collect();
    let (pools, unknown) = compare::by_fuel(heads);
    let index = |k: &str| k.parse::<usize>().unwrap_or(usize::MAX);
    let unknown: Vec<String> = unknown
        .iter()
        .filter_map(|k| files.get(index(k)).map(|r| r.name.clone()))
        .collect();
    if pools.is_empty() {
        return Err(format!(
            "observing by fuel needs drives with a known blend; none of the {} has one (no fuel log then, or the first \
             tank logged)",
            plural(files.len(), "recording", "recordings")
        ));
    }
    let sides = pools
        .into_iter()
        .map(|(blend, recs)| {
            let mut side: Vec<&Reduced> = recs
                .iter()
                .filter_map(|(k, _)| files.get(index(k)))
                .collect();
            side.sort_by(|a, b| a.name.cmp(&b.name));
            (blend, side)
        })
        .collect();
    Ok((observe_sides(sides, min_count)?, unknown))
}

/// The names in a list of columns other than the one chosen, said once each.
fn others<'a>(cols: impl Iterator<Item = &'a str>, chosen: &str) -> Vec<String> {
    let mut v: Vec<String> = vec![];
    for c in cols.filter(|c| *c != chosen) {
        if !v.iter().any(|x| x == c) {
            v.push(c.to_string());
        }
    }
    v
}

/// What was observed, each side (its name and its recordings) pooled, each table from one column chosen over them all.
pub fn observe_sides(
    sides: Vec<(String, Vec<&Reduced>)>,
    min_count: usize,
) -> Result<Observed, String> {
    if sides.iter().all(|(_, f)| f.is_empty()) {
        return Err("none of the recordings has rows to read".into());
    }
    let all = || sides.iter().flat_map(|(_, f)| f.iter().copied());
    // the pedal, once for the run: the pedal map's rows and the shift points' bands
    let pedal = choose(all().flat_map(|f| f.pedals.iter()), Prefer::Most);
    let pedal_of = |f: &Reduced| {
        pedal
            .as_ref()
            .and_then(|p| f.pedals.iter().position(|c| &c.name == p))
    };
    let side_list: Vec<Side> = sides
        .iter()
        .map(|(name, files)| {
            let mut side = Side {
                name: name.clone(),
                ..Default::default()
            };
            for &f in files {
                side.files.push(f.name.clone());
                side.rows += f.rows;
                side.kept += f.kept;
                side.notes.extend(f.notes.iter().cloned());
                if !side.speed_from.contains(&f.speed_from) {
                    side.speed_from.push(f.speed_from.clone());
                }
                if let Some(rest) = pedal_of(f).and_then(|k| f.pedals[k].lowest) {
                    side.pedal_rest = Some(side.pedal_rest.map_or(rest, |r: f64| r.min(rest)));
                }
            }
            side
        })
        .collect();
    let rpm_name = all()
        .find_map(|f| f.rpm.clone())
        .unwrap_or_else(|| "engine speed".into());
    let load_name = all()
        .find_map(|f| f.load.clone())
        .unwrap_or_else(|| "engine load".into());
    let mut maps = vec![];
    let mut skipped = vec![];
    for (k, spec) in MAPS.iter().enumerate() {
        // a pedal map's columns as read by the run's pedal only
        let usable = |c: &&Cand| spec.by == By::Load || c.pedal.is_some() && c.pedal == pedal;
        let Some(column) = choose(
            all().flat_map(|f| f.maps[k].iter().filter(usable).map(|c| &c.col)),
            spec.prefer,
        ) else {
            let looked = match spec.by {
                By::Load => looked_for(spec.sources),
                By::Pedal => format!(
                    "{}, with a pedal: {}",
                    looked_for(spec.sources),
                    looked_for(PEDAL_SOURCES)
                ),
            };
            skipped.push((spec.title, looked));
            continue;
        };
        let mut recordings = 0;
        let mut not_pooled = vec![];
        let stop = spec
            .title
            .starts_with("Wide-band")
            .then(|| {
                stop_of(
                    all()
                        .flat_map(|f| f.maps[k].iter())
                        .filter(|c| c.col.name == column)
                        .map(|c| &c.cells),
                )
            })
            .flatten();
        let per_side = sides
            .iter()
            .map(|(_, files)| {
                let mut pooled: Samples = BTreeMap::new();
                for f in files {
                    let mine: Vec<&Cand> = f.maps[k].iter().filter(usable).collect();
                    match mine.iter().find(|c| c.col.name == column) {
                        Some(c) => {
                            recordings += 1;
                            for (key, v) in &c.cells {
                                pooled.entry(*key).or_default().extend(v);
                            }
                        }
                        None if !mine.is_empty() => not_pooled.push(format!(
                            "{}: its {} is not pooled with {column} (one column a table)",
                            f.name,
                            others(mine.iter().map(|c| c.col.name.as_str()), &column).join(", ")
                        )),
                        // a pedal map's column read by another pedal only
                        None if !f.maps[k].is_empty() => not_pooled.push(format!(
                            "{}: its pedal {} is not pooled with {} (one column a table)",
                            f.name,
                            others(
                                f.maps[k].iter().filter_map(|c| c.pedal.as_deref()),
                                pedal.as_deref().unwrap_or_default()
                            )
                            .join(", "),
                            pedal.as_deref().unwrap_or("no pedal")
                        )),
                        None => {}
                    }
                }
                pooled
                    .into_iter()
                    .filter_map(|(key, v)| Some((key, stat(v)?)))
                    .collect()
            })
            .collect();
        let rows = match spec.by {
            By::Load => load_name.clone(),
            By::Pedal => pedal.clone().unwrap_or_default(),
        };
        maps.push(Map {
            spec,
            column,
            recordings,
            axes: (rows, rpm_name.clone()),
            not_pooled,
            sides: per_side,
            stop,
        });
    }
    // the gear and lock-up columns, once for the run
    let gear = choose(all().filter_map(|f| f.gear.as_ref()), Prefer::First);
    let lockup = choose(all().filter_map(|f| f.lockup.as_ref()), Prefer::First);
    let mut shift_notes = vec![];
    match &gear {
        None => shift_notes.push(format!(
            "Shift points: skipped, no recording has a gear column (looked for: {}).",
            looked_for(GEAR_SOURCES)
        )),
        Some(g) => {
            for f in all() {
                if let Some(other) = f.gear.as_ref().filter(|c| &c.name != g) {
                    shift_notes.push(format!(
                        "{}: its gear column {} is not pooled with {g} (one column a table).",
                        f.name, other.name
                    ));
                }
            }
        }
    }
    match &lockup {
        None => shift_notes.push(format!(
            "Lock-up: not shown, no recording has an on/off lock-up column (looked for: {}).",
            looked_for(LOCKUP_SOURCES)
        )),
        Some(l) => {
            for f in all() {
                if let Some(other) = f.lockup.as_ref().filter(|c| &c.name != l) {
                    shift_notes.push(format!(
                        "{}: its lock-up column {} is not pooled with {l} (one column a table).",
                        f.name, other.name
                    ));
                }
            }
        }
    }
    let same = |c: &Option<Col>, chosen: &Option<String>| {
        c.as_ref().map(|c| &c.name) == chosen.as_ref() && chosen.is_some()
    };
    let shifts = sides
        .iter()
        .map(|(_, files)| {
            files
                .iter()
                .flat_map(|f| {
                    let f: &Reduced = f;
                    let p = pedal_of(f);
                    let (by_gear, by_lock) = (same(&f.gear, &gear), same(&f.lockup, &lockup));
                    f.shifts
                        .iter()
                        .filter(move |r| {
                            if r.shift.change.is_lockup() {
                                by_lock && by_gear
                            } else {
                                by_gear
                            }
                        })
                        .map(move |r| Shift {
                            pedal: p.and_then(|k| r.pedals.get(k).copied().flatten()),
                            ..r.shift.clone()
                        })
                })
                .collect()
        })
        .collect();
    let limits = sides
        .iter()
        .map(|(_, files)| {
            let mut l = LimitsSeen {
                recordings: files.len(),
                ..Default::default()
            };
            for f in files {
                match &f.limits {
                    Ok(found) => {
                        for lim in &found.limits {
                            if lim.cause == limits::Cause::ThrottleLimit {
                                l.held += 1;
                            } else {
                                l.seen.push(Seen {
                                    file: f.name.clone(),
                                    limit: lim.clone(),
                                    factor: f.factor,
                                });
                            }
                        }
                    }
                    Err(why) => l.cannot.push(format!("{}: {why}", f.name)),
                }
            }
            l
        })
        .collect();
    Ok(Observed {
        sides: side_list,
        min_count,
        maps,
        skipped,
        pedal,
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

/// A shift points' pedal band: "foot off", or the points above rest, "10-20".
fn shift_band(k: usize) -> String {
    match k {
        0 => "foot off".into(),
        k => band(SHIFT_PEDAL, k),
    }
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
                 count is shown). Each table reads one column over every recording.",
                self.min_count
            ),
            format!(
                "Only rows with the engine warm (coolant {warm} or more) and running (over {RUNNING_RPM:.0} rpm). The \
                 engine maps leave out fuel cut too (coasting with the pedal at rest, commanded lambda under {}, or a \
                 front sensor at lambda {} or more) and the rows {} s either side of it: no fuel burns there. Each value \
                 is the median of its cell's readings; each band holds its lower edge and not its upper.",
                wot::FUEL_CUT_COMMANDED,
                wot::FUEL_CUT_LAMBDA,
                wot::FUEL_CUT_AROUND_S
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

    /// The pedal's rest, in words, when it was read.
    fn pedal_rest(&self) -> Option<String> {
        let rest: Vec<String> = self
            .sides
            .iter()
            .filter_map(|s| s.pedal_rest.map(|r| format!("{r:.1} %")))
            .collect();
        (!rest.is_empty()).then(|| {
            format!(
                "The pedal ({}) is its column's own percent; it reads {} at rest (its lowest).",
                self.pedal.as_deref().unwrap_or("not read"),
                rest.join(" / ")
            )
        })
    }

    /// A map's section: one side as a grid (high rows at the top, as a tuner's table is read; one grid of medians, one of
    /// counts), several sides as rows of cells side by side with each side's difference from the first.
    pub fn map_section(&self, m: &Map) -> Section {
        let spec = m.spec;
        let mut notes = vec![format!(
            "From {} ({}), by {} and {}.",
            m.column,
            plural(m.recordings, "recording", "recordings"),
            m.axes.0,
            m.axes.1
        )];
        notes.extend(m.not_pooled.iter().map(|n| format!("{n}.")));
        if spec.by == By::Pedal {
            notes.extend(self.pedal_rest());
        } else {
            notes.push(format!(
                "Left out: the {LIFT_S:.0} s after the pedal was let up by {LIFT:.0} points or more. Load is a share of \
                 what the engine can draw at that altitude, so a cell holds less air, and often more timing, the higher \
                 the drive."
            ));
        }
        if let Some((l, n)) = m.stop {
            notes.push(format!(
                "{l:.2} is as low as this sensor reads ({n} readings at exactly that): where a cell shows it, the \
                 mixture was that rich or richer."
            ));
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

    /// Each side's shift points grouped: (change, band of the pedal above its rest) to the road speeds (mph) of its shifts, and how many shifts
    /// had no pedal reading.
    fn shift_groups(&self) -> (Vec<ShiftGroups>, usize) {
        let mut no_pedal = 0;
        // one rest for the run: the pedal column's lowest reading in any recording
        let rest = self
            .sides
            .iter()
            .filter_map(|s| s.pedal_rest)
            .reduce(f64::min)
            .unwrap_or(0.0);
        let groups = self
            .shifts
            .iter()
            .map(|list| {
                let mut g: BTreeMap<(Change, usize), Vec<f64>> = BTreeMap::new();
                for s in list {
                    match s
                        .pedal
                        .and_then(|p| Cut(SHIFT_PEDAL).band((p - rest).max(0.0)))
                    {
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
        let title = "Shift points: road speed (mph) at each shift and lock-up change, by the pedal then (points above its rest)".to_string();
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
        notes.extend(self.pedal_rest());
        if no_pedal > 0 {
            notes.push(format!(
                "{} with no reading of the pedal column left out of the table.",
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
                "Shift \\ pedal above rest",
                min,
                label,
                shift_band,
                |st| format!("{:.0}", st.median),
            )
        } else {
            vec![self.long(
                &groups,
                "Shift, pedal".into(),
                |(c, b): &(Change, usize)| format!("{}, pedal {}", c.words(), shift_band(*b)),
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

/// A new folder in `dir` for one run's tables, named for now ("observed-2026-12-08_201500"; "-2" and on when that is
/// taken): made, never one that is there, so nothing written before is ever replaced.
fn fresh_folder(dir: &Path) -> Result<PathBuf, String> {
    let stamp = crate::drive::stamp();
    for k in 1..100 {
        let name = if k == 1 {
            format!("observed-{stamp}")
        } else {
            format!("observed-{stamp}-{k}")
        };
        let p = dir.join(name);
        match std::fs::create_dir(&p) {
            Ok(()) => return Ok(p),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("{}: {e}", p.display())),
        }
    }
    Err(format!(
        "{}: no free folder name for the tables",
        dir.display()
    ))
}

/// Whether tables may be written in `dir`: not inside a git repository's working tree (a relative `dir` judged from the
/// current folder). Asked before any recording is read, and again by `write_csv`.
pub fn csv_allowed(dir: &Path) -> Result<(), String> {
    match crate::backup::work_tree_of(dir) {
        Some(t) => Err(format!(
            "{}: inside a git repository ({}): tables from a vehicle's drives stay out of repositories",
            dir.display(),
            t.display()
        )),
        None => Ok(()),
    }
}

/// Writes the tables as CSV files into a fresh folder in `dir` (`dir` made if missing; the folder named for now, never
/// one that is there, so nothing is overwritten): a file a map (`ID.csv`: a row a cell with readings, each side's), the
/// shifts one by one (`shifts.csv`) and grouped (`shift-points.csv`), and the limits seen (`limits.csv`). Refused inside
/// a git repository's working tree: tables worked out from a real vehicle's drives stay out of repositories, as the
/// drives do. The folder, and the files written.
pub fn write_csv(o: &Observed, dir: &Path) -> Result<(PathBuf, Vec<PathBuf>), String> {
    csv_allowed(dir)?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let folder = fresh_folder(dir)?;
    let mut written = vec![];
    let mut put = |name: &str, text: String| -> Result<(), String> {
        use std::io::Write as _;
        let p = folder.join(name);
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&p)
            .and_then(|mut f| f.write_all(text.as_bytes()))
            .map_err(|e| format!("{}: {e}", p.display()))?;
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
        let mut g = String::from(
            "side,change,pedal_above_rest_from,pedal_above_rest_to,median_mph,count,thin\n",
        );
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
    Ok((folder, written))
}

#[cfg(test)]
mod tests;
