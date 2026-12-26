//! A recorded drive's trip figures (ICA-181): how far, how much fuel, how long idling, the stops, the speeds, and the
//! hardest acceleration and braking. Every figure is worked out from the recording alone, and most are estimates; each
//! line says which and from what.
//!
//! - **Distance** is the vehicle's own speed (PID 0D) integrated over time, a straight line between rows, multiplied by
//!   the vehicle's tire factor (`garage::TireSetting::factor`, `icarus garage tires`): the reading is right only on the
//!   tires and axle ratio the vehicle left the factory with. A recording made with GPS has the distance between its fixes
//!   beside it.
//! - **Fuel** is PID 5E (engine fuel rate, liters an hour) where the recording holds it. Without it, the fuel is worked
//!   out from the air: mass air flow / (stoichiometric ratio x commanded lambda) is grams of fuel a second (the air over
//!   the air/fuel ratio the engine computer aims for), and the fuel's density turns grams into gallons. The ratio and the
//!   density are the drive's blend's (`Blend`: the tank it ran on, from the fuel log), gasoline's when no blend is
//!   known, and the line says which. Nothing is counted in fuel cut (commanded lambda under 0.6, or coasting as the
//!   summary tells it), nor with the engine off. Without commanded lambda it is taken as 1, so rich running under load
//!   reads low. The vehicle's fill-ups correct it (`fuel_correction`), each source of estimate by its own tanks.
//! - **Idle** is the engine running with the vehicle standing (under 1 mph); its share is of the engine's running time.
//! - **A stop** is the vehicle at a stand for two readings or more after it had reached 5 mph; it lasts from the first
//!   reading at a stand to the last. The stand a drive starts from is not one, nor is a stand broken by a gap in the
//!   rows.
//! - **Hardest acceleration and braking** are the largest rise and fall of the corrected speed over 3 s, in mph a second.
//!
//! The speed is the wheels' (PID 0D comes from wheel or output-shaft sensors): wheelspin and a locked wheel read in it,
//! and so does a reading gone wrong. A reading that would take more than `MAX_ACCEL_G` speeding up or `MAX_BRAKE_G`
//! slowing down from the one before (`plausible`) is left out of every speed figure and counted. A row whose time is not
//! a number, or is not after the row before, is left out and counted too. A cell the recorder read in turn (not every
//! row) holds its last value for up to `HOLD_S`. Rows further apart than `GAP_S` (the adapter dropped, the recording
//! paused) are not read across: that time is left out and said.

use super::{LeftOut, Series, RUNNING_RPM};
use crate::derived::MPH_PER_KMH;
use std::path::{Path, PathBuf};

/// Gasoline's density, kg a liter (summer and winter blends sit within a few percent of it): about 6.2 lb a gallon.
pub const GASOLINE_KG_PER_L: f64 = 0.745;
/// Ethanol's density, kg a liter.
pub const ETHANOL_KG_PER_L: f64 = 0.789;
/// Gasoline's and ethanol's stoichiometric air/fuel ratios by mass.
pub const STOICH_GASOLINE: f64 = crate::derived::STOICH_GASOLINE;
pub const STOICH_ETHANOL: f64 = 9.0;
/// Liters in a US gallon, pounds in a kilogram.
pub const LITERS_PER_GAL: f64 = 3.785_411_784;
const LB_PER_KG: f64 = 2.204_622_6;
/// Under this speed (mph) the vehicle is standing.
pub const STANDSTILL_MPH: f64 = 1.0;
/// A stop counts only after the vehicle has reached this speed (mph) since the last one: creeping in a line is one stop.
pub const MOVED_MPH: f64 = 5.0;
/// Rows further apart than this (seconds) are not read across.
pub const GAP_S: f64 = 5.0;
/// A cell read in turn holds its last value this long (seconds).
pub const HOLD_S: f64 = 5.0;
/// Acceleration and braking are measured over this long (seconds).
pub const ACCEL_WINDOW_S: f64 = 3.0;
/// Commanded lambda under this is fuel cut (as the full-throttle summary has it, ICA-86).
pub const FUEL_CUT_COMMANDED: f64 = super::wot::FUEL_CUT_COMMANDED;
/// The most a road vehicle speeds up or slows down, in g: past it a reading is wheelspin, a locked wheel or wrong.
pub const MAX_ACCEL_G: f64 = 1.2;
pub const MAX_BRAKE_G: f64 = 1.5;
/// One g in mph a second.
const G_MPH_PER_S: f64 = 9.806_65 / 0.447_04;
/// The step of the vehicle's speed reading (1 km/h), mph: a change of one step is always allowed.
pub(super) const STEP_MPH: f64 = 0.63;
/// The Earth's mean radius, meters: GPS positions to distances.
const EARTH_M: f64 = 6_371_008.8;
const METERS_PER_MILE: f64 = 1_609.344;

/// The fuel a drive ran on, for the air it burned: its ethanol by volume when the fuel log names its tank's blend.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Blend {
    /// Ethanol, percent by volume; None: not known, taken as gasoline.
    pub ethanol_pct: Option<f64>,
}

impl Blend {
    fn volume(&self) -> f64 {
        self.ethanol_pct.unwrap_or(0.0).clamp(0.0, 100.0) / 100.0
    }

    /// Ethanol's share by mass.
    pub fn mass_fraction(&self) -> f64 {
        let v = self.volume();
        let e = v * ETHANOL_KG_PER_L;
        let all = e + (1.0 - v) * GASOLINE_KG_PER_L;
        if all > 0.0 {
            e / all
        } else {
            0.0
        }
    }

    /// The blend's stoichiometric air/fuel ratio: each fuel's by its share of the mass.
    pub fn stoich(&self) -> f64 {
        let w = self.mass_fraction();
        STOICH_GASOLINE * (1.0 - w) + STOICH_ETHANOL * w
    }

    /// The blend's density, kg a liter (the two by volume).
    pub fn kg_per_l(&self) -> f64 {
        let v = self.volume();
        v * ETHANOL_KG_PER_L + (1.0 - v) * GASOLINE_KG_PER_L
    }

    /// Grams in a US gallon of the blend.
    pub fn g_per_gal(&self) -> f64 {
        self.kg_per_l() * 1000.0 * LITERS_PER_GAL
    }

    /// The blend in words, US units: "E10 (estimated from the fuel log): 14.1:1, about 6.3 lb a gallon".
    pub fn words(&self) -> String {
        let props = format!(
            "{:.1}:1, about {:.1} lb a gallon",
            self.stoich(),
            self.kg_per_l() * LITERS_PER_GAL * LB_PER_KG
        );
        match self.ethanol_pct {
            Some(e) => format!("its tank's blend, E{e:.0} by the fuel log: {props}"),
            None => format!("no blend known for this drive, so gasoline: {props}"),
        }
    }
}

/// The fill-ups' corrections of the fuel estimate, one for each source (`FuelFrom::source`) that has one, and why a
/// source has none.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Corrections {
    pub each: Vec<(String, Correction)>,
    /// Said when a source has no correction.
    pub note: String,
}

impl Corrections {
    /// The correction for estimates from `from`.
    pub fn of(&self, from: FuelFrom) -> Option<Correction> {
        self.each
            .iter()
            .find(|(s, _)| s == from.source())
            .map(|(_, c)| *c)
    }

