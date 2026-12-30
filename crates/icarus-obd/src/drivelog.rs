//! Reading a recorded drive: the CSV `icarus obd live --csv` writes (a time column, then one column per value, named as
//! `"Short-term fuel trim, bank 1 [%]"`). Summarized the way a person reads fuel trims: by driving condition (idle, light,
//! moderate, hard), each bank's total trim (short + long term), the gap between the banks, the rear oxygen sensors, and the
//! sudden timing drops under load sorted into the rev limiter or a shift (RPM falls right after) and the rest. Readings in
//! fuel cut (coasting: moving, short-term trims at 0, the rear oxygen sensors near 0 V, the pedal at rest) are counted apart
//! and left out of the trims: there the trims say nothing and the rear sensors read lean, and on some engines commanded
//! lambda reads well below 1 (0.48 on a Tacoma, ICA-86), which is not running rich. Offline: only the file is read.

pub mod compare;
pub mod events;
pub mod experiment;
pub mod limits;
pub mod mlg;
pub mod observed;
pub mod onmap;
pub mod preview;
pub mod runs;
pub mod speedo;
pub mod trip;
pub mod wot;

use icarus_core::table::Breakpoints;
use onmap::{On, Outside, Pick};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The columns a summary uses, found by their names.
#[derive(Debug, Default, Clone, Copy)]
struct Cols {
    rpm: Option<usize>,
    speed: Option<usize>,
    coolant: Option<usize>,
    stft1: Option<usize>,
    ltft1: Option<usize>,
    stft2: Option<usize>,
    ltft2: Option<usize>,
    timing: Option<usize>,
    maf: Option<usize>,
    throttle: Option<usize>,
    o2_1: Option<usize>,
    o2_2: Option<usize>,
    volts: Option<usize>,
    pedal: Option<usize>,
}

/// The GPS speed column as a recording names it.
const GPS_SPEED_HEADER: &str = "GPS speed [km/h]";

fn find(header: &[String], want: &[&str]) -> Option<usize> {
    header.iter().position(|h| {
        let h = h.to_lowercase();
        want.iter().all(|w| h.contains(w))
    })
}

fn cols(header: &[String]) -> Cols {
    Cols {
        rpm: find(header, &["engine speed"]),
        speed: find(header, &["vehicle speed"]),
        coolant: find(header, &["coolant"]),
        stft1: find(header, &["short-term fuel trim", "bank 1"]),
        ltft1: find(header, &["long-term fuel trim", "bank 1"]),
        stft2: find(header, &["short-term fuel trim", "bank 2"]),
        ltft2: find(header, &["long-term fuel trim", "bank 2"]),
        timing: find(header, &["timing advance"]),
        maf: find(header, &["mass air flow"]),
        throttle: find(header, &["throttle position"]),
        o2_1: find(header, &["o2 sensor", "bank 1 sensor 2"]),
        o2_2: find(header, &["o2 sensor", "bank 2 sensor 2"]),
        volts: find(header, &["module voltage"]),
        pedal: find(header, &["accelerator pedal"]),
    }
}