    /// None, for this reason.
    pub fn none(why: &str) -> Corrections {
        Corrections {
            note: why.into(),
            ..Corrections::default()
        }
    }
}

/// What the vehicle's speed and fuel are corrected by, and where each came from.
#[derive(Clone, Debug, PartialEq)]
pub struct Basis {
    /// The vehicle's speed reading is multiplied by this for the real speed.
    pub speed_factor: f64,
    /// The factor in words.
    pub speed_from: String,
    /// The fuel the drive ran on.
    pub blend: Blend,
    /// The vehicle's fill-ups' corrections of the fuel estimate.
    pub fuel: Corrections,
}

impl Basis {
    /// The speed as read, gasoline and no fuel correction, for this reason.
    pub fn as_read(why: &str) -> Basis {
        Basis {
            speed_factor: 1.0,
            speed_from: format!("the vehicle's speed as read ({why})"),
            blend: Blend::default(),
            fuel: Corrections::none(why),
        }
    }
}

/// A correction the fill-ups give the fuel estimate (`fuel_correction::History::corrections`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Correction {
    pub factor: f64,
    /// How many tanks between two fill-ups it rests on.
    pub tanks: usize,
}

/// Where a recording's fuel figure came from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FuelFrom {
    /// PID 5E, the engine computer's own fuel rate.
    Rate,
    /// Mass air flow over the air/fuel ratio; `lambda`: commanded lambda was recorded (else taken as 1).
    AirFlow { lambda: bool },
}

impl FuelFrom {
    /// The source as the fuel correction keeps it apart: "air flow", "air flow without lambda" (commanded lambda not
    /// recorded, so taken as 1: off in its own way) or "fuel rate".
    pub fn source(self) -> &'static str {
        match self {
            FuelFrom::Rate => "fuel rate",
            FuelFrom::AirFlow { lambda: true } => "air flow",
            FuelFrom::AirFlow { lambda: false } => "air flow without lambda",
        }
    }

    /// Every source, as `source` names them.
    pub const SOURCES: [&'static str; 3] = ["air flow", "air flow without lambda", "fuel rate"];
}

/// The fuel a drive used, estimated.
#[derive(Clone, Debug, PartialEq)]
pub struct Fuel {
    pub from: FuelFrom,
    pub blend: Blend,
    /// Gallons as worked out from the recording, before the fill-ups' correction.
    pub estimated_gal: f64,
    /// Of them, idling.
    pub idle_estimated_gal: f64,
    pub correction: Option<Correction>,
    /// Why there is no correction, when there is none.
    pub uncorrected: String,
}

impl Fuel {
    fn factor(&self) -> f64 {
        self.correction.map_or(1.0, |c| c.factor)
    }

    /// Gallons, with the fill-ups' correction when there is one.
    pub fn gallons(&self) -> f64 {
        self.estimated_gal * self.factor()
    }

    pub fn idle_gallons(&self) -> f64 {
        self.idle_estimated_gal * self.factor()
    }
}

/// The engine idling: how long, and how long it ran in all.
#[derive(Clone, Debug, PartialEq)]
pub struct Idle {
    pub seconds: f64,
    pub running_s: f64,
}

impl Idle {
    /// Idle's share of the engine's running time, percent.
    pub fn percent(&self) -> Option<f64> {
        (self.running_s > 0.0).then_some(self.seconds / self.running_s * 100.0)
    }
}

/// The steepest change of speed over `ACCEL_WINDOW_S`: when it began and how steep.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moment {
    pub at_s: f64,
    pub mph_per_s: f64,
}

/// A drive's trip figures.
#[derive(Clone, Debug, PartialEq)]
pub struct Trip {
    /// Miles by the corrected speed, and by the speed as the vehicle read it (what its odometer counts by).
    pub miles: f64,
    pub miles_as_read: f64,
    /// Miles between the GPS fixes, for a recording made with GPS.
    pub gps_miles: Option<f64>,
    pub speed_factor: f64,
    pub speed_from: String,
    /// The time the figures cover, and the time left out between rows further apart than `GAP_S`.
    pub seconds: f64,
    pub left_out_s: f64,
    /// Rows left out: a time that is not a number or not after the row before, and a speed past what a vehicle does.
    pub out_of_order: usize,
    pub implausible: usize,
    pub top_mph: Option<f64>,
    /// Miles over the time covered, stops included.
    pub average_mph: Option<f64>,
    /// None without engine speed.
    pub idle: Option<Idle>,
    pub stops: usize,
    pub longest_stop_s: f64,
    pub hardest_accel: Option<Moment>,
    pub hardest_brake: Option<Moment>,
    /// None without fuel rate or mass air flow.
    pub fuel: Option<Fuel>,
    pub pace: Option<Pace>,
}

/// How fast a recording was made (ICA-118): worked out from its rows, so an older one has it too.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pace {
    /// Rows a second, the time between rows further apart than `GAP_S` left out.
    pub rows_a_second: f64,
    /// Numbers in a row, on average, the time and the GPS's own not counted.
    pub values_a_row: f64,
}

/// `s`'s pace; None with no two rows close together.
pub fn pace(s: &Series) -> Option<Pace> {
    let steps = || {
        s.t.windows(2)
            .map(|w| w[1] - w[0])
            .filter(|dt| *dt > 0.0 && *dt <= GAP_S)
    };
    let seconds: f64 = steps().sum();
    let values: usize = s
        .names
        .iter()
        .zip(&s.cols)
        .filter(|(n, _)| !n.to_lowercase().starts_with("gps"))
        .map(|(_, c)| c.iter().flatten().count())
        .sum();
    (seconds > 0.0).then(|| Pace {
        rows_a_second: steps().count() as f64 / seconds,
        values_a_row: values as f64 / s.t.len() as f64,
    })
}

impl Trip {
    /// Miles per gallon, by the corrected fuel.
    pub fn mpg(&self) -> Option<f64> {
        let g = self.fuel.as_ref()?.gallons();
        (g > 0.0 && self.miles > 0.0).then_some(self.miles / g)
    }
}

/// A column by the words in its name, an exact name tried first ("mass air flow [g/s]" before "mass air flow, sensor A").
fn column(s: &Series, exact: &str, words: &[&str]) -> Option<usize> {
    s.names
        .iter()
        .position(|n| n.to_lowercase() == exact)
        .or_else(|| s.find(words))
}

/// A column that holds at least one reading.
fn read(s: &Series, c: Option<usize>) -> Option<usize> {
    c.filter(|c| s.cols[*c].iter().any(|v| v.is_some_and(f64::is_finite)))
}

/// A speed column's values in mph (a recording's speeds are in km/h; a column in mph is taken as it is).
pub(super) fn mph_of(s: &Series, col: usize) -> Vec<Option<f64>> {
    let per = if s.names[col].to_lowercase().ends_with("[mph]") {
        1.0
    } else {
        MPH_PER_KMH
    };
    s.cols[col]
        .iter()
        .map(|v| v.filter(|x| x.is_finite()).map(|x| x * per))
        .collect()
}

/// Whether row `i`'s time is a number and after the last such row (`ordered` gives each row's verdict).
pub(super) fn ordered(s: &Series) -> Vec<bool> {
    let mut last = f64::NEG_INFINITY;
    s.t.iter()
        .map(|&t| {
            let ok = t.is_finite() && t > last;
            if ok {
                last = t;
            }
            ok
        })
        .collect()
}

/// The most a road vehicle speeds up and slows down, in mph a second (`MAX_ACCEL_G`, `MAX_BRAKE_G`).
pub const MAX_UP_MPH_S: f64 = MAX_ACCEL_G * G_MPH_PER_S;
pub const MAX_DOWN_MPH_S: f64 = MAX_BRAKE_G * G_MPH_PER_S;
/// A stretch of readings that breaks from the ones around it is left out only when it is this short (seconds).
pub const GLITCH_MAX_S: f64 = 10.0;

/// Which points a vehicle could have made, from (seconds, mph) in time order. The points are cut into stretches where
/// each step from one to the next is within what a vehicle does (`MAX_UP_MPH_S` speeding up, `MAX_DOWN_MPH_S` slowing
/// down, `step` of the reading allowed besides; a gap of more than `GAP_S` also starts a stretch, but breaks nothing).
/// A stretch of `GLITCH_MAX_S` or less that breaks from a neighbor at least as long as itself, on every side where it
/// breaks, is left out as a block: a spike, a dropout of several rows, a wrong first reading. Done again until nothing
/// more is left out, since a dropout can break into pieces. Each point's verdict, and how many were left out.
pub(super) fn plausible(pts: &[(f64, f64)], step: f64) -> (Vec<bool>, usize) {
    let fits = |a: (f64, f64), b: (f64, f64)| {
        let (dt, dv) = (b.0 - a.0, b.1 - a.1);
        dv <= MAX_UP_MPH_S * dt + step && -dv <= MAX_DOWN_MPH_S * dt + step
    };
    let mut keep = vec![true; pts.len()];
    loop {
        let idx: Vec<usize> = (0..pts.len()).filter(|i| keep[*i]).collect();
        // stretches of kept points, as (first, last) positions in `idx`, and whether a break (not a gap) follows each
        let mut parts: Vec<(usize, usize)> = vec![];
        let mut breaks: Vec<bool> = vec![];
        let mut from = 0;
        for n in 1..=idx.len() {
            let cut = match idx.get(n) {
                None => Some(false),
                Some(&i) => {
                    let (a, b) = (pts[idx[n - 1]], pts[i]);
                    if b.0 - a.0 > GAP_S {
                        Some(false)
                    } else if !fits(a, b) {
                        Some(true)
                    } else {
                        None
                    }
                }
            };
            if let Some(broken) = cut {
                parts.push((from, n - 1));
                breaks.push(broken);
                from = n;
            }
        }
        let len = |k: usize| parts[k].1 - parts[k].0 + 1;
        let mut dropped_any = false;
        for k in 0..parts.len() {
            let left = k > 0 && breaks[k - 1];
            let right = breaks[k];
            if !left && !right {
                continue;
            }
            let (a, b) = parts[k];
            let short = pts[idx[b]].0 - pts[idx[a]].0 <= GLITCH_MAX_S;
            let outweighed = (!left || len(k - 1) >= len(k)) && (!right || len(k + 1) >= len(k));
            if short && outweighed {
                for &i in &idx[a..=b] {
                    keep[i] = false;
                }
                dropped_any = true;
            }
        }
        if !dropped_any {
            break;
        }
    }
    let dropped = keep.iter().filter(|k| !**k).count();
    (keep, dropped)
}

/// The vehicle's speed, row by row, corrected by `factor`: None where the row has none, its time is out of order, or
/// the reading is past what a vehicle does (`plausible`). With how many rows were out of order and how many readings
/// were left out as implausible.
pub(super) fn speeds(s: &Series, col: usize, factor: f64) -> (Vec<Option<f64>>, usize, usize) {
    let raw = mph_of(s, col);
    let ok = ordered(s);
    let out_of_order = ok.iter().filter(|o| !**o).count();
    let rows: Vec<usize> = (0..s.t.len())
        .filter(|i| ok[*i] && raw[*i].is_some())
        .collect();
    let pts: Vec<(f64, f64)> = rows
        .iter()
        .filter_map(|&i| Some((s.t[i], raw[i]? * factor)))
        .collect();
    let (keep, implausible) = plausible(&pts, STEP_MPH * factor.max(1.0));
    let mut per_row = vec![None; s.t.len()];
    for ((&i, p), k) in rows.iter().zip(&pts).zip(keep) {
        if k {
            per_row[i] = Some(p.1);
        }
    }
    (per_row, out_of_order, implausible)
}

/// A column with each empty cell holding the last value read, for up to `HOLD_S`.
fn held(s: &Series, values: &[Option<f64>]) -> Vec<Option<f64>> {
    let mut last: Option<(f64, f64)> = None;
    (0..s.t.len())
        .map(|i| {
            if let Some(v) = values[i].filter(|v| v.is_finite()) {
                last = Some((s.t[i], v));
                return Some(v);
            }
            last.filter(|(t, _)| s.t[i] - t <= HOLD_S).map(|(_, v)| v)
        })
        .collect()
}

/// How long row `i` stands for: until the next row, or nothing when the next is further than `GAP_S`, not after it, or
/// either time is not a number.
fn span(s: &Series, i: usize) -> f64 {
    match s.t.get(i + 1).map(|n| n - s.t[i]) {
        Some(dt) if dt > 0.0 && dt <= GAP_S => dt,
        _ => 0.0,
    }
}

/// The distance between two GPS positions (degrees), meters: the haversine formula on a sphere.
fn meters_between(a: (f64, f64), b: (f64, f64)) -> f64 {
    let (la1, la2) = (a.0.to_radians(), b.0.to_radians());
    let (dla, dlo) = ((b.0 - a.0).to_radians(), (b.1 - a.1).to_radians());
    let h = (dla / 2.0).sin().powi(2) + la1.cos() * la2.cos() * (dlo / 2.0).sin().powi(2);
    2.0 * EARTH_M * h.sqrt().min(1.0).asin()
}

/// The miles between a recording's GPS fixes: each change of position, not across rows further apart than `GAP_S`, and
/// not while GPS has the vehicle standing (a fix wanders a few meters at a stand). None without two positions.
fn gps_miles(s: &Series, ok: &[bool]) -> Option<f64> {
    let (la, lo) = (s.find(&["gps latitude"])?, s.find(&["gps longitude"])?);
    let sp = s.find(&["gps speed"]).map(|c| mph_of(s, c));
    let mut last: Option<(usize, (f64, f64))> = None;
    let (mut m, mut fixes) = (0.0, 0);
    for i in (0..s.t.len()).filter(|i| ok[*i]) {
        let (Some(a), Some(o)) = (s.cols[la][i], s.cols[lo][i]) else {
            continue;
        };
        if !(a.abs() <= 90.0 && o.abs() <= 180.0) {
            continue;
        }
        let here = (a, o);
        match last {
            Some((_, p)) if p == here => {
                last = Some((i, here));
                continue;
            }
            Some((j, p)) => {
                let standing = sp.as_ref().is_some_and(|v| {
                    v[i].is_some_and(|x| x < STANDSTILL_MPH)
                        && v[j].is_some_and(|x| x < STANDSTILL_MPH)
                });
                if s.t[i] - s.t[j] <= GAP_S && !standing {
                    m += meters_between(p, here);
                }
            }
            None => {}
        }
        fixes += 1;
        last = Some((i, here));
    }
    (fixes >= 2).then_some(m / METERS_PER_MILE)
}