/// A CSV line split on commas outside double quotes.
fn split(line: &str) -> Vec<String> {
    let mut out = vec![];
    let (mut cur, mut quoted) = (String::new(), false);
    for c in line.chars() {
        match c {
            '"' => quoted = !quoted,
            ',' if !quoted => out.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    out.push(cur);
    out
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Band {
    pub name: &'static str,
    pub readings: usize,
    /// Mean total trim (short + long term), percent.
    pub bank1: Option<f64>,
    pub bank2: Option<f64>,
    /// Mean rear oxygen sensor voltage.
    pub o2_1: Option<f64>,
    pub o2_2: Option<f64>,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Summary {
    pub readings: usize,
    pub seconds: f64,
    pub top_kmh: Option<f64>,
    pub coolant_c: Option<(f64, f64)>,
    pub volts: Option<(f64, f64)>,
    pub bands: Vec<Band>,
    /// Sudden timing drops (4 degrees or more between readings) at 40 % throttle or more: at the rev limiter or a shift (RPM
    /// falls by 1000 or more right after), and the rest.
    pub limiter_or_shift: usize,
    pub other_drops: usize,
    /// Long-term trims at the start and at the end (bank 1, bank 2).
    pub ltft_start: (Option<f64>, Option<f64>),
    pub ltft_end: (Option<f64>, Option<f64>),
    /// Readings in fuel cut while coasting, left out of the bands.
    pub fuel_cut: usize,
    /// Readings while the engine warms up (coolant under `WARM_C`), left out of the bands.
    pub warming: usize,
    /// The recording has fuel trim columns: without them the trims are not summarized, and the rest still is.
    pub trims: bool,
    /// The trip figures (ICA-181): distance, fuel, idling, stops, speeds; None without the vehicle's speed.
    pub trip: Option<trip::Trip>,
    /// Acceleration and braking times (ICA-121): 0-60, the rolling runs, 60-0, the 1/8 and 1/4 mile; None without a
    /// speed.
    pub runs: Option<runs::Runs>,
}

/// Below this coolant temperature (°C; 158 °F) the engine is still warming up: it runs richer on purpose and its trims have
/// not settled, so those readings say little about the fuelling.
pub const WARM_C: f64 = 70.0;

fn mean(v: &[f64]) -> Option<f64> {
    (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64)
}

/// A recording as columns over time, for charts: the times (seconds), and each column's name and values (None where the
/// vehicle gave none).
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Series {
    pub t: Vec<f64>,
    pub names: Vec<String>,
    pub cols: Vec<Vec<Option<f64>>>,
    /// The columns, by name, whose value was not known to be right on the vehicle (the file's `# unverified:` line).
    pub unverified: Vec<String>,
}

/// What follows the name of a value not known to be right on the vehicle.
pub const UNVERIFIED: &str = " (unverified)";

impl Series {
    /// `UNVERIFIED` for a column the recording marks so, else nothing: said wherever the column is named (ICA-277).
    pub fn mark(&self, col: usize) -> &'static str {
        if self.unverified.contains(&self.names[col]) {
            UNVERIFIED
        } else {
            ""
        }
    }

    /// The column whose name holds every one of `words` (lowercase), e.g. ["short-term", "bank 1"].
    pub fn find(&self, words: &[&str]) -> Option<usize> {
        find(&self.names, words)
    }
}

/// A value averaged over engine speed and load, the way a tuner's table is laid out: columns of RPM (`RPM_STEP` wide),
/// rows of load (`LOAD_STEP` %), each cell the mean of `value` over the readings that fell in it, and how many.
#[derive(Clone, Debug, PartialEq)]
pub struct Grid {
    /// The lower edges of the columns (rpm) and rows (load %).
    pub rpm: Vec<f64>,
    pub load: Vec<f64>,
    /// cells[row][col]: (mean, readings).
    pub cells: Vec<Vec<Option<(f64, usize)>>>,
    pub min: f64,
    pub max: f64,
}

pub const RPM_STEP: f64 = 500.0;
pub const LOAD_STEP: f64 = 10.0;

/// How one side of a table is cut: bands between edges. A band holds its lower edge and not its upper, so a reading on
/// an edge (engine load comes in steps of 0.4 %, and 60.0 % is one of them) is counted once.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cut<'a>(pub &'a [f64]);

impl Cut<'_> {
    /// The band `v` falls in, from 0; None outside the edges, or not a number.
    pub fn band(&self, v: f64) -> Option<usize> {
        if !v.is_finite() {
            return None;
        }
        self.0.windows(2).position(|w| v >= w[0] && v < w[1])
    }
}

/// What fell in one cell of a table: how many rows, and for each value its sum and how many of those rows had it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cell {
    pub rows: usize,
    sums: Vec<(f64, usize)>,
}

impl Cell {
    /// The mean of value `k` over the rows that had it.
    pub fn mean(&self, k: usize) -> Option<f64> {
        self.sums
            .get(k)
            .filter(|s| s.1 > 0)
            .map(|s| s.0 / s.1 as f64)
    }

    /// How many rows had value `k`.
    pub fn count(&self, k: usize) -> usize {
        self.sums.get(k).map_or(0, |s| s.1)
    }

    /// The mean of value `k`, only where `min_hits` rows or more had it: a cell a drive barely touched says little.
    pub fn mean_of(&self, k: usize, min_hits: usize) -> Option<f64> {
        self.mean(k).filter(|_| self.count(k) >= min_hits)
    }

    /// An empty cell for this many values.
    fn of(values: usize) -> Cell {
        Cell {
            rows: 0,
            sums: vec![(0.0, 0); values],
        }
    }

    /// Counts row `i` in the cell: one more row, and each of `values` the row has added to its sum.
    fn take(&mut self, i: usize, values: &[Value]) {
        self.rows += 1;
        for (k, v) in values.iter().enumerate() {
            if let Some(x) = v(i).filter(|x| x.is_finite()) {
                self.sums[k].0 += x;
                self.sums[k].1 += 1;
            }
        }
    }

    /// Adds another cell's rows and sums to this one (the same cell of several recordings, pooled).
    pub fn add(&mut self, other: &Cell) {
        self.rows += other.rows;
        if self.sums.len() < other.sums.len() {
            self.sums.resize(other.sums.len(), (0.0, 0));
        }
        for (a, b) in self.sums.iter_mut().zip(&other.sums) {
            a.0 += b.0;
            a.1 += b.1;
        }
    }
}

/// One value of a row, worked out from the row's columns (a column itself, or short + long-term trim).
pub type Value<'a> = &'a dyn Fn(usize) -> Option<f64>;

/// The rows of `s` that `keep` lets through, sorted into cells by `axes` (a column each and how it is cut; a row that lacks
/// one, or falls outside its edges, is left out), and each of `values` summed per cell. A row lacking a value still counts
/// in its cell's rows, and is left out of that value's mean only. The cells are keyed by their band on each axis.
pub fn cells(
    s: &Series,
    axes: &[(usize, Cut)],
    keep: impl Fn(usize) -> bool,
    values: &[Value],
) -> BTreeMap<Vec<usize>, Cell> {
    let mut acc: BTreeMap<Vec<usize>, Cell> = BTreeMap::new();
    for i in 0..s.t.len() {
        if !keep(i) {
            continue;
        }
        let Some(key) = cell_of(s, axes, i) else {
            continue;
        };
        acc.entry(key)
            .or_insert_with(|| Cell::of(values.len()))
            .take(i, values);
    }
    acc
}

/// The cell row `i` of `s` falls in on `axes` (its band on each): None when the row lacks one of their columns or falls
/// outside its edges.
fn cell_of(s: &Series, axes: &[(usize, Cut)], i: usize) -> Option<Vec<usize>> {
    axes.iter()
        .map(|(c, cut)| cut.band(s.cols.get(*c)?.get(i).copied().flatten()?))
        .collect()
}

/// Each reading of `value` itself, sorted into the cells `cells` would put its row in (the rows `keep` lets through, on
/// `axes`), for what a sum cannot give (a median, ICA-264). A row without a finite reading of `value` is in no cell here.
pub fn samples(
    s: &Series,
    axes: &[(usize, Cut)],
    keep: impl Fn(usize) -> bool,
    value: Value,
) -> BTreeMap<Vec<usize>, Vec<f64>> {
    let mut acc: BTreeMap<Vec<usize>, Vec<f64>> = BTreeMap::new();
    for i in 0..s.t.len() {
        if !keep(i) {
            continue;
        }
        let Some(v) = value(i).filter(|v| v.is_finite()) else {
            continue;
        };
        if let Some(key) = cell_of(s, axes, i) {
            acc.entry(key).or_default().push(v);
        }
    }
    acc
}

/// The most bands the table over engine speed and load has on a side (to 32,000 rpm and 640 % load). A reading past
/// them (a line of a recording that did not survive whole) is left out and the table shows the rest: one absurd number
/// never makes a table too large to draw.
pub const GRID_BANDS: usize = 64;

/// Breakpoints every `step` from 0 until one is past `top`, `GRID_BANDS` bands at most.
fn steps(top: f64, step: f64) -> Option<Breakpoints> {
    let mut at = vec![0.0];
    while at.len() <= GRID_BANDS && at[at.len() - 1] <= top {
        at.push(at.len() as f64 * step);
    }
    Breakpoints::new(at).ok()
}

/// `value` (a column) over engine speed and engine load; None when the recording lacks either or has no reading of it.
/// One use of `onmap::bin`: each breakpoint the start of a band, as many bands as the readings counted reach
/// (`GRID_BANDS` at most), the table cut off after the last band a reading fell in.
pub fn grid(s: &Series, value: usize) -> Option<Grid> {
    let (r, l) = (s.find(&["engine speed"])?, s.find(&["engine load"])?);
    let col = s.cols.get(value)?;
    let v = |i: usize| col[i];
    let has = |c: usize, i: usize| s.cols[c][i].is_some_and(f64::is_finite);
    let keep = |i: usize| has(value, i) && has(r, i) && has(l, i);
    // how far the readings that will be counted reach: a number in a row that is left out sizes nothing
    let top = |c: usize| {
        (0..s.t.len())
            .filter(|i| keep(*i))
            .filter_map(|i| s.cols[c][i])
            .fold(0.0, f64::max)
    };
    let (rpm, load) = (steps(top(r), RPM_STEP)?, steps(top(l), LOAD_STEP)?);
    let band = |col, at| {
        Some(On {
            col,
            at,
            pick: Pick::From,
        })
    };
    let binned = onmap::bin(
        s,
        band(r, &rpm),
        band(l, &load),
        keep,
        &[&v],
        Outside::Apart,
    );
    // the last breakpoint ends the last band and starts none
    let bands = |row: &[Cell]| row[..row.len() - 1].iter().rposition(|c| c.rows > 0);
    let within = &binned.cells[..binned.cells.len() - 1];
    let rows = within.iter().rposition(|row| bands(row).is_some())? + 1;
    let cols = within.iter().filter_map(|row| bands(row)).max()? + 1;
    let (mut min, mut max) = (f64::MAX, f64::MIN);
    let cells = within[..rows]
        .iter()
        .map(|row| {
            row[..cols]
                .iter()
                .map(|cell| {
                    let m = cell.mean(0)?;
                    min = min.min(m);
                    max = max.max(m);
                    Some((m, cell.rows))
                })
                .collect()
        })
        .collect();
    Some(Grid {
        rpm: rpm.values()[..cols].to_vec(),
        load: load.values()[..rows].to_vec(),
        cells,
        min,
        max,
    })
}

/// A recording's `# stand-in:` line: what the adapter reached in place of a vehicle (`drive::Plan::stand_in`).
pub fn stand_in_line(what: crate::link::StandIn) -> String {
    format!(
        "# stand-in: {} (no vehicle: this is not a drive of any vehicle of mine)",
        what.words()
    )
}

/// Whether a recording, by the `#` lines at its top, was made with no vehicle behind the adapter: it says so itself
/// (`# stand-in:`), or it is an older recording of the simulated vehicle, known by what only the simulation has: its
/// module-data set (`# module data: set sim`) or its calibration IDs (`# calibration:` naming `ICARUS-SIM-`). Such a
/// recording is nobody's drive: whoever gathers a vehicle's recordings leaves it out. (A recording of the simulated
/// vehicle from before it wrote either line cannot be told from one made through a real ELM327 v1.5.)
pub fn made_on_stand_in<S: AsRef<str>>(hashes: &[S]) -> bool {
    hashes.iter().map(AsRef::as_ref).any(|l| {
        l.starts_with("# stand-in:")
            || l.strip_prefix("# module data: set ").is_some_and(|rest| {
                rest.split(|c: char| c == ';' || c == ',' || c.is_whitespace())
                    .next()
                    == Some(crate::moddata::SIM_SET)
            })
            || (l.starts_with("# calibration:") && l.contains("ICARUS-SIM-"))
    })
}

/// The `#` lines at the top of a recording's text.
pub fn hashes(text: &str) -> Vec<&str> {
    text.lines().take_while(|l| l.starts_with('#')).collect()
}

/// A drive's GPS track (recorded with GPS), as points in metres east and north of the track's south-west corner (an
/// equirectangular projection: fine over a drive's distances), each with the GPS speed there.
pub fn track(s: &Series) -> Option<Vec<(f64, f64, Option<f64>)>> {
    let (la, lo) = (s.find(&["gps latitude"])?, s.find(&["gps longitude"])?);
    let sp = s.find(&["gps speed"]);
    let pts: Vec<(f64, f64, Option<f64>)> = (0..s.t.len())
        .filter_map(|i| {
            let (a, o) = (s.cols[la][i]?, s.cols[lo][i]?);
            (a.abs() <= 90.0 && o.abs() <= 180.0).then(|| (a, o, sp.and_then(|c| s.cols[c][i])))
        })
        .collect();
    if pts.len() < 2 {
        return None;
    }
    let lat0 = pts.iter().map(|p| p.0).fold(f64::MAX, f64::min);
    let lon0 = pts.iter().map(|p| p.1).fold(f64::MAX, f64::min);
    let mid = pts.iter().map(|p| p.0).sum::<f64>() / pts.len() as f64;
    let m_per_deg = 111_320.0;
    Some(
        pts.into_iter()
            .map(|(a, o, v)| {
                (
                    (o - lon0) * m_per_deg * mid.to_radians().cos(),
                    (a - lat0) * m_per_deg,
                    v,
                )
            })
            .collect(),
    )
}

/// A drive being recorded (the recording lock is held, `reclock`: by `icarus record` from a recording's start to the
/// drive's end, by the window's Record drive, by `icarus obd live --csv`): the newest recording in the logs folder, else
/// the lock itself (a CSV written elsewhere). Nothing else should try for the vehicle meanwhile.
pub fn recording_now() -> Option<PathBuf> {
    if !crate::reclock::held() {
        return None;
    }
    list(&folders())
        .into_iter()
        .next()
        .or_else(crate::reclock::path)
}

/// A recording's first line: the adapter it was made through, as the adapter names itself (`ATI`, and an STN chip's
/// `STI`, which carries its firmware version), so a firmware update shows in the logs. Readers skip `#` lines.
pub fn adapter_line(adapter: &str) -> String {
    format!("# adapter: {}", adapter.replace(['\r', '\n'], " "))
}

/// The `# unverified:` line (ICA-277): the columns, by name, whose module value was not known to be right on the vehicle as
/// the recording was made (its set marks it unverified, and I had not marked it checked). None when there are none.
pub fn unverified_line(names: &[String]) -> Option<String> {
    (!names.is_empty()).then(|| format!("{UNVERIFIED_HEAD}{}", quoted(names)))
}

pub(crate) const UNVERIFIED_HEAD: &str = "# unverified: ";

/// The columns a recording's `# unverified:` line names; none in a recording from before it was written.
pub fn unverified_in(text: &str) -> Vec<String> {
    hashes(text)
        .iter()
        .find_map(|l| l.strip_prefix(UNVERIFIED_HEAD))
        .map(split)
        .unwrap_or_default()
}

/// The adapter a recording names in its first lines, when it does.
pub fn adapter_of(text: &str) -> Option<String> {
    text.lines()
        .take_while(|l| l.starts_with('#'))
        .find_map(|l| l.strip_prefix("# adapter: ").map(|a| a.trim().to_string()))
}

/// The lines of a recording after its `#` lines.
fn data_lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines().skip_while(|l| l.starts_with('#'))
}

pub fn series(text: &str) -> Result<Series, String> {
    series_keeping(text, &|_| false).map(|(s, _)| s)
}

/// The cells of some columns as written, row by row (None where empty), each with its column's index in the `Series`.
pub type Written = Vec<(usize, Vec<Option<String>>)>;

/// `series`, also keeping the cells as written of the columns `keep` lets through by name: a state written as words
/// ("on", "off"), which has no number (ICA-264). The rows are the ones `series` reads, so both are read in one pass.
pub fn series_keeping(
    text: &str,
    keep: &dyn Fn(&str) -> bool,
) -> Result<(Series, Written), String> {
    let mut lines = data_lines(text);
    let header = split(lines.next().ok_or("the file is empty")?);
    let names: Vec<String> = header
        .iter()
        .skip(1)
        .map(|h| h.trim().to_string())
        .collect();
    let mut s = Series {
        names: names.clone(),
        cols: vec![vec![]; names.len()],
        unverified: unverified_in(text),
        ..Default::default()
    };
    let mut written: Written = (0..names.len())
        .filter(|i| keep(&names[*i]))
        .map(|i| (i, vec![]))
        .collect();
    // a module's raw answers (`"700 22 1F01 answer [hex]"`, drive.rs) are bytes, never a number, even when they look like one
    let hex: Vec<bool> = names.iter().map(|n| n.ends_with("[hex]")).collect();
    for l in lines {
        let f = split(l);
        let Some(t) = f.first().and_then(|x| x.trim().parse::<f64>().ok()) else {
            continue;
        };
        s.t.push(t);
        for (i, c) in s.cols.iter_mut().enumerate() {
            c.push(
                f.get(i + 1)
                    .filter(|_| !hex[i])
                    .and_then(|x| x.trim().parse::<f64>().ok()),
            );
        }
        for (i, w) in written.iter_mut() {
            w.push(
                f.get(*i + 1)
                    .map(|x| x.trim())
                    .filter(|x| !x.is_empty())
                    .map(str::to_string),
            );
        }
    }
    if s.t.is_empty() {
        return Err("no readings in this log".into());
    }
    // a negative GPS speed is a phone's "speed not known" (ICA-250), never a reading: older recordings hold it as -3.6
    for (i, n) in s.names.iter().enumerate() {
        if n.eq_ignore_ascii_case(GPS_SPEED_HEADER) {
            for v in s.cols[i].iter_mut() {
                if v.is_some_and(|x| x < 0.0) {
                    *v = None;
                }
            }
        }
    }
    Ok((s, written))
}

/// A CSV header for these column names, as `icarus obd live --csv` writes it.
pub fn csv_header(names: &[String]) -> String {
    format!("time_s,{}", quoted(names))
}

/// Column names as a header has them: each in quotes, commas between (`split` reads them back).
fn quoted(names: &[String]) -> String {
    names
        .iter()
        .map(|n| format!("\"{n}\""))
        .collect::<Vec<_>>()
        .join(",")
}

/// A CSV row: the time, then each value (empty where there is none).
pub fn csv_row(t: f64, values: &[Option<f64>]) -> String {
    let v: Vec<String> = values
        .iter()
        .map(|x| x.map(|x| format!("{x:.2}")).unwrap_or_default())
        .collect();
    format!("{t:.2},{}", v.join(","))
}

/// Fuel cut while coasting, for one reading (`get` gives a column's value in it): moving, the short-term trims at 0 (no
/// correction while no fuel goes in), the rear oxygen sensors near 0 V (only air passes), and the pedal at rest
/// (`pedal_rest`, its lowest reading in the log, which is not 0 on every vehicle). A log without a rear sensor or a
/// short-term trim marks none.
fn coasting_cut(c: &Cols, pedal_rest: f64, get: impl Fn(Option<usize>) -> Option<f64>) -> bool {
    let near0 = |i: Option<usize>| get(i).map(|x| x.abs() < 0.05);
    let lean = |i: Option<usize>| get(i).map(|x| x < 0.15);
    get(c.speed).is_some_and(|k| k >= 1.6)
        && near0(c.stft1) == Some(true)
        && near0(c.stft2) != Some(false)
        && lean(c.o2_1) == Some(true)
        && lean(c.o2_2) != Some(false)
        && get(c.pedal).is_none_or(|p| p <= pedal_rest + 3.0)
}