/// The stops along `pts`: a stand of two points or more after `MOVED_MPH` was reached, none across a gap of more than
/// `GAP_S`. (How many, the longest in seconds.)
fn stops(pts: &[(f64, f64)]) -> (usize, f64) {
    let (mut n, mut longest) = (0, 0.0_f64);
    let mut moved = false;
    // the stand being watched: when it began, how many points it has
    let mut stand: Option<(f64, usize)> = None;
    let mut prev_t: Option<f64> = None;
    for &(t, v) in pts {
        if prev_t.is_some_and(|p| t - p > GAP_S) {
            // what happened in the gap is not known: no stand runs across it, and none starts right after it
            stand = None;
            moved = false;
        }
        prev_t = Some(t);
        if v >= MOVED_MPH {
            moved = true;
        }
        if v < STANDSTILL_MPH {
            match &mut stand {
                Some((from, count)) => {
                    *count += 1;
                    if *count == 2 {
                        n += 1;
                        moved = false;
                    }
                    longest = longest.max(t - *from);
                }
                None if moved => stand = Some((t, 1)),
                None => {}
            }
        } else {
            stand = None;
        }
    }
    (n, longest)
}

/// The trip figures of a recording as columns, its speed and fuel corrected by `basis`. None without the vehicle's
/// speed.
pub fn of_series(s: &Series, basis: &Basis) -> Option<Trip> {
    let speed_col = s.find(&["vehicle speed"])?;
    let k = basis.speed_factor;
    let (speed, out_of_order, implausible) = speeds(s, speed_col, k);
    let ok = ordered(s);
    let pts: Vec<(f64, f64)> = (0..s.t.len())
        .filter_map(|i| Some((s.t[i], speed[i]?)))
        .collect();
    if pts.is_empty() {
        return None;
    }
    let (mut miles, mut seconds, mut left_out_s) = (0.0, 0.0, 0.0);
    for w in pts.windows(2) {
        let dt = w[1].0 - w[0].0;
        if dt > GAP_S {
            left_out_s += dt;
        } else {
            miles += (w[0].1 + w[1].1) / 2.0 * dt / 3600.0;
            seconds += dt;
        }
    }
    let top_mph = pts
        .iter()
        .map(|p| p.1)
        .fold(None, |m: Option<f64>, v| Some(m.map_or(v, |m| m.max(v))));
    let average_mph = (seconds > 0.0).then_some(miles / (seconds / 3600.0));
    let (stops, longest_stop_s) = stops(&pts);
    let (hardest_accel, hardest_brake) = steepest(&pts);

    // the engine and the fuel, row by row, each row standing until the next
    let speed = held(s, &speed);
    let rpm = s.find(&["engine speed"]).map(|c| held(s, &s.cols[c]));
    let idle = rpm.as_ref().map(|rpm| {
        let mut idle = Idle {
            seconds: 0.0,
            running_s: 0.0,
        };
        for i in (0..s.t.len()).filter(|i| ok[*i]) {
            if rpm[i].is_some_and(|r| r > RUNNING_RPM) {
                let dt = span(s, i);
                idle.running_s += dt;
                if speed[i].is_some_and(|v| v < STANDSTILL_MPH) {
                    idle.seconds += dt;
                }
            }
        }
        idle
    });
    let fuel = fuel(s, &ok, rpm.as_deref(), &speed, basis);
    Some(Trip {
        miles,
        miles_as_read: if k > 0.0 { miles / k } else { miles },
        gps_miles: gps_miles(s, &ok),
        speed_factor: k,
        speed_from: basis.speed_from.clone(),
        seconds,
        left_out_s,
        out_of_order,
        implausible,
        top_mph,
        average_mph,
        idle,
        stops,
        longest_stop_s,
        hardest_accel,
        hardest_brake,
        fuel,
        pace: pace(s),
    })
}

/// The speed at time `t` along `pts`, a straight line between the two points either side, when they are no further apart
/// than `GAP_S`; `from` is where to start looking.
fn speed_at(pts: &[(f64, f64)], from: usize, t: f64) -> Option<f64> {
    let j = (from..pts.len().saturating_sub(1)).find(|&j| pts[j + 1].0 >= t)?;
    let ((t0, v0), (t1, v1)) = (pts[j], pts[j + 1]);
    if t1 - t0 > GAP_S || t < t0 {
        return None;
    }
    Some(if t1 > t0 {
        v0 + (v1 - v0) * (t - t0) / (t1 - t0)
    } else {
        v1
    })
}

/// The steepest rise and fall of the speed over `ACCEL_WINDOW_S` from each point, no gap wider than `GAP_S` crossed.
fn steepest(pts: &[(f64, f64)]) -> (Option<Moment>, Option<Moment>) {
    let (mut up, mut down): (Option<Moment>, Option<Moment>) = (None, None);
    for i in 0..pts.len() {
        let (t, v) = pts[i];
        let end = t + ACCEL_WINDOW_S;
        // every step inside the window must be within GAP_S
        let crossed_gap = pts[i..]
            .windows(2)
            .take_while(|w| w[0].0 < end)
            .any(|w| w[1].0 - w[0].0 > GAP_S);
        if crossed_gap {
            continue;
        }
        let Some(after) = speed_at(pts, i, end) else {
            continue;
        };
        let rate = (after - v) / ACCEL_WINDOW_S;
        // past what a vehicle does is no moment of it (a reading `plausible` could not tell from its neighbors)
        if rate > MAX_UP_MPH_S || -rate > MAX_DOWN_MPH_S {
            continue;
        }
        if rate > 0.0 && up.is_none_or(|m| rate > m.mph_per_s) {
            up = Some(Moment {
                at_s: t,
                mph_per_s: rate,
            });
        }
        if rate < 0.0 && down.is_none_or(|m| -rate > m.mph_per_s) {
            down = Some(Moment {
                at_s: t,
                mph_per_s: -rate,
            });
        }
    }
    (up, down)
}

/// The fuel used, row by row: PID 5E where recorded, else mass air flow over the blend's air/fuel ratio (none in fuel
/// cut or with the engine off).
fn fuel(
    s: &Series,
    ok: &[bool],
    rpm: Option<&[Option<f64>]>,
    speed: &[Option<f64>],
    basis: &Basis,
) -> Option<Fuel> {
    let rate = read(s, s.find(&["engine fuel rate", "[l/h]"])).map(|c| held(s, &s.cols[c]));
    let maf =
        read(s, column(s, "mass air flow [g/s]", &["mass air flow"])).map(|c| held(s, &s.cols[c]));
    let lambda = read(s, s.find(&["commanded lambda"])).map(|c| held(s, &s.cols[c]));
    let from = match (&rate, &maf) {
        (Some(_), _) => FuelFrom::Rate,
        (None, Some(_)) => FuelFrom::AirFlow {
            lambda: lambda.is_some(),
        },
        (None, None) => return None,
    };
    let blend = basis.blend;
    let (stoich, g_per_gal) = (blend.stoich(), blend.g_per_gal());
    let cut = LeftOut::of(s).fuel_cut;
    let off = |i: usize| rpm.is_some_and(|r| r[i].is_some_and(|x| x <= RUNNING_RPM));
    let idling = |i: usize| {
        rpm.is_some_and(|r| r[i].is_some_and(|x| x > RUNNING_RPM))
            && speed[i].is_some_and(|v| v < STANDSTILL_MPH)
    };
    let (mut gal, mut idle_gal) = (0.0, 0.0);
    for i in (0..s.t.len()).filter(|i| ok[*i]) {
        let dt = span(s, i);
        if dt == 0.0 || off(i) {
            continue;
        }
        let per_s = match (&rate, &maf) {
            (Some(r), _) => r[i].map(|lph| lph.max(0.0) / LITERS_PER_GAL / 3600.0),
            (None, Some(m)) => {
                let l = lambda.as_ref().and_then(|l| l[i]).unwrap_or(1.0);
                if cut[i] || l < FUEL_CUT_COMMANDED {
                    Some(0.0)
                } else {
                    m[i].map(|g| g.max(0.0) / (stoich * l) / g_per_gal)
                }
            }
            (None, None) => None,
        };
        let used = per_s.unwrap_or(0.0) * dt;
        gal += used;
        if idling(i) {
            idle_gal += used;
        }
    }
    Some(Fuel {
        from,
        blend,
        estimated_gal: gal,
        idle_estimated_gal: idle_gal,
        correction: basis.fuel.of(from),
        uncorrected: basis.fuel.note.clone(),
    })
}

/// A length of time in words: "45 s", "12 min 05 s", "1 h 07 min".
pub fn duration(seconds: f64) -> String {
    let s = seconds.max(0.0).round() as u64;
    match s {
        0..60 => format!("{s} s"),
        60..3600 => format!("{} min {:02} s", s / 60, s % 60),
        _ => format!("{} h {:02} min", s / 3600, s % 3600 / 60),
    }
}

/// The trip figures in words, each line saying what is an estimate and what it rests on.
pub fn lines(t: &Trip) -> Vec<String> {
    let mut v = vec![];
    let mut dist = format!(
        "Distance (estimate): {:.2} mi, by {}",
        t.miles, t.speed_from
    );
    if let Some(g) = t.gps_miles {
        dist.push_str(&format!("; {g:.2} mi between the GPS fixes"));
    }
    dist.push('.');
    v.push(dist);
    let mut speeds = format!("{} with readings", duration(t.seconds));
    if t.left_out_s > 0.0 {
        speeds.push_str(&format!(
            " ({} between rows more than {GAP_S:.0} s apart left out)",
            duration(t.left_out_s)
        ));
    }
    if let Some(a) = t.average_mph {
        speeds.push_str(&format!("; average {a:.1} mph, stops included"));
    }
    if let Some(top) = t.top_mph {
        speeds.push_str(&format!("; top {top:.0} mph"));
    }
    v.push(format!("{speeds}."));
    if let Some(p) = t.pace {
        v.push(format!(
            "Recorded at {:.1} rows a second, {:.0} numbers in a row on average.",
            p.rows_a_second, p.values_a_row
        ));
    }
    if t.implausible > 0 || t.out_of_order > 0 {
        let mut parts = vec![];
        if t.implausible > 0 {
            parts.push(format!(
                "{} speed reading{} past {MAX_ACCEL_G} g speeding up or {MAX_BRAKE_G} g slowing down from the one \
                 before (the speed is read at the wheels: wheelspin, a locked wheel or a reading gone wrong)",
                t.implausible,
                if t.implausible == 1 { "" } else { "s" }
            ));
        }
        if t.out_of_order > 0 {
            parts.push(format!(
                "{} row{} whose time is not a number or not after the row before",
                t.out_of_order,
                if t.out_of_order == 1 { "" } else { "s" }
            ));
        }
        v.push(format!("Left out: {}.", parts.join("; ")));
    }
    match &t.fuel {
        Some(f) => {
            let how = match f.from {
                FuelFrom::Rate => "from the engine computer's fuel rate (PID 5E)".to_string(),
                FuelFrom::AirFlow { lambda } => format!(
                    "from mass air flow / (air/fuel ratio x commanded lambda{}), {}, none in fuel cut",
                    if lambda {
                        ""
                    } else {
                        ", taken as 1: not recorded, so rich running under load reads low"
                    },
                    f.blend.words()
                ),
            };
            let corrected = match f.correction {
                Some(c) => format!(
                    "; x{:.3} from this vehicle's fill-ups ({} tank{} of {} estimates measured at the pump)",
                    c.factor,
                    c.tanks,
                    if c.tanks == 1 { "" } else { "s" },
                    f.from.source()
                ),
                None => format!("; not corrected (x1.000): {}", f.uncorrected),
            };
            let mut l = format!(
                "Fuel used (estimate, {how}{corrected}): {:.3} gal, {:.3} gal of it idling",
                f.gallons(),
                f.idle_gallons()
            );
            if let Some(m) = t.mpg() {
                l.push_str(&format!("; {m:.1} mpg (estimate)"));
            }
            v.push(format!("{l}."));
        }
        None => v.push(
            "Fuel used: not known (the recording has neither fuel rate nor mass air flow).".into(),
        ),
    }
    match &t.idle {
        Some(i) => v.push(format!(
            "Idling: {}{}.",
            duration(i.seconds),
            i.percent()
                .map(|p| format!(", {p:.0} % of the engine's running time"))
                .unwrap_or_default()
        )),
        None => v.push("Idling: not known (no engine speed recorded).".into()),
    }
    v.push(match t.stops {
        0 => "Stops: none.".into(),
        n => format!("Stops: {n}, the longest {}.", duration(t.longest_stop_s)),
    });
    let m = |x: Option<Moment>| {
        x.map(|m| format!("{:.1} mph a second at {:.0} s", m.mph_per_s, m.at_s))
            .unwrap_or_else(|| "none".into())
    };
    v.push(format!(
        "Hardest acceleration {}, hardest braking {} (each over {ACCEL_WINDOW_S:.0} s of the corrected speed).",
        m(t.hardest_accel),
        m(t.hardest_brake)
    ));
    v
}

/// The vehicle folder a recording is from, on this computer (`derived::vehicle_dir`: its `# vehicle:` line, or the
/// vehicle folder whose Logs it sits in).
pub fn vehicle_dir_of(path: Option<&Path>, text: &str) -> Option<PathBuf> {
    crate::derived::vehicle_dir(&crate::garage::library(), path, text)
}

/// The blend a recording ran on: its tank as the fuel log in `lib` gives it now (`fuel::line_at_read`), else the
/// `# fuel:` line it was recorded with; its ethanol when the blend is named.
pub fn blend_of(lib: &Path, path: Option<&Path>, text: &str) -> Blend {
    let now = crate::fuel::line_at_read(lib, path, text);
    let tag = match now {
        Some(line) => crate::fuel::of_recording(&line),
        None => crate::fuel::of_recording(text),
    };
    Blend {
        ethanol_pct: tag.and_then(|t| t.ethanol),
    }
}

/// What a recording's speed and fuel are corrected by: its vehicle's saved tires and fill-ups (`basis_in`), and the
/// blend it ran on (`blend_of`), on this computer.
pub fn basis_for(path: Option<&Path>, text: &str) -> Basis {
    let lib = crate::garage::library();
    let mut b = match crate::derived::vehicle_dir(&lib, path, text) {
        Some(dir) => basis_in(&dir, crate::garage::tires_path().as_deref(), true),
        None => Basis::as_read("the recording's vehicle is not known here"),
    };
    b.blend = blend_of(&lib, path, text);
    b
}