/// The engine still warming up in one reading: coolant under `WARM_C`.
fn still_warming(c: &Cols, get: impl Fn(Option<usize>) -> Option<f64>) -> bool {
    get(c.coolant).is_some_and(|t| t < WARM_C)
}

/// The engine running: over this engine speed (rpm). At or under it (the key on, cranking, a stall) the trims are not
/// fuelling at work.
pub const RUNNING_RPM: f64 = 400.0;

/// The readings of a recording the summary leaves out of its trims, row by row, for anything else that averages trims
/// (a value binned on a map's axes, `onmap`): the engine warming up, fuel cut while coasting, and the engine not
/// running. The summary's own rules, called from both. A row can be in more than one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LeftOut {
    pub warming: Vec<bool>,
    pub fuel_cut: Vec<bool>,
    /// Engine speed read, and at `RUNNING_RPM` or under.
    pub stopped: Vec<bool>,
    /// Engine speed read, and over `RUNNING_RPM`. A row without an engine speed reading is neither stopped nor running.
    pub running: Vec<bool>,
}

impl LeftOut {
    pub fn of(s: &Series) -> LeftOut {
        let c = cols(&s.names);
        let at = |i: usize, col: Option<usize>| s.cols.get(col?)?.get(i).copied().flatten();
        let rows = 0..s.t.len();
        // the pedal's rest reading over every row, as the summary takes it (both read the rows that have a time)
        let pedal_rest = rows
            .clone()
            .filter_map(|i| at(i, c.pedal))
            .fold(f64::MAX, f64::min);
        let each = |rule: &dyn Fn(usize) -> bool| rows.clone().map(rule).collect::<Vec<bool>>();
        LeftOut {
            warming: each(&|i| still_warming(&c, |col| at(i, col))),
            fuel_cut: each(&|i| coasting_cut(&c, pedal_rest, |col| at(i, col))),
            stopped: each(&|i| at(i, c.rpm).is_some_and(|r| r <= RUNNING_RPM)),
            running: each(&|i| at(i, c.rpm).is_some_and(|r| r > RUNNING_RPM)),
        }
    }

    /// Whether row `i` is none of the three: warming up, in fuel cut, the engine not running.
    pub fn keeps(&self, i: usize) -> bool {
        !self.warming[i] && !self.fuel_cut[i] && !self.stopped[i]
    }

    /// How many rows are warming up with the engine running: the summary's `warming`.
    pub fn warming_running(&self) -> usize {
        (0..self.warming.len())
            .filter(|i| self.warming[*i] && self.running[*i])
            .count()
    }
}

/// The summary with the speed as read and no fuel correction (`summarize_with` for a recording's own vehicle's).
pub fn summarize(text: &str) -> Result<Summary, String> {
    summarize_with(text, &trip::Basis::as_read("no vehicle given"))
}

/// The summary, its trip figures corrected by `basis` (`trip::basis_for`: the recording's vehicle's tires and fill-ups).
pub fn summarize_with(text: &str, basis: &trip::Basis) -> Result<Summary, String> {
    let mut lines = data_lines(text);
    let header = split(lines.next().ok_or("the file is empty")?);
    let c = cols(&header);
    let trims = c.stft1.is_some() || c.ltft1.is_some();
    // a recording of GPS alone still has its acceleration and braking times (ICA-121)
    let gps = find(&header, &["gps speed"]).is_some();
    if !trims && c.speed.is_none() && !gps {
        return Err("no fuel trim, vehicle speed or GPS speed columns in this log".into());
    }
    let mut rows: Vec<Vec<Option<f64>>> = lines
        .map(|l| {
            split(l)
                .iter()
                .map(|x| x.trim().parse::<f64>().ok())
                .collect()
        })
        .filter(|r: &Vec<_>| !r.is_empty())
        .collect();
    // a negative GPS speed is "not known", as in `series` (ICA-250)
    if let Some(i) = header
        .iter()
        .position(|h| h.eq_ignore_ascii_case(GPS_SPEED_HEADER))
    {
        for r in rows.iter_mut() {
            if r.get(i).copied().flatten().is_some_and(|x| x < 0.0) {
                r[i] = None;
            }
        }
    }
    let get = |r: &Vec<Option<f64>>, i: Option<usize>| i.and_then(|i| r.get(i).copied().flatten());
    let mut s = Summary {
        readings: rows.len(),
        trims,
        ..Default::default()
    };
    if let (Some(a), Some(b)) = (
        rows.first().and_then(|r| r[0]),
        rows.last().and_then(|r| r[0]),
    ) {
        s.seconds = b - a;
    }
    let range = |i: Option<usize>| {
        let v: Vec<f64> = rows
            .iter()
            .filter_map(|r| get(r, i))
            .filter(|x| *x > 0.0)
            .collect();
        (!v.is_empty()).then(|| {
            (
                v.iter().cloned().fold(f64::MAX, f64::min),
                v.iter().cloned().fold(f64::MIN, f64::max),
            )
        })
    };
    s.coolant_c = range(c.coolant);
    s.volts = range(c.volts);
    s.top_kmh = range(c.speed).map(|r| r.1);
    let total =
        |r: &Vec<Option<f64>>, st: Option<usize>, lt: Option<usize>| match (get(r, st), get(r, lt))
        {
            (None, None) => None,
            (a, b) => Some(a.unwrap_or(0.0) + b.unwrap_or(0.0)),
        };
    // the pedal's rest reading: over the rows that have a time, the rows a recording read as columns has (`LeftOut`)
    let pedal_rest = rows
        .iter()
        .filter(|r| r[0].is_some())
        .filter_map(|r| get(r, c.pedal))
        .fold(f64::MAX, f64::min);
    let fuel_cut = |r: &Vec<Option<f64>>| coasting_cut(&c, pedal_rest, |i| get(r, i));
    s.fuel_cut = rows.iter().filter(|r| fuel_cut(r)).count();
    let warming = |r: &Vec<Option<f64>>| still_warming(&c, |i| get(r, i));
    s.warming = rows
        .iter()
        .filter(|r| warming(r) && get(r, c.rpm).is_some_and(|x| x > RUNNING_RPM))
        .count();
    type Cond = fn(f64, f64, f64, f64) -> bool;
    let conds: [(&'static str, Cond); 4] = [
        ("idle", |rpm, kmh, _maf, _thr| {
            kmh < 1.6 && rpm > RUNNING_RPM
        }),
        ("cruise / light", |_r, kmh, maf, thr| {
            kmh >= 1.6 && maf < 15.0 && thr < 50.0
        }),
        ("moderate", |_r, _k, maf, thr| maf >= 15.0 && thr < 50.0),
        ("hard", |_r, _k, _m, thr| thr >= 50.0),
    ];
    for (name, cond) in conds.into_iter().filter(|_| trims) {
        let pick: Vec<&Vec<Option<f64>>> = rows
            .iter()
            .filter(|r| {
                let v = |i| get(r, i).unwrap_or(0.0);
                !fuel_cut(r) && !warming(r) && cond(v(c.rpm), v(c.speed), v(c.maf), v(c.throttle))
            })
            .collect();
        if pick.is_empty() {
            continue;
        }
        let b1: Vec<f64> = pick
            .iter()
            .filter_map(|r| total(r, c.stft1, c.ltft1))
            .collect();
        let b2: Vec<f64> = pick
            .iter()
            .filter_map(|r| total(r, c.stft2, c.ltft2))
            .collect();
        let o1: Vec<f64> = pick.iter().filter_map(|r| get(r, c.o2_1)).collect();
        let o2: Vec<f64> = pick.iter().filter_map(|r| get(r, c.o2_2)).collect();
        s.bands.push(Band {
            name,
            readings: pick.len(),
            bank1: mean(&b1),
            bank2: mean(&b2),
            o2_1: mean(&o1),
            o2_2: mean(&o2),
        });
    }
    for i in 1..rows.len() {
        let (a, b) = (&rows[i - 1], &rows[i]);
        let (Some(t0), Some(t1)) = (get(a, c.timing), get(b, c.timing)) else {
            continue;
        };
        if get(b, c.throttle).unwrap_or(0.0) < 40.0 || t0 - t1 < 4.0 {
            continue;
        }
        let fell = rows
            .get(i + 1)
            .and_then(|n| Some(get(b, c.rpm)? - get(n, c.rpm)?))
            .unwrap_or(0.0)
            >= 1000.0;
        if fell {
            s.limiter_or_shift += 1;
        } else {
            s.other_drops += 1;
        }
    }
    let first = rows.iter().find(|r| get(r, c.ltft1).is_some());
    let last = rows.iter().rev().find(|r| get(r, c.ltft1).is_some());
    if let (Some(f), Some(l)) = (first, last) {
        s.ltft_start = (get(f, c.ltft1), get(f, c.ltft2));
        s.ltft_end = (get(l, c.ltft1), get(l, c.ltft2));
    }
    if let Ok(series) = series(text) {
        s.trip = trip::of_series(&series, basis);
        s.runs = runs::find(&series, basis);
    }
    Ok(s)
}

fn pct(v: Option<f64>) -> String {
    v.map(|x| format!("{x:+.1} %"))
        .unwrap_or_else(|| "-".into())
}

fn volts(v: Option<f64>) -> String {
    v.map(|x| format!("{x:.2} V")).unwrap_or_else(|| "-".into())
}

/// How long a recording ran, in words: seconds under a minute and a half ("25 seconds", not "0 minutes"), else minutes.
pub fn how_long(seconds: f64) -> String {
    if seconds < 90.0 {
        let s = seconds.max(0.0).round();
        format!("{s:.0} second{}", if s == 1.0 { "" } else { "s" })
    } else {
        format!("{:.0} minutes", seconds / 60.0)
    }
}

/// The summary in words and a table (Markdown), speeds in km/h and mph, temperatures in °C and °F.
pub fn words(name: &str, s: &Summary) -> String {
    let mut o = format!(
        "# Drive log {name}\n\n{} readings over {}",
        s.readings,
        how_long(s.seconds)
    );
    if let Some(k) = s.top_kmh {
        o.push_str(&format!(
            ", top speed {k:.0} km/h ({:.0} mph)",
            k * 0.621371
        ));
    }
    o.push_str(".\n");
    if let Some((lo, hi)) = s.coolant_c {
        o.push_str(&format!(
            "Coolant {lo:.0} to {hi:.0} °C ({:.0} to {:.0} °F). ",
            lo * 1.8 + 32.0,
            hi * 1.8 + 32.0
        ));
    }
    if let Some((lo, hi)) = s.volts {
        o.push_str(&format!("Voltage {lo:.2} to {hi:.2} V."));
    }
    if !s.trims {
        o.push_str("\n\nNo fuel trim columns in this recording: its trims are not summarized.\n");
    } else {
        o.push_str(&trims_words(s));
    }
    o.push_str(&format!(
        "\nTiming drops of 4 degrees or more under load: {} at the rev limiter or a shift (RPM fell right after), {} others (mostly timing easing as the load rises, the engine's normal map; knock shows as a sudden cut at steady load, and a maker's own knock reading tells for sure).\n",
        s.limiter_or_shift,
        s.other_drops
    ));
    if let Some(t) = &s.trip {
        o.push_str("\n## Trip (estimates)\n\n");
        for l in trip::lines(t) {
            o.push_str(&format!("- {l}\n"));
        }
    }
    if let Some(r) = &s.runs {
        o.push_str("\n## Acceleration and braking times\n\n");
        for l in runs::lines(r) {
            o.push_str(&format!("- {l}\n"));
        }
    }
    o
}

/// The fuel trims part of the summary in words: the table by driving condition, what was left out, the long-term trims.
fn trims_words(s: &Summary) -> String {
    let mut o = String::from("\n\n## Fuel trims by driving condition (short + long term)\n\n| Condition | Readings | Bank 1 | Bank 2 | Bank 1 - bank 2 | Rear O2 bank 1 | Rear O2 bank 2 |\n|---|---:|---:|---:|---:|---:|---:|\n");
    for b in &s.bands {
        let gap = b.bank1.zip(b.bank2).map(|(a, c)| a - c);
        o.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} |\n",
            b.name,
            b.readings,
            pct(b.bank1),
            pct(b.bank2),
            pct(gap),
            volts(b.o2_1),
            volts(b.o2_2)
        ));
    }
    if s.warming > 0 {
        o.push_str(&format!(
            "\nWarming up (coolant under {WARM_C:.0} °C, {:.0} °F): {} readings, left out of the trims above (the engine runs richer on purpose until it is warm).\n",
            WARM_C * 1.8 + 32.0,
            s.warming
        ));
    }
    if s.fuel_cut > 0 {
        o.push_str(&format!(
            "\nFuel cut while coasting: {} readings (short-term trims at 0, rear oxygen sensors near 0 V, the pedal at rest), left out of the trims above. Commanded lambda can read well below 1 there; that is not running rich.\n",
            s.fuel_cut
        ));
    }
    o.push_str(&format!(
        "\nLong-term trims from start to end: bank 1 {} to {}, bank 2 {} to {}.\n",
        pct(s.ltft_start.0),
        pct(s.ltft_end.0),
        pct(s.ltft_start.1),
        pct(s.ltft_end.1),
    ));
    o
}

/// Where recordings are kept: ~/Documents/Icarus/logs and each vehicle's Logs folder.
pub fn folders() -> Vec<PathBuf> {
    let home = crate::env("HOME").map(PathBuf::from).unwrap_or_default();
    let docs = home.join("Documents/Icarus");
    let mut v = vec![docs.join("logs")];
    if let Ok(rd) = std::fs::read_dir(docs.join("Vehicles")) {
        v.extend(rd.flatten().map(|e| e.path().join("Logs")));
    }
    v
}

/// Every CSV recording in `dirs`, newest first.
pub fn list(dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut v: Vec<(std::time::SystemTime, PathBuf)> = dirs
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flat_map(|rd| rd.flatten())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "csv"))
        .filter_map(|p| Some((std::fs::metadata(&p).ok()?.modified().ok()?, p)))
        .collect();
    v.sort_by_key(|b| std::cmp::Reverse(b.0));
    v.into_iter().map(|(_, p)| p).collect()
}

/// The recordings a scan of the logs folders reads, and what the scan says: with `vehicle` (a vehicle's folder), that
/// vehicle's (`maintenance::recordings_for`: its own Logs and the shared folder, another vehicle's left out by its
/// `# vehicle:` line, one copy of each drive); without, every recording in the logs folders that a vehicle made
/// (`made_on_stand_in` ones left out), one copy of each drive. `logs compare --by-fuel`, experiments and observed maps
/// (ICA-264) all scan this way.
pub fn scan(vehicle: Option<&Path>) -> (Vec<PathBuf>, Option<String>) {
    let dirs = folders();
    match vehicle {
        Some(dir) => {
            let shared = dirs.first().cloned().unwrap_or_default();
            let r = crate::maintenance::recordings_for(&crate::garage::library(), dir, &shared);
            (r.paths, r.note)
        }
        None => {
            // a drive of the simulated vehicle or of a replayed capture is nobody's: left out here too
            let real: Vec<PathBuf> = list(&dirs)
                .into_iter()
                .filter(|p| {
                    !std::fs::read_to_string(p).is_ok_and(|t| made_on_stand_in(&hashes(&t)))
                })
                .collect();
            (crate::maintenance::one_copy_each(&real), None)
        }
    }
}

/// A recording by its file name, only among `dirs` (no path from outside them).
pub fn by_name(dirs: &[PathBuf], name: &str) -> Option<PathBuf> {
    if name.contains('/') || name.contains("..") {
        return None;
    }
    list(dirs)
        .into_iter()
        .find(|p| p.file_name().is_some_and(|f| f == name))
}