/// What the vehicle whose folder is `dir` corrects a recording by: its tires saved in `tires` (`garage::tires_path`), and
/// with `fuel` the fill-ups' corrections kept in its folder (`fuel_correction::corrections_in`). The blend is gasoline's
/// until it is given.
pub fn basis_in(dir: &Path, tires: Option<&Path>, fuel: bool) -> Basis {
    let mut b = match crate::derived::tire_setting_in(dir, tires) {
        Some(t) => match t.factor() {
            Ok(f) => Basis {
                speed_factor: f,
                speed_from: format!(
                    "the vehicle's speed x{f:.3} for its tires ({} on it, {} stock{})",
                    t.installed,
                    t.stock,
                    if t.measured.is_some() {
                        ", measured"
                    } else {
                        ""
                    }
                ),
                blend: Blend::default(),
                fuel: Corrections::default(),
            },
            Err(e) => Basis::as_read(&format!("its saved tires do not read: {e}")),
        },
        None => Basis::as_read("no tires saved for this vehicle: icarus garage tires"),
    };
    b.fuel = if fuel {
        crate::fuel_correction::corrections_in(dir)
    } else {
        Corrections::none("the estimate itself, before any correction")
    };
    b
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drivelog::series;

    const KMH_PER_MPH: f64 = 1.609_344;

    /// Gasoline's grams a gallon, as the tests work it out by hand.
    fn gasoline_g_per_gal() -> f64 {
        745.0 * LITERS_PER_GAL
    }

    /// A made-up drive at two rows a second, by hand: 60 s idling, 0 to 60 mph in 10 s, a minute at 60, braking to a
    /// stand in 6 s in fuel cut, 30 s standing, 0 to 30 mph in 10 s, a minute at 30, 6 s to a stand, 10 s standing.
    /// Air flow 4 g/s idling, 20 accelerating, 15 cruising, 3 slowing; commanded lambda 1, 0.5 in the fuel cut.
    fn made_up_drive() -> String {
        let mut text = String::from(
            "time_s,\"Engine speed [rpm]\",\"Vehicle speed [km/h]\",\"Mass air flow [g/s]\",\"Commanded lambda [λ]\"\n",
        );
        let mut i = 0;
        loop {
            let t = i as f64 * 0.5;
            if t > 252.0 {
                break;
            }
            // (mph, air flow, lambda)
            let (mph, maf, lambda) = match t {
                t if t <= 60.0 => (0.0, 4.0, 1.0),
                t if t <= 70.0 => (6.0 * (t - 60.0), 20.0, 1.0),
                t if t < 130.0 => (60.0, 15.0, 1.0),
                t if t < 136.0 => (60.0 - 10.0 * (t - 130.0), 3.0, 0.5),
                t if t <= 166.0 => (0.0, 4.0, 1.0),
                t if t <= 176.0 => (3.0 * (t - 166.0), 20.0, 1.0),
                t if t < 236.0 => (30.0, 15.0, 1.0),
                t if t < 242.0 => (30.0 - 5.0 * (t - 236.0), 3.0, 1.0),
                _ => (0.0, 4.0, 1.0),
            };
            let rpm = if mph > 0.0 { 2000 } else { 700 };
            text.push_str(&format!(
                "{t:.2},{rpm},{:.4},{maf},{lambda}\n",
                mph * KMH_PER_MPH
            ));
            i += 1;
        }
        text
    }

    /// The air the made-up drive fueled, each row standing for half a second until the next: 60.5 s idling at 4 g/s
    /// (the row at 60 s still stands), 10 s at 20 (the row at 70 s is the last), 59.5 s at 15, none in the fuel cut, ...
    const MADE_UP_AIR_G: f64 = 60.5 * 4.0
        + 10.0 * 20.0
        + 59.5 * 15.0
        + 30.5 * 4.0
        + 10.0 * 20.0
        + 59.5 * 15.0
        + 6.0 * 3.0
        + 10.0 * 4.0;

    #[test]
    fn a_made_up_drive_gives_its_miles_gallons_idle_stops_and_hardest_acceleration() {
        let s = series(&made_up_drive()).unwrap();
        let t = of_series(&s, &Basis::as_read("test")).unwrap();
        // 300/3600 + 1 + 180/3600 + 150/3600 + 0.5 + 90/3600 = 1.7 mi
        assert!((t.miles - 1.7).abs() < 0.001, "{}", t.miles);
        assert_eq!(t.seconds, 252.0);
        assert_eq!((t.implausible, t.out_of_order), (0, 0));
        assert!((t.average_mph.unwrap() - 1.7 / (252.0 / 3600.0)).abs() < 0.01);
        assert!((t.top_mph.unwrap() - 60.0).abs() < 0.01);
        let gal = MADE_UP_AIR_G / 14.7 / gasoline_g_per_gal();
        let f = t.fuel.as_ref().unwrap();
        assert_eq!(f.from, FuelFrom::AirFlow { lambda: true });
        assert!((f.gallons() - gal).abs() < 1e-9, "{} {gal}", f.gallons());
        // idle: the rows standing with the engine running: 60.5 + 30.5 + 10 s, at 4 g/s
        let idle = t.idle.as_ref().unwrap();
        assert!((idle.seconds - 101.0).abs() < 1e-9, "{}", idle.seconds);
        assert_eq!(idle.running_s, 252.0);
        assert!((idle.percent().unwrap() - 101.0 / 252.0 * 100.0).abs() < 1e-9);
        let idle_gal = 101.0 * 4.0 / 14.7 / gasoline_g_per_gal();
        assert!((f.idle_gallons() - idle_gal).abs() < 1e-9);
        assert!((t.mpg().unwrap() - 1.7 / gal).abs() < 0.05, "{:?}", t.mpg());
        // the stand it starts from is no stop; the two after moving are, the longer 30 s
        assert_eq!(t.stops, 2);
        assert!((t.longest_stop_s - 30.0).abs() < 1e-9);
        // 6 mph a second from 0 to 60, 10 mph a second braking
        let up = t.hardest_accel.unwrap();
        assert!((up.mph_per_s - 6.0).abs() < 0.01, "{up:?}");
        assert!((60.0..=67.0).contains(&up.at_s));
        let down = t.hardest_brake.unwrap();
        assert!((down.mph_per_s - 10.0).abs() < 0.01, "{down:?}");
        assert!(t.gps_miles.is_none());
        // in words, marked as estimates, US units
        let w = lines(&t).join("\n");
        for want in [
            "Distance (estimate): 1.70 mi, by the vehicle's speed as read (test)",
            "Fuel used (estimate, from mass air flow / (air/fuel ratio x commanded lambda), no blend known for this drive, so gasoline: 14.7:1, about 6.2 lb a gallon, none in fuel cut; not corrected (x1.000): test)",
            "mpg (estimate)",
            "Idling: 1 min 41 s, 40 % of the engine's running time.",
            "Stops: 2, the longest 30 s.",
            "Hardest acceleration 6.0 mph a second",
            "hardest braking 10.0 mph a second",
            "average 24.3 mph, stops included; top 60 mph",
        ] {
            assert!(w.contains(want), "{want}\n{w}");
        }
        assert!(!w.contains("km") && !w.contains("Left out"), "{w}");
    }

    /// E0 and E15: the air over the blend's own ratio (ethanol's share by mass) and its own density.
    #[test]
    fn the_blend_sets_the_ratio_and_the_density() {
        let e0 = Blend {
            ethanol_pct: Some(0.0),
        };
        assert_eq!(e0.stoich(), 14.7);
        assert!((e0.kg_per_l() - 0.745).abs() < 1e-12);
        let e15 = Blend {
            ethanol_pct: Some(15.0),
        };
        // 0.15 x 0.789 / (0.15 x 0.789 + 0.85 x 0.745) = 0.1575 by mass: 14.7 x 0.8425 + 9.0 x 0.1575 = 13.80
        assert!((e15.mass_fraction() - 0.1575).abs() < 0.0005);
        assert!((e15.stoich() - 13.80).abs() < 0.01, "{}", e15.stoich());
        assert!((e15.kg_per_l() - 0.7516).abs() < 0.0001);
        let s = series(&made_up_drive()).unwrap();
        let on = |b: Blend| {
            let basis = Basis {
                blend: b,
                ..Basis::as_read("test")
            };
            of_series(&s, &basis).unwrap().fuel.unwrap()
        };
        let f0 = on(e0);
        assert!((f0.gallons() - MADE_UP_AIR_G / 14.7 / gasoline_g_per_gal()).abs() < 1e-9);
        let f15 = on(e15);
        let want = MADE_UP_AIR_G / e15.stoich() / (e15.kg_per_l() * 1000.0 * LITERS_PER_GAL);
        assert!((f15.gallons() - want).abs() < 1e-9);
        assert!(f15.gallons() > f0.gallons(), "E15 burns more by volume");
        let w = lines(
            &of_series(
                &s,
                &Basis {
                    blend: e15,
                    ..Basis::as_read("test")
                },
            )
            .unwrap(),
        )
        .join("\n");
        assert!(
            w.contains("its tank's blend, E15 by the fuel log: 13.8:1, about 6.3 lb a gallon"),
            "{w}"
        );
    }

    /// A recording at `per_s` rows a second, `n` rows: `kmh` gives each row's speed by its number.
    fn at_rate(per_s: f64, n: usize, kmh: impl Fn(usize) -> f64) -> Series {
        let mut text = String::from("time_s,\"Vehicle speed [km/h]\"\n");
        for i in 0..n {
            text.push_str(&format!("{:.3},{:.2}\n", i as f64 / per_s, kmh(i)));
        }
        series(&text).unwrap()
    }

    /// Glitches of several rows: a dropout to 0 for six rows at two rows a second, and for eight at five, in a 97 km/h
    /// cruise; a first reading of 255 km/h before a stand. Each is left out as a block: no stop, no hardest moment
    /// past what a vehicle does, the distance as if the cruise held.
    #[test]
    fn a_glitch_of_several_rows_is_left_out_as_a_block() {
        let bound = |t: &Trip| {
            t.hardest_accel.is_none_or(|m| m.mph_per_s <= MAX_UP_MPH_S)
                && t.hardest_brake
                    .is_none_or(|m| m.mph_per_s <= MAX_DOWN_MPH_S)
        };
        for (per_s, n, from, len) in [(2.0, 120, 50, 6), (5.0, 300, 120, 8)] {
            let s = at_rate(per_s, n, |i| {
                if (from..from + len).contains(&i) {
                    0.0
                } else {
                    97.0
                }
            });
            let t = of_series(&s, &Basis::as_read("test")).unwrap();
            assert_eq!((t.stops, t.implausible), (0, len), "{per_s}: {t:?}");
            assert!(bound(&t), "{t:?}");
            assert!(t.hardest_brake.is_none_or(|m| m.mph_per_s < 0.1), "{t:?}");
            let hours = (n - 1) as f64 / per_s / 3600.0;
            assert!(
                (t.miles - 97.0 * MPH_PER_KMH * hours).abs() < 0.001,
                "{t:?}"
            );
        }
        let s = at_rate(2.0, 60, |i| if i == 0 { 255.0 } else { 0.0 });
        let t = of_series(&s, &Basis::as_read("test")).unwrap();
        assert_eq!((t.implausible, t.top_mph), (1, Some(0.0)), "{t:?}");
        assert!(t.hardest_brake.is_none() && bound(&t), "{t:?}");
    }

    /// One reading of 0 at a cruise (a wheel that locked for a moment, or a reading gone wrong): no stop, no hardest
    /// moment from it, counted as left out. A time that is not a number, or goes back, is left out and counted.
    #[test]
    fn a_reading_past_what_a_vehicle_does_is_left_out() {
        let mut text = String::from("time_s,\"Vehicle speed [km/h]\"\n");
        for i in 0..=60 {
            let t = i as f64 * 0.5;
            let mph = if i == 30 { 0.0 } else { 60.0 };
            text.push_str(&format!("{t},{:.2}\n", mph * KMH_PER_MPH));
        }
        let t = of_series(&series(&text).unwrap(), &Basis::as_read("test")).unwrap();
        assert_eq!((t.stops, t.implausible), (0, 1));
        assert!(t.hardest_accel.is_none_or(|m| m.mph_per_s < 0.1), "{t:?}");
        assert!(t.hardest_brake.is_none_or(|m| m.mph_per_s < 0.1), "{t:?}");
        assert!(
            (t.miles - 0.5).abs() < 0.001,
            "half a minute at 60: {}",
            t.miles
        );
        assert!(lines(&t)
            .join("\n")
            .contains("Left out: 1 speed reading past 1.2 g"));
        // a stand of a single reading after moving is no stop; two are
        let one = "time_s,\"Vehicle speed [km/h]\"\n0,20\n0.5,10\n1,0\n1.5,10\n2,20\n";
        assert_eq!(
            of_series(&series(one).unwrap(), &Basis::as_read("test"))
                .unwrap()
                .stops,
            0
        );
        let two = "time_s,\"Vehicle speed [km/h]\"\n0,20\n0.5,10\n1,0\n1.5,0\n2,10\n";
        assert_eq!(
            of_series(&series(two).unwrap(), &Basis::as_read("test"))
                .unwrap()
                .stops,
            1
        );
        // a stand broken by a gap is not measured across it
        let gap = "time_s,\"Vehicle speed [km/h]\"\n0,20\n0.5,10\n1,0\n1.5,0\n100,0\n100.5,0\n";
        let g = of_series(&series(gap).unwrap(), &Basis::as_read("test")).unwrap();
        assert_eq!((g.stops, g.longest_stop_s), (1, 0.5));
        // times that are not numbers or go back
        let bad = "time_s,\"Vehicle speed [km/h]\"\n0,10\n1,10\nNaN,10\n0.5,10\n2,10\n";
        let b = of_series(&series(bad).unwrap(), &Basis::as_read("test")).unwrap();
        assert_eq!((b.out_of_order, b.seconds), (2, 2.0));
        assert!(lines(&b)
            .join("\n")
            .contains("2 rows whose time is not a number"));
    }

    #[test]
    fn the_tire_factor_the_fill_ups_and_gps_correct_and_stand_beside_it() {
        let s = series(&made_up_drive()).unwrap();
        let basis = Basis {
            speed_factor: 1.1,
            speed_from: "the vehicle's speed x1.100 for its tires".into(),
            blend: Blend::default(),
            fuel: Corrections {
                each: vec![(
                    "air flow".into(),
                    Correction {
                        factor: 1.05,
                        tanks: 2,
                    },
                )],
                note: "no fuel-rate tank yet".into(),
            },
        };
        let plain = of_series(&s, &Basis::as_read("test")).unwrap();
        let t = of_series(&s, &basis).unwrap();
        assert!((t.miles - 1.7 * 1.1).abs() < 0.001);
        assert!(
            (t.miles_as_read - 1.7).abs() < 0.001,
            "what the odometer counts by"
        );
        assert!((t.top_mph.unwrap() - 66.0).abs() < 0.01);
        assert!((t.hardest_accel.unwrap().mph_per_s - 6.6).abs() < 0.01);
        let (a, b) = (plain.fuel.unwrap(), t.fuel.clone().unwrap());
        assert_eq!(a.estimated_gal, b.estimated_gal, "the estimate itself");
        assert!((b.gallons() - a.gallons() * 1.05).abs() < 1e-12);
        assert!(lines(&t).join("\n").contains(
            "; x1.050 from this vehicle's fill-ups (2 tanks of air flow estimates measured at the pump)"
        ));

        // GPS: 0.0001° of latitude a second (11.1 m, 40 km/h) for 10 s while moving, then standing with the fix wandering
        let mut text = String::from(
            "time_s,\"Vehicle speed [km/h]\",\"GPS latitude [°]\",\"GPS longitude [°]\",\"GPS speed [km/h]\"\n",
        );
        for i in 0..=10 {
            text.push_str(&format!(
                "{i},40,{:.6},-100.000000,40\n",
                40.0 + i as f64 * 0.0001
            ));
        }
        for i in 11..=20 {
            let wander = if i % 2 == 0 { 0.00002 } else { 0.0 };
            text.push_str(&format!("{i},0,{:.6},-100.000000,0.5\n", 40.001 + wander));
        }
        let t = of_series(&series(&text).unwrap(), &Basis::as_read("test")).unwrap();
        let want = 10.0 * 0.0001_f64.to_radians() * EARTH_M / METERS_PER_MILE;
        assert!(
            (t.gps_miles.unwrap() - want).abs() < 0.0001,
            "{:?}",
            t.gps_miles
        );
        assert!(lines(&t).join("\n").contains("mi between the GPS fixes"));
        // the rate of fuel the engine computer gives is taken over the air flow, and corrected by its own tanks only
        let rate = "time_s,\"Engine speed [rpm]\",\"Vehicle speed [km/h]\",\"Mass air flow [g/s]\",\"Engine fuel rate [L/h]\"\n\
                    0,800,0,4,3.785411784\n3600,800,0,4,3.785411784\n";
        let t = of_series(&series(rate).unwrap(), &basis).unwrap();
        // rows an hour apart are not read across: nothing counted, the hour said as left out
        assert_eq!((t.seconds, t.left_out_s), (0.0, 3600.0));
        let f = t.fuel.unwrap();
        assert_eq!((f.from, f.correction), (FuelFrom::Rate, None));
        assert_eq!(f.uncorrected, "no fuel-rate tank yet");
        let rate2 =
            "time_s,\"Engine speed [rpm]\",\"Vehicle speed [km/h]\",\"Engine fuel rate [L/h]\"\n\
                     0,800,0,3.785411784\n1,800,0,3.785411784\n2,800,0,3.785411784\n";
        let f = of_series(&series(rate2).unwrap(), &Basis::as_read("test"))
            .unwrap()
            .fuel
            .unwrap();
        assert!(
            (f.gallons() - 2.0 / 3600.0).abs() < 1e-12,
            "a gallon an hour for 2 s"
        );
        // a commanded lambda column with nothing in it is not recorded
        let empty = "time_s,\"Vehicle speed [km/h]\",\"Mass air flow [g/s]\",\"Commanded lambda [λ]\"\n0,0,4,\n1,0,4,\n";
        let f = of_series(&series(empty).unwrap(), &Basis::as_read("test"))
            .unwrap()
            .fuel
            .unwrap();
        assert_eq!(f.from, FuelFrom::AirFlow { lambda: false });
        assert!(of_series(
            &series("time_s,\"Engine speed [rpm]\"\n0,700\n").unwrap(),
            &Basis::as_read("test")
        )
        .is_none());
        assert_eq!(
            [duration(45.0), duration(725.0), duration(4020.0)],
            ["45 s", "12 min 05 s", "1 h 07 min"]
        );
    }

    /// The tires and fill-ups of the recording's own vehicle, from its folder (all made up, in a temporary folder).
    #[test]
    fn the_basis_is_the_vehicle_s_own() {
        let dir = crate::TestDir::new("trip-basis");
        let truck = dir.join("Made-up Truck");
        std::fs::create_dir_all(&truck).unwrap();
        std::fs::write(
            truck.join("vehicle.toml"),
            "vin = \"MADEUP00000000002\"\nname = \"Made-up Truck\"\n",
        )
        .unwrap();
        let tires = dir.join("tires.toml");
        let b = basis_in(&truck, Some(&tires), true);
        assert_eq!(b.speed_factor, 1.0);
        assert!(b.speed_from.contains("no tires saved"), "{}", b.speed_from);
        assert!(b.fuel.each.is_empty());
        assert!(b.fuel.note.contains("no tank"), "{}", b.fuel.note);
        std::fs::write(
            &tires,
            "[MADEUP00000000002]\nstock = \"265/70R16\"\ninstalled = \"285/75R16\"\n",
        )
        .unwrap();
        let b = basis_in(&truck, Some(&tires), true);
        assert!(
            (b.speed_factor - 1.0727).abs() < 0.001,
            "{}",
            b.speed_factor
        );
        assert!(b.speed_from.contains("285/75R16 on it, 265/70R16 stock"));
        // a history that does not read is said, not taken as none yet
        std::fs::write(
            truck.join(crate::fuel_correction::FILE),
            "[[tank]]\nratio = \"high\"\n",
        )
        .unwrap();
        let b = basis_in(&truck, Some(&tires), true);
        assert!(
            b.fuel.note.contains("does not read") && b.fuel.each.is_empty(),
            "{}",
            b.fuel.note
        );
    }

    /// ICA-118: two rows a second with a stop in the recording; the empty cells and the GPS's columns are not counted.
    #[test]
    fn the_pace_of_a_recording_comes_from_its_rows() {
        let text = "time_s,Vehicle speed [km/h],Engine speed [rpm],GPS speed [mph]\n\
                    0,10,900,6\n0.5,10,,6\n1,10,900,6\n100,10,,6\n100.5,10,900,6\n";
        let s = series(text).unwrap();
        let p = pace(&s).unwrap();
        assert!((p.rows_a_second - 2.0).abs() < 1e-9, "{p:?}");
        assert!((p.values_a_row - 1.6).abs() < 1e-9, "{p:?}");
        let t = of_series(&s, &Basis::as_read("a test")).unwrap();
        assert!(
            lines(&t).contains(
                &"Recorded at 2.0 rows a second, 2 numbers in a row on average.".to_string()
            ),
            "{:?}",
            lines(&t)
        );
    }
}