/// A recording's column names (after its time column) from its header line (`maintenance::head_and_tail` reads it
/// without reading the drive).
pub fn columns(header: &str) -> Vec<String> {
    split(header)
        .into_iter()
        .skip(1)
        .map(|n| n.trim().to_string())
        .collect()
}

/// What a summary says under the fuel trims, from the recording as columns: what limited the vehicle (`limits`, ICA-115)
/// and, for a recording made with GPS, how far the speed the vehicle reports is off over the whole drive (`speedo`,
/// ICA-116).
pub fn notes(s: &Series) -> Vec<String> {
    let mut v = limits::lines(&limits::find(s));
    v.extend(speedo::lines(s));
    v.extend(baro_elevation_lines(s));
    v
}

/// The range of the elevation estimated from barometric pressure (ICA-243), in feet, when the recording has that
/// column (`gps::BARO_ELEVATION_COLUMN`); its own line, apart from any GPS elevation.
pub fn baro_elevation_lines(s: &Series) -> Vec<String> {
    let Some(c) = s.find(&["elevation from barometric"]) else {
        return Vec::new();
    };
    let vals: Vec<f64> = s.cols[c]
        .iter()
        .flatten()
        .copied()
        .filter(|v| v.is_finite())
        .collect();
    let Some(lo) = vals.iter().copied().reduce(f64::min) else {
        return Vec::new();
    };
    let hi = vals.iter().copied().fold(lo, f64::max);
    // `+ 0.0` turns a rounded -0 into 0
    let ft = |m: f64| (m * 3.280_84).round() + 0.0;
    vec![format!(
        "Elevation, estimated from the vehicle's barometric pressure (weather moves it a few hundred feet): {} to {} ft.",
        ft(lo),
        ft(hi)
    )]
}

pub fn summarize_file(path: &Path) -> Result<String, String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let name = path
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_default();
    let basis = trip::basis_for(Some(path), &text);
    // the changes of its state-like values (ICA-179): also for a recording of module values alone (`obd data --csv`),
    // which has no trims or speed to summarize
    let happened = events::lines(&events::find(&text), events::MOST_LISTED);
    let mut out = match summarize_with(&text, &basis) {
        Ok(s) => {
            let mut out = words(&name, &s);
            let more = series(&text).map(|s| notes(&s)).unwrap_or_default();
            if !more.is_empty() {
                out = format!("{out}\n{}\n", more.join("\n"));
            }
            out
        }
        Err(why) if !happened.is_empty() => {
            let s = series(&text)?;
            let seconds = s.t.last().zip(s.t.first()).map_or(0.0, |(b, a)| b - a);
            format!(
                "# Drive log {name}\n\n{} readings over {}.\nNo summary of trims or speeds: {why}.\n",
                s.t.len(),
                how_long(seconds)
            )
        }
        Err(why) => return Err(why),
    };
    if !happened.is_empty() {
        out = format!("{out}\n{}\n", happened.join("\n"));
    }
    if let Some(a) = adapter_of(&text) {
        out = format!("{out}\nRecorded through: {a}.");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_estimated_elevation_range_is_said_in_feet() {
        let log =
            "time_s,\"GPS elevation [m]\",\"Elevation from barometric pressure (estimated) [m]\"\n\
                   0,1000.0,1524.0\n1,1001.0,\n2,1002.0,1828.8\n";
        let s = series(log).unwrap();
        let l = baro_elevation_lines(&s);
        assert_eq!(l.len(), 1);
        assert!(l[0].contains("5000 to 6000 ft"), "{l:?}");
        assert!(
            baro_elevation_lines(&series("time_s,\"GPS elevation [m]\"\n0,5\n").unwrap())
                .is_empty()
        );
    }

    #[test]
    fn a_tiny_negative_height_is_not_minus_zero_feet() {
        let log = "time_s,\"Elevation from barometric pressure (estimated) [m]\"\n0,-0.1\n1,0.4\n";
        let l = baro_elevation_lines(&series(log).unwrap());
        assert!(l[0].contains("0 to 1 ft") && !l[0].contains("-0"), "{l:?}");
    }

    #[test]
    fn a_negative_gps_speed_is_no_reading_in_the_summary_too() {
        let log = "time_s,\"GPS latitude [°]\",\"GPS longitude [°]\",\"GPS speed [km/h]\"\n0,0,0,-3.60\n1,0,0,5.00\n";
        assert!(summarize_with(log, &trip::Basis::as_read("none")).is_ok());
    }

    #[test]
    fn a_negative_gps_speed_is_no_reading() {
        let s = series("time_s,\"GPS speed [km/h]\"\n0,-3.60\n1,5.00\n").unwrap();
        assert_eq!(s.cols[0], vec![None, Some(5.0)]);
    }

    use super::*;

    const HEAD: &str = "time_s,\"Engine speed [rpm]\",\"Vehicle speed [km/h]\",\"Coolant temperature [°C]\",\"Short-term fuel trim, bank 1 [%]\",\"Long-term fuel trim, bank 1 [%]\",\"Short-term fuel trim, bank 2 [%]\",\"Long-term fuel trim, bank 2 [%]\",\"Timing advance [° before TDC]\",\"Mass air flow [g/s]\",\"Throttle position [%]\",\"Engine load [%]\",\"O2 sensor bank 1 sensor 2 [V]\",\"O2 sensor bank 2 sensor 2 [V]\",\"Control module voltage [V]\"";

    /// A temperature at the same place is no rear oxygen sensor: its hundreds of degrees were shown as volts.
    #[test]
    fn only_an_oxygen_sensor_is_the_rear_oxygen_sensor() {
        let head =
            |names: &[&str]| -> Vec<String> { names.iter().map(|n| n.to_string()).collect() };
        let hot = head(&[
            "Catalyst temperature, bank 1 sensor 2 [°C]",
            "Exhaust gas temperature, bank 2 sensor 2 [°C]",
        ]);
        assert_eq!((cols(&hot).o2_1, cols(&hot).o2_2), (None, None));
        let both = head(&[
            "Catalyst temperature, bank 1 sensor 2 [°C]",
            "O2 sensor bank 1 sensor 2 [V]",
        ]);
        assert_eq!(cols(&both).o2_1, Some(1));
    }

    #[test]
    fn a_value_over_rpm_and_load_and_a_track() {
        let log = "time_s,\"Engine speed [rpm]\",\"Engine load [%]\",\"Timing advance [° before TDC]\",\"GPS latitude [°]\",\"GPS longitude [°]\",\"GPS speed [km/h]\"\n\
                   0,700,20,10,45.0000,-110.0000,0\n\
                   1,720,22,12,45.0000,-110.0000,0\n\
                   2,2600,55,30,45.0009,-110.0000,40\n\
                   3,2700,58,32,45.0009,-109.9987,50\n";
        let s = series(log).unwrap();
        let g = grid(&s, s.find(&["timing advance"]).unwrap()).unwrap();
        assert_eq!((g.rpm.len(), g.load.len()), (6, 6));
        assert_eq!(
            g.cells[2][1],
            Some((11.0, 2)),
            "idle: 700-720 rpm, 20-22 % load, timing 10 and 12"
        );
        assert_eq!(g.cells[5][5], Some((31.0, 2)));
        assert_eq!((g.min, g.max), (11.0, 31.0));
        assert!(
            grid(&series("time_s,\"x\"\n0,1\n").unwrap(), 0).is_none(),
            "no rpm or load: no grid"
        );
        let t = track(&s).unwrap();
        assert_eq!(t.len(), 4);
        assert_eq!((t[0].0, t[0].1), (0.0, 0.0), "the south-west corner");
        assert!(
            (t[2].1 - 100.2).abs() < 0.5,
            "0.0009° north is about 100 m: {}",
            t[2].1
        );
        assert!(
            (t[3].0 - 102.3).abs() < 1.0,
            "0.0013° east at 45° is about 102 m: {}",
            t[3].0
        );
        assert_eq!(t[3].2, Some(50.0));
        assert!(track(&series("time_s,\"x\"\n0,1\n").unwrap()).is_none());
    }

    /// ICA-120: the Logs page's table over engine speed and load, cell for cell, as it was before it became one use of
    /// the general binning (`onmap`). The numbers are made up: readings on a band's lower edge (500 rpm, 10 %; 1000 rpm,
    /// 20 %), just under the next (999 rpm, 19.6 %), at 0, a row without the value and a row without engine speed.
    #[test]
    fn the_table_over_rpm_and_load_is_cell_for_cell_what_it_was() {
        let log = "time_s,\"Engine speed [rpm]\",\"Engine load [%]\",\"Short-term fuel trim, bank 1 [%]\"\n\
                   0,500,10,2\n\
                   1,999,19.6,4\n\
                   2,1000,20,-6\n\
                   3,1499,29.6,-2\n\
                   4,1200,20,\n\
                   5,0,0,1\n\
                   6,3200,60,5\n\
                   7,,60,9\n\
                   8,3499,69.6,7\n\
                   9,2000,100,8\n\
                   10,-100,20,50\n\
                   11,1000,-0.4,50\n\
                   12,499.99999999999994,9.999999999999998,3\n\
                   13,500.00000000000006,10.000000000000002,6\n\
                   14,2999.9999999999995,59.99999999999999,-1\n\
                   15,3000,60,3\n\
                   16,-0,0,5\n";
        let s = series(log).unwrap();
        let g = grid(&s, s.find(&["short-term fuel trim"]).unwrap()).unwrap();
        // the old code's band was (v / step) cut to a whole number, and nothing under 0: the float neighbors of 500 rpm
        // and 10 % fall either side of the edge, -0 is 0, and the two rows with a negative reading are in no cell
        let mut cells = vec![vec![None; 7]; 11];
        cells[0][0] = Some((3.0, 3));
        cells[1][1] = Some((4.0, 3));
        cells[2][2] = Some((-4.0, 2));
        cells[5][5] = Some((-1.0, 1));
        cells[6][6] = Some((5.0, 3));
        cells[10][4] = Some((8.0, 1));
        assert_eq!(
            g,
            Grid {
                rpm: vec![0.0, 500.0, 1000.0, 1500.0, 2000.0, 2500.0, 3000.0],
                load: vec![0.0, 10.0, 20.0, 30.0, 40.0, 50.0, 60.0, 70.0, 80.0, 90.0, 100.0],
                cells,
                min: -4.0,
                max: 8.0,
            }
        );
        // an absurd number in one row (a line that did not survive whole): that row is left out, the table is the
        // same, and it is never sized by the number; in a row that is left out anyway it sizes nothing either
        for absurd in ["1e15", "1e300", "inf"] {
            let with =
                format!("{log}17,{absurd},20,9\n18,1000,{absurd},9\n19,{absurd},{absurd},\n");
            let s = series(&with).unwrap();
            let again = grid(&s, s.find(&["short-term fuel trim"]).unwrap()).unwrap();
            assert_eq!(again, g, "{absurd}");
        }
        // readings up to the last band and past it: 64 bands a side at most
        let far =
            "time_s,\"Engine speed [rpm]\",\"Engine load [%]\",\"Timing advance [° before TDC]\"\n\
                   0,31999,639,10\n1,32000,640,20\n2,1e15,50,30\n3,700,1e300,40\n";
        let g = grid(&series(far).unwrap(), 2).unwrap();
        assert_eq!((g.rpm.len(), g.load.len()), (GRID_BANDS, GRID_BANDS));
        assert_eq!(g.cells[63][63], Some((10.0, 1)));
        assert_eq!(g.cells.iter().flatten().flatten().count(), 1);
        assert_eq!((g.rpm[63], g.load[63]), (31500.0, 630.0));
        let only = "time_s,\"Engine speed [rpm]\",\"Engine load [%]\",\"Timing advance [° before TDC]\"\n0,1e300,20,10\n";
        assert!(grid(&series(only).unwrap(), 2).is_none());
        // a value the recording never read: no table, as before
        let none = "time_s,\"Engine speed [rpm]\",\"Engine load [%]\",\"Timing advance [° before TDC]\"\n0,700,20,\n";
        let s = series(none).unwrap();
        assert!(grid(&s, 2).is_none());
    }

    #[test]
    fn the_adapter_line_is_kept_and_skipped() {
        let log = format!(
            "{}\n{HEAD}\n0.0,650,0,90,1.0,-8.0,0.0,-4.0,15,3.0,15,16,0.78,0.74,13.6\n",
            adapter_line("ELM327 v1.4b (STN2256 v5.10.3)")
        );
        assert_eq!(
            adapter_of(&log).as_deref(),
            Some("ELM327 v1.4b (STN2256 v5.10.3)")
        );
        assert_eq!(
            summarize(&log).unwrap().readings,
            1,
            "the summary reads past it"
        );
        assert_eq!(series(&log).unwrap().names.len(), 14);
        assert_eq!(
            adapter_of(&format!("{HEAD}\n")),
            None,
            "older recordings have none"
        );
        assert_eq!(
            adapter_line("a\r\nb"),
            "# adapter: a  b",
            "one line, whatever the adapter says"
        );
    }

    #[test]
    fn trims_by_condition_and_the_limiter() {
        let log = format!(
            "{HEAD}\n\
             0.0,650,0,90,1.0,-8.0,0.0,-4.0,15,3.0,15,16,0.78,0.74,13.6\n\
             1.0,650,0,91,-1.0,-8.0,2.0,-4.0,15,3.0,15,16,0.80,0.76,13.6\n\
             2.0,1800,60,91,0.0,-9.0,0.0,-6.0,30,10.0,20,30,0.30,0.40,13.5\n\
             3.0,5900,80,92,0.0,-2.0,0.0,-1.0,28,170,83,82,0.88,0.88,13.4\n\
             4.0,6050,85,92,0.0,-2.0,0.0,-1.0,6,175,83,82,0.88,0.88,13.4\n\
             5.0,4200,90,92,0.0,-2.0,0.0,-1.0,23,130,83,82,0.88,0.88,13.4\n"
        );
        let s = summarize(&log).unwrap();
        assert_eq!(s.readings, 6);
        let idle = s.bands.iter().find(|b| b.name == "idle").unwrap();
        assert_eq!(
            (idle.readings, idle.bank1, idle.bank2),
            (2, Some(-8.0), Some(-3.0))
        );
        assert_eq!(idle.o2_1, Some(0.79));
        assert_eq!(
            s.bands.iter().find(|b| b.name == "hard").unwrap().readings,
            3
        );
        assert_eq!(
            (s.limiter_or_shift, s.other_drops),
            (1, 0),
            "6050 -> 4200 rpm after the drop: the limiter"
        );
        assert_eq!(s.ltft_start, (Some(-8.0), Some(-4.0)));
        assert_eq!(s.top_kmh, Some(90.0));
        let w = words("drive.csv", &s);
        assert!(
            w.contains("| idle | 2 | -8.0 % | -3.0 % | -5.0 % | 0.79 V | 0.75 V |"),
            "{w}"
        );
        assert_eq!(
            [
                how_long(25.4),
                how_long(1.0),
                how_long(89.0),
                how_long(600.0)
            ],
            ["25 seconds", "1 second", "89 seconds", "10 minutes"]
        );
        assert!(w.contains("56 mph"));
        assert!(
            summarize("time_s,\"Engine speed [rpm]\"\n0,700\n").is_err(),
            "no trims and no speed, no summary"
        );
        // ICA-181: a recording of speed alone still gives its trip figures, and says it has no trims
        let speed = summarize("time_s,\"Vehicle speed [km/h]\"\n0,0\n1,10\n2,20\n").unwrap();
        assert!(!speed.trims && speed.bands.is_empty() && speed.trip.is_some());
        let w = words("speed.csv", &speed);
        assert!(
            w.contains("No fuel trim columns in this recording")
                && w.contains("## Trip (estimates)"),
            "{w}"
        );
    }

    #[test]
    fn fuel_cut_is_counted_apart_and_never_read_as_rich() {
        // closed loop at cruise, then coasting in fuel cut (lambda read 0.48, trims 0, rear sensors at 0 V, pedal at rest),
        // then a stop at idle
        let head = format!("{HEAD},\"Accelerator pedal position D [%]\",\"Commanded lambda [λ]\"");
        let log = format!(
            "{head}\n\
             0.0,1500,60,90,-1.0,-4.0,-0.5,-2.0,30,10.0,20,25,0.72,0.74,13.6,25.0,1.00\n\
             0.5,1500,60,90,1.0,-4.0,0.5,-2.0,30,10.0,20,25,0.70,0.72,13.6,25.0,1.00\n\
             1.0,1400,55,90,0.0,-4.0,0.0,-2.0,25,3.0,14,10,0.01,0.01,13.6,15.7,0.48\n\
             1.5,1300,50,90,0.0,-4.0,0.0,-2.0,25,3.0,14,10,0.00,0.01,13.6,15.7,0.48\n\
             2.0,700,0,90,1.0,-4.0,0.0,-2.0,15,3.0,14,15,0.75,0.75,13.6,15.7,1.00\n\
             2.5,900,0,20,0.0,-4.0,0.0,-2.0,10,4.0,15,20,0.20,0.20,13.6,15.7,0.85\n"
        );
        let s = summarize(&log).unwrap();
        assert_eq!(s.fuel_cut, 2);
        // the cold start's reading is not idle's: idle keeps its warm reading alone
        assert_eq!(s.warming, 1);
        let idle = s.bands.iter().find(|b| b.name == "idle").unwrap();
        assert_eq!((idle.readings, idle.o2_1), (1, Some(0.75)));
        let cruise = s.bands.iter().find(|b| b.name == "cruise / light").unwrap();
        // the two closed-loop readings only: the trims and the rear sensors are not dragged toward 0
        assert_eq!(
            (cruise.readings, cruise.bank1, cruise.o2_1),
            (2, Some(-4.0), Some(0.71))
        );
        let w = words("drive.csv", &s);
        assert!(
            w.contains("Fuel cut while coasting: 2 readings") && w.contains("not running rich"),
            "{w}"
        );
        assert!(
            w.contains("Warming up (coolant under 70 °C, 158 °F): 1 readings"),
            "{w}"
        );
        // the same readings with the pedal pressed are not fuel cut (a lean moment under way is not coasting)
        let pressed = log.replace(",15.7,0.48", ",40.0,0.48");
        assert_eq!(summarize(&pressed).unwrap().fuel_cut, 0);
    }

    /// ICA-120: what a table of trims leaves out is what the summary leaves out, row for row (made-up logs: one that coasts
    /// in fuel cut, and one that warms up).
    #[test]
    fn the_rows_left_out_are_the_ones_the_summary_leaves_out() {
        let cut = format!(
            "{HEAD},\"Accelerator pedal position D [%]\"\n\
             0,1500,60,90,1.0,-8.0,0.5,-4.0,20,8.0,15,30,0.75,0.72,13.9,15.7\n\
             1,1400,58,90,0.0,-8.0,0.0,-4.0,22,3.0,12,10,0.05,0.04,13.9,15.7\n\
             2,1300,56,90,0.0,-8.0,0.0,-4.0,22,3.0,12,10,0.02,0.02,13.9,15.7\n\
             3,1500,55,90,0.0,-8.0,0.0,-4.0,22,8.0,15,30,0.05,0.05,13.9,40.0\n\
             4,700,0,90,0.0,-8.0,0.0,-4.0,15,3.0,12,10,0.05,0.05,13.9,15.7\n"
        );
        let left = LeftOut::of(&series(&cut).unwrap());
        assert_eq!(
            left.fuel_cut,
            [false, true, true, false, false],
            "coasting with the pedal at rest; not with the pedal down, not standing still"
        );
        assert_eq!(left.warming, [false; 5]);
        assert_eq!(
            left.fuel_cut.iter().filter(|c| **c).count(),
            summarize(&cut).unwrap().fuel_cut
        );
        assert_eq!(
            (0..5).map(|i| left.keeps(i)).collect::<Vec<_>>(),
            [true, false, false, true, true]
        );
        assert_eq!(left.stopped, [false; 5]);
        assert_eq!(left.running, [true; 5]);
        let warm = format!(
            "{HEAD}\n\
             0,900,0,40,1.0,2.0,1.0,2.0,15,3.0,15,16,0.7,0.7,13.6\n\
             1,900,0,69,1.0,2.0,1.0,2.0,15,3.0,15,16,0.7,0.7,13.6\n\
             2,800,0,70,1.0,2.0,1.0,2.0,15,3.0,15,16,0.7,0.7,13.6\n\
             3,800,0,,1.0,2.0,1.0,2.0,15,3.0,15,16,0.7,0.7,13.6\n\
             4,0,0,20,0.0,2.0,0.0,2.0,0,0.0,15,0,0.7,0.7,12.2\n\
             5,400,0,90,0.0,2.0,0.0,2.0,0,0.0,15,0,0.7,0.7,12.2\n\
             6,,0,30,1.0,2.0,1.0,2.0,15,3.0,15,16,0.7,0.7,13.6\n"
        );
        let left = LeftOut::of(&series(&warm).unwrap());
        assert_eq!(
            left.warming,
            [true, true, false, false, true, false, true],
            "under 70 °C; a row without coolant is not called cold"
        );
        assert_eq!(
            left.stopped,
            [false, false, false, false, true, true, false],
            "at 400 rpm or under; a row without engine speed is not called stopped"
        );
        assert_eq!(
            (0..7).map(|i| left.keeps(i)).collect::<Vec<_>>(),
            [false, false, true, true, false, false, false]
        );
        // the summary counts as warming up the cold rows with the engine running: the same number here
        assert_eq!(summarize(&warm).unwrap().warming, 2);
        assert_eq!(left.warming_running(), 2);
        // the pedal's rest reading is taken over the same rows by both: a line with no time is in neither
        let pedal = format!(
            "{HEAD},\"Accelerator pedal position D [%]\"\n\
             0,1400,58,90,0.0,-8.0,0.0,-4.0,22,3.0,12,10,0.05,0.04,13.9,15.7\n\
             1,1300,56,90,0.0,-8.0,0.0,-4.0,22,3.0,12,10,0.02,0.02,13.9,19.0\n\
             ,1300,56,90,1.0,-8.0,1.0,-4.0,22,3.0,12,10,0.7,0.7,13.9,2.0\n"
        );
        let left = LeftOut::of(&series(&pedal).unwrap());
        assert_eq!(left.fuel_cut, [true, false]);
        assert_eq!(summarize(&pedal).unwrap().fuel_cut, 1);
        // a recording with none of the columns leaves nothing out
        let bare = series("time_s,\"Engine speed [rpm]\"\n0,700\n1,800\n").unwrap();
        assert!((0..2).all(|i| LeftOut::of(&bare).keeps(i)));
    }

    #[test]
    fn a_recording_as_columns_and_back() {
        let names = vec![
            "Engine speed [rpm]".to_string(),
            "Short-term fuel trim, bank 1 [%]".to_string(),
        ];
        let text = format!(
            "{}\n{}\n{}\n",
            csv_header(&names),
            csv_row(0.5, &[Some(650.0), Some(-1.56)]),
            csv_row(1.0, &[Some(660.0), None])
        );
        let s = series(&text).unwrap();
        assert_eq!(s.t, [0.5, 1.0]);
        assert_eq!(s.names, names);
        assert_eq!(s.cols[1], [Some(-1.56), None]);
        assert_eq!(s.find(&["short-term", "bank 1"]), Some(1));
        assert!(series("time_s,\"x\"\n").is_err());
    }

    #[test]
    fn a_log_is_found_by_name_only_in_its_folders() {
        assert!(by_name(&[PathBuf::from("/nonexistent")], "../../etc/passwd").is_none());
        assert!(by_name(&[PathBuf::from("/nonexistent")], "a/b.csv").is_none());
    }
}
