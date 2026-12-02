//! Acceleration and braking times in a recorded drive (ICA-121): 0-60, 30-60, 40-70 and 50-70 mph, 60-0 with the
//! stopping distance, and the 1/8 and 1/4 mile from a stand with the speed at the line. Found by themselves: a launch is
//! the speed leaving a stand, a rolling run the speed rising through its lower mark, a stop from 60 the speed falling
//! through 60 and reaching a stand.
//!
//! - **The speed**: GPS speed where the recording has it (at least `MIN_GPS_FIXES` fixes while moving), else the
//!   vehicle's own (PID 0D) times its tire factor (`trip::Basis`): a vehicle's reading is off when its tires or gears
//!   are not stock, and that is what the factor corrects. A GPS fix is repeated in the rows until the next comes, so a
//!   fix (moving or standing) counts once, timed halfway between the row that first shows it and the next (as `speedo`
//!   times one), and stands for the rows that show it.
//! - **What a vehicle can do.** PID 0D is read at the wheels, so wheelspin and a locked wheel read in it, as does a
//!   reading gone wrong: a point past `trip::MAX_ACCEL_G` speeding up or `trip::MAX_BRAKE_G` slowing down from the one
//!   before is left out (`trip::plausible`) and counted. A stand, before a launch or at the end of a stop, must hold
//!   for more than one row.
//! - **A run, not a drive.** A run ends unfinished when the speed has gained less than `STALL_GAIN_MPH` over the last
//!   `STALL_WINDOW_S` (lost less, on the way down), which a shift's pause does not, or when it runs past its limit:
//!   `LAUNCH_MAX_S` from a stand, `ROLLING_MAX_S` for a rolling run or a stop. So a pull-away that settles at a cruise is
//!   no 0-60, and no quarter mile.
//! - **A time a vehicle can make** (`possible`). A run whose mean rate is past what a vehicle does (`trip::MAX_UP_MPH_S`
//!   speeding up, `trip::MAX_BRAKE_G` stopping: a 60-0 under about 1.8 s or in under about 80 ft, a quarter mile under
//!   about 8.3 s) is no run, nor is one with fewer than two points inside it. One whose points are half its time apart
//!   or more is listed, marked as too few rows, and never called the best.
//! - **Crossings** are read on a straight line between two points. A launch is where the line through the first two
//!   rising points meets zero, no earlier than the last point at a stand and no later than the first moving one; a stop
//!   is where the line through the last two falling points meets zero, the same way round; a launch or stop already
//!   rolling under 1 mph is carried to zero along its own line. Distance from a launch is the speed integrated along
//!   those lines, which a constant acceleration makes exact.
//! - **Split**: a run whose speed fell back more than `DIP_MPH` on the way (or rose that much on the way down) is still
//!   timed, marked split, and never called the best. One that falls back under its lower mark (or to a stand, from a
//!   launch) is no run.
//! - **How rough**: each time is given to a tenth of a second with the rows (or GPS fixes) a second behind it and the
//!   widest spacing between them inside the run: a crossing falls between two points, so the time is good to about
//!   half that spacing.
//! - Road grade is not taken into account: a run uphill reads slow, downhill fast. Nor is wind, load or the air.

use super::trip::{self, Basis};
use super::Series;

/// A dip (or a rise on the way down) of more than this (mph) marks a run split: more than two of the vehicle's 1 km/h
/// steps (0.62 mph each), so one step of a reading at a shift is not a dip.
pub const DIP_MPH: f64 = 1.5;
/// GPS speed is used when the recording has at least this many fixes while moving.
pub const MIN_GPS_FIXES: usize = 30;
/// A run that has gained less than this much speed (mph) over the last `STALL_WINDOW_S` (lost less, on the way down)
/// has ended: a cruise, not a pause for a shift.
pub const STALL_GAIN_MPH: f64 = 2.0;
pub const STALL_WINDOW_S: f64 = 3.0;
/// The longest a run from a stand (0-60, 1/8 and 1/4 mile), and a rolling run or a stop from 60, may take (seconds).
pub const LAUNCH_MAX_S: f64 = 30.0;
pub const ROLLING_MAX_S: f64 = 20.0;
/// Feet in a mile.
const FEET_PER_MILE: f64 = 5280.0;

/// What is timed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    ZeroTo60,
    From30To60,
    From40To70,
    From50To70,
    SixtyToZero,
    EighthMile,
    QuarterMile,
}

impl Kind {
    pub const ALL: [Kind; 7] = [
        Kind::ZeroTo60,
        Kind::From30To60,
        Kind::From40To70,
        Kind::From50To70,
        Kind::SixtyToZero,
        Kind::EighthMile,
        Kind::QuarterMile,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Kind::ZeroTo60 => "0-60 mph",
            Kind::From30To60 => "30-60 mph",
            Kind::From40To70 => "40-70 mph",
            Kind::From50To70 => "50-70 mph",
            Kind::SixtyToZero => "60-0 mph",
            Kind::EighthMile => "1/8 mile",
            Kind::QuarterMile => "1/4 mile",
        }
    }
}

/// The rolling runs and their marks (mph).
const ROLLING: [(Kind, f64, f64); 3] = [
    (Kind::From30To60, 30.0, 60.0),
    (Kind::From40To70, 40.0, 70.0),
    (Kind::From50To70, 50.0, 70.0),
];

/// One timed run.
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub kind: Kind,
    /// When it began (the recording's seconds) and how long it took.
    pub start_s: f64,
    pub time_s: f64,
    /// The speed dipped on the way (rose, on the way down).
    pub split: bool,
    /// Its points are half its time apart or more: too few to time it well, never the best.
    pub rough: bool,
    /// The rows (GPS fixes, when timed on GPS) a second behind it, and the widest spacing between two of them in it.
    pub points_per_s: f64,
    pub widest_s: f64,
    /// 60-0: the stopping distance, feet.
    pub feet: Option<f64>,
    /// 1/8 and 1/4 mile: the speed at the line.
    pub trap_mph: Option<f64>,
}

impl Run {
    /// "10.0 s" with what goes with it: "3.0 s in 132 ft", "17.3 s at 104 mph", when, the `points` ("rows", "GPS
    /// fixes") behind it and how far apart, and split.
    pub fn words(&self, points: &str) -> String {
        let mut s = format!("{:.1} s", self.time_s);
        if let Some(f) = self.feet {
            s.push_str(&format!(" in {f:.0} ft"));
        }
        if let Some(m) = self.trap_mph {
            s.push_str(&format!(" at {m:.0} mph"));
        }
        s.push_str(&format!(
            " (at {:.0} s; {:.1} {points} a second, up to {:.2} s apart: good to about ±{:.2} s",
            self.start_s,
            self.points_per_s,
            self.widest_s,
            self.widest_s / 2.0
        ));
        if self.split {
            s.push_str("; split: the speed dipped on the way");
        }
        if self.rough {
            s.push_str("; too few rows to time it well");
        }
        s.push(')');
        s
    }
}

/// Every run found in a recording, the speed they were timed on, and the readings left out.
#[derive(Clone, Debug, PartialEq)]
pub struct Runs {
    /// The speed, in words: GPS, or the vehicle's own and its factor.
    pub speed_from: String,
    pub gps: bool,
    /// In the order they happened.
    pub runs: Vec<Run>,
    /// Readings past what a vehicle does, and rows whose time is not a number or goes back.
    pub implausible: usize,
    pub out_of_order: usize,
}

impl Runs {
    /// The best of a kind (the shortest time of the runs neither split nor rough; none when there is no such run) and
    /// the last.
    pub fn best_and_last(&self, kind: Kind) -> Option<(Option<&Run>, &Run)> {
        let of: Vec<&Run> = self.runs.iter().filter(|r| r.kind == kind).collect();
        let best = of
            .iter()
            .filter(|r| !r.split && !r.rough)
            .min_by(|a, b| a.time_s.total_cmp(&b.time_s))
            .copied();
        Some((best, of.last()?))
    }
}

/// The points runs are timed on: (seconds, mph), whether a gap of more than `GAP_S` between rows lies before each, and
/// how many rows each stands for.
struct Trace {
    pts: Vec<(f64, f64)>,
    gap: Vec<bool>,
    rows: Vec<usize>,
    gps: bool,
    implausible: usize,
    out_of_order: usize,
}

impl Trace {
    /// The rows at a stand in the stretch of standing points from `k` going back (`back`) or forward, with no gap.
    fn stand_rows(&self, k: usize, back: bool) -> usize {
        let stand = |i: usize| self.pts[i].1 < trip::STANDSTILL_MPH;
        let mut n = 0;
        let mut i = k;
        while stand(i) {
            n += self.rows[i];
            if back {
                if i == 0 || self.gap[i] {
                    break;
                }
                i -= 1;
            } else {
                if i + 1 >= self.pts.len() || self.gap[i + 1] {
                    break;
                }
                i += 1;
            }
        }
        n
    }
}

/// The trace of a recording: GPS speed where it has enough fixes while moving, else the vehicle's speed times
/// `basis.speed_factor`; points past what a vehicle does left out.
fn trace(s: &Series, basis: &Basis) -> Option<Trace> {
    let ok = trip::ordered(s);
    let out_of_order = ok.iter().filter(|o| !**o).count();
    let rows_ok: Vec<usize> = (0..s.t.len()).filter(|i| ok[*i]).collect();
    if let Some(g) = s.find(&["gps speed"]) {
        let mph = trip::mph_of(s, g);
        let cols = [
            Some(g),
            s.find(&["gps latitude"]),
            s.find(&["gps longitude"]),
        ];
        let cells = |i: usize| cols.map(|c| c.and_then(|c| s.cols[c][i]));
        let (mut pts, mut gap, mut rows) = (vec![], vec![], vec![]);
        let mut gap_since = false;
        let mut moving = 0;
        for (n, &i) in rows_ok.iter().enumerate() {
            let prev = n.checked_sub(1).map(|m| rows_ok[m]);
            if prev.is_some_and(|p| s.t[i] - s.t[p] > trip::GAP_S) {
                gap_since = true;
            }
            let Some(v) = mph[i] else {
                continue;
            };
            if prev.is_some_and(|p| cells(p) == cells(i)) && !gap_since {
                // the same fix again: one more row for it
                if let Some(r) = rows.last_mut() {
                    *r += 1;
                }
                continue;
            }
            // a fix the row is the first to show came while its sweep ran: halfway to the next row
            let t = match rows_ok.get(n + 1) {
                Some(&next) if s.t[next] - s.t[i] <= trip::GAP_S => (s.t[i] + s.t[next]) / 2.0,
                _ => s.t[i],
            };
            pts.push((t, v));
            gap.push(gap_since);
            rows.push(1);
            gap_since = false;
            if v >= trip::STANDSTILL_MPH {
                moving += 1;
            }
        }
        if moving >= MIN_GPS_FIXES {
            return Some(kept(pts, gap, rows, true, out_of_order));
        }
    }
    let c = s.find(&["vehicle speed"])?;
    let (speed, out_of_order, implausible) = trip::speeds(s, c, basis.speed_factor);
    let (mut pts, mut gap) = (vec![], vec![]);
    let mut last: Option<f64> = None;
    for i in rows_ok {
        let Some(v) = speed[i] else {
            continue;
        };
        gap.push(last.is_some_and(|l| s.t[i] - l > trip::GAP_S));
        pts.push((s.t[i], v));
        last = Some(s.t[i]);
    }
    let rows = vec![1; pts.len()];
    Some(Trace {
        pts,
        gap,
        rows,
        gps: false,
        implausible,
        out_of_order,
    })
}

/// The points `trip::plausible` keeps, a gap before one left out carried to the next.
fn kept(
    pts: Vec<(f64, f64)>,
    gap: Vec<bool>,
    rows: Vec<usize>,
    gps: bool,
    out_of_order: usize,
) -> Trace {
    let (keep, implausible) = trip::plausible(&pts, trip::STEP_MPH);
    let mut t = Trace {
        pts: vec![],
        gap: vec![],
        rows: vec![],
        gps,
        implausible,
        out_of_order,
    };
    let mut carried = false;
    for (((p, g), r), k) in pts.into_iter().zip(gap).zip(rows).zip(keep) {
        if k {
            t.pts.push(p);
            t.gap.push(g || carried);
            t.rows.push(r);
            carried = false;
        } else {
            carried |= g;
        }
    }
    t
}

/// Where the line through `a` and `b` reaches `v`.
fn at_speed(a: (f64, f64), b: (f64, f64), v: f64) -> f64 {
    if b.1 == a.1 {
        return b.0;
    }
    a.0 + (b.0 - a.0) * (v - a.1) / (b.1 - a.1)
}

/// Feet covered between two points, the speed on a straight line between them.
fn feet(a: (f64, f64), b: (f64, f64)) -> f64 {
    (a.1 + b.1) / 2.0 * (b.0 - a.0) * FEET_PER_MILE / 3600.0
}

/// The points a second over a run, and the widest spacing between two points it was read from. A crossing between two
/// points counts them; a launch's start and a stop's end are read along the moving points next to them, so the stand
/// before a launch and after a stop does not count (a GPS fix held while standing can be long).
fn density(pts: &[(f64, f64)], from: f64, to: f64, kind: Kind) -> (f64, f64) {
    let n = pts.iter().filter(|p| p.0 >= from && p.0 <= to).count();
    let launch = matches!(kind, Kind::ZeroTo60 | Kind::EighthMile | Kind::QuarterMile);
    let stop = kind == Kind::SixtyToZero;
    let widest = pts
        .windows(2)
        .filter(|w| {
            let starts = if launch {
                w[0].0 >= from
            } else {
                w[1].0 >= from
            };
            let ends = if stop { w[1].0 <= to } else { w[0].0 <= to };
            starts && ends
        })
        .map(|w| w[1].0 - w[0].0)
        .fold(0.0, f64::max);
    let rate = if to > from {
        n as f64 / (to - from)
    } else {
        0.0
    };
    (rate, widest)
}

/// A run's way so far, to tell when it has stopped gaining: its points from its start.
struct Progress {
    pts: Vec<(f64, f64)>,
    down: bool,
}

impl Progress {
    fn new(start: (f64, f64), down: bool) -> Progress {
        Progress {
            pts: vec![start],
            down,
        }
    }

    /// Adds a point: false when the speed gained less than `STALL_GAIN_MPH` over the last `STALL_WINDOW_S` (lost less,
    /// going `down`).
    fn going(&mut self, p: (f64, f64)) -> bool {
        self.pts.push(p);
        let back = p.0 - STALL_WINDOW_S;
        let Some(w) = self
            .pts
            .windows(2)
            .find(|w| w[0].0 <= back && back <= w[1].0)
        else {
            return true;
        };
        let then = if w[1].0 > w[0].0 {
            w[0].1 + (w[1].1 - w[0].1) * (back - w[0].0) / (w[1].0 - w[0].0)
        } else {
            w[1].1
        };
        let gained = if self.down { then - p.1 } else { p.1 - then };
        gained >= STALL_GAIN_MPH
    }
}

/// Feet a second in a mile an hour.
const FT_S_PER_MPH: f64 = FEET_PER_MILE / 3600.0;

/// Whether a vehicle can make this run: its mean rate within what a vehicle does (`trip::MAX_UP_MPH_S`,
/// `trip::MAX_DOWN_MPH_S`), a stop no shorter than the speed allows at that braking.
fn possible(r: &Run) -> bool {
    let (up, down) = (trip::MAX_UP_MPH_S, trip::MAX_DOWN_MPH_S);
    let t = r.time_s;
    if !(t.is_finite() && t > 0.0) {
        return false;
    }
    let gain = |mph: f64| mph / t <= up;
    // the shortest time to cover `ft` from a stand at the most a vehicle speeds up
    let covers = |ft: f64| t >= (2.0 * ft / (up * FT_S_PER_MPH)).sqrt();
    match r.kind {
        Kind::ZeroTo60 => gain(60.0),
        Kind::From30To60 | Kind::From40To70 | Kind::From50To70 => ROLLING
            .iter()
            .find(|(k, _, _)| *k == r.kind)
            .is_some_and(|(_, lo, hi)| gain(hi - lo)),
        Kind::EighthMile => covers(FEET_PER_MILE / 8.0),
        Kind::QuarterMile => covers(FEET_PER_MILE / 4.0),
        Kind::SixtyToZero => {
            let v = 60.0 * FT_S_PER_MPH;
            60.0 / t <= down
                && r.feet
                    .is_some_and(|f| f >= v * v / (2.0 * down * FT_S_PER_MPH))
        }
    }
}

/// The run from `start` to `end` over `pts`, when a vehicle can make it (`possible`) and two points or more lie inside it.
fn run(
    kind: Kind,
    pts: &[(f64, f64)],
    start: f64,
    end: f64,
    split: bool,
    feet: Option<f64>,
    trap: Option<f64>,
) -> Option<Run> {
    let (points_per_s, widest_s) = density(pts, start, end, kind);
    let inside = pts.iter().filter(|p| p.0 > start && p.0 < end).count();
    let r = Run {
        kind,
        start_s: start,
        time_s: end - start,
        split,
        rough: widest_s >= (end - start) / 2.0,
        points_per_s,
        widest_s,
        feet,
        trap_mph: trap,
    };
    (inside >= 2 && possible(&r)).then_some(r)
}

/// The runs from a stand: 0-60, 1/8 and 1/4 mile, from the launch after point `j` (the last at a stand).
fn from_launch(tr: &Trace, j: usize, out: &mut Vec<Run>) {
    let (pts, stand) = (&tr.pts, trip::STANDSTILL_MPH);
    let (rest, first) = (pts[j], pts[j + 1]);
    let creeping = rest.1 > 0.0;
    let t0 = if creeping {
        // rolling already, under 1 mph: the line through it and the first point above, down to zero, after the point
        // before it
        let before = match j.checked_sub(1) {
            Some(i) if !tr.gap[j] => pts[i].0,
            _ => f64::NEG_INFINITY,
        };
        at_speed(rest, first, 0.0).max(before).min(rest.0)
    } else {
        // the line through the first two rising points down to zero, between the stand and the first point
        match pts.get(j + 2) {
            Some(&second) if second.1 > first.1 && !tr.gap[j + 2] => at_speed(first, second, 0.0),
            _ => rest.0,
        }
        .max(rest.0)
        .min(first.0)
    };
    let mut prev = (t0, 0.0);
    let mut progress = Progress::new(prev, false);
    let mut dist = 0.0;
    let mut top = 0.0_f64;
    let mut split = false;
    let wants = [
        (Kind::ZeroTo60, None, Some(60.0)),
        (Kind::EighthMile, Some(FEET_PER_MILE / 8.0), None),
        (Kind::QuarterMile, Some(FEET_PER_MILE / 4.0), None),
    ];
    let mut done = [false; 3];
    let from = if creeping { j } else { j + 1 };
    for k in from..pts.len() {
        let p = pts[k];
        if (k > j + 1 && tr.gap[k])
            || (p.1 < stand && !(creeping && k == j))
            || p.0 - t0 > LAUNCH_MAX_S
            || !progress.going(p)
        {
            return;
        }
        if top - p.1 > DIP_MPH {
            split = true;
        }
        let step = feet(prev, p);
        for (w, (kind, want_feet, want_mph)) in wants.iter().enumerate() {
            if done[w] {
                continue;
            }
            let end = match (want_feet, want_mph) {
                (Some(f), _) if dist + step >= *f => {
                    // the speed on a line from prev to p: feet(t) = v0 t + (v1 - v0) t^2 / (2 dt), solved for t
                    let (dt, v0, v1) = (p.0 - prev.0, prev.1, p.1);
                    let k = FEET_PER_MILE / 3600.0;
                    let (a, b, c) = ((v1 - v0) * k / (2.0 * dt), v0 * k, dist - f);
                    let tau = if a.abs() < 1e-12 {
                        -c / b
                    } else {
                        (-b + (b * b - 4.0 * a * c).max(0.0).sqrt()) / (2.0 * a)
                    };
                    Some((prev.0 + tau, Some(v0 + (v1 - v0) * tau / dt)))
                }
                (_, Some(m)) if p.1 >= *m && prev.1 < *m => Some((at_speed(prev, p, *m), None)),
                _ => None,
            };
            if let Some((t, trap)) = end.filter(|(t, _)| t.is_finite()) {
                done[w] = true;
                out.extend(run(*kind, pts, t0, t, split, None, trap));
            }
        }
        if done.iter().all(|d| *d) {
            return;
        }
        dist += step;
        top = top.max(p.1);
        prev = p;
    }
}

/// A rolling run from `lo` to `hi` mph that starts where the speed rises through `lo` after point `j`.
fn rolling(tr: &Trace, j: usize, kind: Kind, lo: f64, hi: f64) -> Option<Run> {
    let pts = &tr.pts;
    let start = at_speed(pts[j], pts[j + 1], lo);
    let mut progress = Progress::new((start, lo), false);
    let mut top = lo;
    let mut split = false;
    for k in j + 1..pts.len() {
        let (a, b) = (pts[k - 1], pts[k]);
        if tr.gap[k] || b.1 < lo || b.0 - start > ROLLING_MAX_S || !progress.going(b) {
            return None;
        }
        if top - b.1 > DIP_MPH {
            split = true;
        }
        if b.1 >= hi {
            let end = at_speed(a, b, hi);
            return run(kind, pts, start, end, split, None, None);
        }
        top = top.max(b.1);
    }
    None
}

/// A stop from 60 mph that starts where the speed falls through 60 after point `j` and ends at a stand of more than
/// one row: its time and stopping distance.
fn stop_from_60(tr: &Trace, j: usize) -> Option<Run> {
    let (pts, stand) = (&tr.pts, trip::STANDSTILL_MPH);
    let start = at_speed(pts[j], pts[j + 1], 60.0);
    let mut prev = (start, 60.0);
    let mut progress = Progress::new(prev, true);
    let mut low = 60.0_f64;
    let mut split = false;
    let mut dist = 0.0;
    for k in j + 1..pts.len() {
        let p = pts[k];
        if tr.gap[k] || p.1 > 60.0 || p.0 - start > ROLLING_MAX_S || !progress.going(p) {
            return None;
        }
        if p.1 - low > DIP_MPH {
            split = true;
        }
        if p.1 < stand {
            if tr.stand_rows(k, false) < 2 {
                return None;
            }
            let last = pts[k - 1];
            let end = if p.1 > 0.0 {
                // still rolling under 1 mph: the line through the point before and this one, down to zero, before
                // the next point
                dist += feet(prev, p);
                prev = p;
                let next = pts.get(k + 1).map_or(f64::INFINITY, |n| n.0);
                at_speed(last, p, 0.0).max(p.0).min(next)
            } else {
                // at a stand: the line through the last two falling points down to zero, between them and this point
                match k.checked_sub(2).map(|i| pts[i]) {
                    Some(before) if before.1 > last.1 && k >= j + 2 => at_speed(before, last, 0.0),
                    _ => at_speed(last, p, 0.0),
                }
                .max(last.0)
                .min(p.0)
            };
            dist += feet(prev, (end, 0.0));
            return run(Kind::SixtyToZero, pts, start, end, split, Some(dist), None);
        }
        dist += feet(prev, p);
        low = low.min(p.1);
        prev = p;
    }
    None
}

/// Every run in a recording as columns, timed on GPS speed where it has it, else on the vehicle's speed corrected by
/// `basis`. None without either.
pub fn find(s: &Series, basis: &Basis) -> Option<Runs> {
    let tr = trace(s, basis)?;
    let pts = &tr.pts;
    let mut runs = vec![];
    for j in 0..pts.len().saturating_sub(1) {
        if tr.gap[j + 1] {
            continue;
        }
        let (a, b) = (pts[j], pts[j + 1]);
        if a.1 < trip::STANDSTILL_MPH && b.1 >= trip::STANDSTILL_MPH && tr.stand_rows(j, true) >= 2
        {
            from_launch(&tr, j, &mut runs);
        }
        for (kind, lo, hi) in ROLLING {
            if a.1 < lo && b.1 >= lo {
                runs.extend(rolling(&tr, j, kind, lo, hi));
            }
        }
        if a.1 > 60.0 && b.1 <= 60.0 {
            runs.extend(stop_from_60(&tr, j));
        }
    }
    runs.retain(|r| r.time_s.is_finite() && r.time_s > 0.0);
    runs.sort_by(|a, b| a.start_s.total_cmp(&b.start_s).then(a.kind.cmp(&b.kind)));
    Some(Runs {
        speed_from: if tr.gps {
            "GPS speed".into()
        } else {
            basis.speed_from.clone()
        },
        gps: tr.gps,
        runs,
        implausible: tr.implausible,
        out_of_order: tr.out_of_order,
    })
}

/// The runs in words: for each kind found, the best (of the runs not split) and the last, then what they rest on.
pub fn lines(r: &Runs) -> Vec<String> {
    let points = if r.gps { "GPS fixes" } else { "rows" };
    let mut v = vec![];
    for kind in Kind::ALL {
        let Some((best, last)) = r.best_and_last(kind) else {
            continue;
        };
        let n = r.runs.iter().filter(|x| x.kind == kind).count();
        let mut l = match best {
            Some(b) => format!("{}: best {}", kind.name(), b.words(points)),
            None => format!(
                "{}: no clean run ({n} found, each split or with too few rows to time it well)",
                kind.name()
            ),
        };
        if n > 1 || best.is_none() {
            l.push_str(&format!(", last {}", last.words(points)));
            if best.is_some() {
                l.push_str(&format!(" ({n} found)"));
            }
        }
        v.push(format!("{l}."));
    }
    if v.is_empty() {
        v.push(
            "Acceleration and braking times: none found (a launch from a stand, a run from 30, 40 or 50 mph, or a \
             stop from 60 mph)."
                .into(),
        );
    }
    let read = if r.gps {
        String::new()
    } else {
        " The vehicle's speed is read at the wheels, so wheelspin and a locked wheel read in it."
            .into()
    };
    v.push(format!(
        "Timed on {}, each crossing on a straight line between two {points}: a recording with few {points} a second \
         gives a rough time. A run ends when the speed gains less than {STALL_GAIN_MPH:.0} mph over {STALL_WINDOW_S:.0} \
         s, and takes at most {LAUNCH_MAX_S:.0} s from a stand, {ROLLING_MAX_S:.0} s rolling or stopping; a time past \
         what a vehicle does ({} g speeding up, {} g braking) is no run.{read} Road grade is not taken into account \
         (a run uphill reads slow, downhill fast).",
        r.speed_from,
        trip::MAX_ACCEL_G,
        trip::MAX_BRAKE_G
    ));
    if r.implausible > 0 || r.out_of_order > 0 {
        v.push(format!(
            "Left out: {} speed reading{} past {} g speeding up or {} g slowing down from the one before, {} row{} \
             whose time is not a number or not after the row before.",
            r.implausible,
            if r.implausible == 1 { "" } else { "s" },
            trip::MAX_ACCEL_G,
            trip::MAX_BRAKE_G,
            r.out_of_order,
            if r.out_of_order == 1 { "" } else { "s" }
        ));
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drivelog::series;

    const KMH_PER_MPH: f64 = 1.609_344;

    /// A made-up drive at about two rows a second (the rows not evenly spaced): standing, then from `launch` s a
    /// constant `mph_per_s` until 110 mph, held 10 s, then braking at `brake` mph a second to a stand. The speed as the
    /// recorder writes it (km/h, two decimals).
    fn drive(launch: f64, mph_per_s: f64, brake: f64) -> String {
        let top = 110.0;
        let up = top / mph_per_s;
        let down_at = launch + up + 10.0;
        let stop_at = down_at + top / brake;
        let speed = |t: f64| {
            if t <= launch {
                0.0
            } else if t <= launch + up {
                mph_per_s * (t - launch)
            } else if t <= down_at {
                top
            } else if t <= stop_at {
                top - brake * (t - down_at)
            } else {
                0.0
            }
        };
        let mut text = String::from("time_s,\"Engine speed [rpm]\",\"Vehicle speed [km/h]\"\n");
        let mut i = 0;
        loop {
            let t = i as f64 * 0.5 + 0.1 * (i as f64 * 1.3).sin();
            if t > stop_at + 10.0 {
                break;
            }
            text.push_str(&format!("{t:.3},2000,{:.2}\n", speed(t) * KMH_PER_MPH));
            i += 1;
        }
        text
    }

    /// Rows every half second, the speed (mph) at each time as `mph` gives it, in km/h to two decimals.
    fn rows(until: f64, mph: impl Fn(f64) -> f64) -> String {
        let mut text = String::from("time_s,\"Vehicle speed [km/h]\"\n");
        let mut i = 0;
        while i as f64 * 0.5 <= until {
            let t = i as f64 * 0.5;
            text.push_str(&format!("{t},{:.2}\n", mph(t) * KMH_PER_MPH));
            i += 1;
        }
        text
    }

    fn found(text: &str) -> Runs {
        find(&series(text).unwrap(), &Basis::as_read("test")).unwrap()
    }

    #[test]
    fn a_constant_acceleration_gives_0_60_and_the_quarter_mile() {
        // 6 mph a second: 0-60 in 10 s; the quarter mile, 1320 ft at 8.8 ft/s/s, in sqrt(300) s at 6 x sqrt(300) mph
        let r = found(&drive(10.3, 6.0, 20.0));
        assert!(!r.gps);
        let (best, last) = r.best_and_last(Kind::ZeroTo60).unwrap();
        let best = best.unwrap();
        assert_eq!(best, last, "one launch");
        assert!((best.time_s - 10.0).abs() < 0.05, "{best:?}");
        assert!((best.start_s - 10.3).abs() < 0.05, "{best:?}");
        assert!(!best.split);
        assert!((1.5..=2.5).contains(&best.points_per_s), "{best:?}");
        assert!((0.3..=0.7).contains(&best.widest_s), "{best:?}");
        let quarter = r.best_and_last(Kind::QuarterMile).unwrap().0.unwrap();
        let et = 300.0_f64.sqrt();
        assert!((quarter.time_s - et).abs() / et < 0.01, "{quarter:?}");
        // the distance the true speed covers in the time found: within 1 % of a quarter mile
        let covered = 0.5 * 8.8 * quarter.time_s.powi(2);
        assert!((covered - 1320.0).abs() / 1320.0 < 0.01, "{covered}");
        assert!(
            (quarter.trap_mph.unwrap() - 6.0 * et).abs() < 0.5,
            "{quarter:?}"
        );
        let eighth = r.best_and_last(Kind::EighthMile).unwrap().0.unwrap();
        assert!(
            (eighth.time_s - 150.0_f64.sqrt()).abs() < 0.05,
            "{eighth:?}"
        );
        // rolling runs: 30-60 in 5 s, 40-70 and 50-70 in 5 and 3.33 s
        for (kind, want) in [
            (Kind::From30To60, 5.0),
            (Kind::From40To70, 5.0),
            (Kind::From50To70, 20.0 / 6.0),
        ] {
            let run = r.best_and_last(kind).unwrap().0.unwrap();
            assert!((run.time_s - want).abs() < 0.05, "{kind:?} {run:?}");
        }
        // 60-0 at 20 mph a second: 3 s in 60 mph x 3 s / 2 = 132 ft
        let stop = r.best_and_last(Kind::SixtyToZero).unwrap().0.unwrap();
        assert!((stop.time_s - 3.0).abs() < 0.05, "{stop:?}");
        assert!((stop.feet.unwrap() - 132.0).abs() < 1.32, "{stop:?}");
        let w = lines(&r).join("\n");
        assert!(w.contains("0-60 mph: best 10.0 s (at 10 s; "), "{w}");
        assert!(
            w.contains("1/4 mile: best 17.3 s at 104 mph")
                && w.contains("60-0 mph: best 3.0 s in 132 ft"),
            "{w}"
        );
        assert!(w.contains("Road grade is not taken into account"), "{w}");
        assert!(w.contains("wheelspin and a locked wheel read in it"), "{w}");
        assert!(!w.contains("Left out"), "{w}");
    }

    #[test]
    fn a_run_with_a_dip_is_split_and_never_the_best() {
        // 0 to 60 at 6 mph a second, but at 30 mph the speed falls back 3 mph for a second before going on
        let text = rows(30.0, |t| match t {
            t if t <= 5.0 => 0.0,
            t if t <= 10.0 => 6.0 * (t - 5.0),
            t if t <= 11.0 => 30.0 - 3.0 * (t - 10.0),
            t => (27.0 + 6.0 * (t - 11.0)).min(65.0),
        });
        let s = series(&text).unwrap();
        let r = find(&s, &Basis::as_read("test")).unwrap();
        let (best, last) = r.best_and_last(Kind::ZeroTo60).unwrap();
        assert!(best.is_none() && last.split, "{last:?}");
        let w = lines(&r).join("\n");
        assert!(
            w.contains("0-60 mph: no clean run (1 found, each split or with too few rows to time it well), last 11.5 s"),
            "{w}"
        );
        // a rolling 30-60 that started before the dip fell back under 30: no run from that start; one from the next
        let rolls: Vec<&Run> = r
            .runs
            .iter()
            .filter(|x| x.kind == Kind::From30To60)
            .collect();
        assert_eq!(rolls.len(), 1, "{rolls:?}");
        assert!(
            !rolls[0].split && (rolls[0].start_s - 11.5).abs() < 0.05,
            "{rolls:?}"
        );
        // the vehicle reading 10 % low on taller tires: corrected, 0-60 comes sooner than on the speed as read
        let corrected = Basis {
            speed_factor: 1.1,
            ..Basis::as_read("test")
        };
        let r2 = find(&s, &corrected).unwrap();
        assert!(r2.best_and_last(Kind::ZeroTo60).unwrap().1.time_s < last.time_s - 0.5);
    }

    /// One step of the reading (1 km/h) lower at a shift is no dip.
    #[test]
    fn a_shift_blip_of_one_step_is_not_a_dip() {
        let text = rows(20.0, |t| match t {
            t if t <= 5.0 => 0.0,
            // the row at 8.5 s reads one km/h under the one before it
            t if (t - 8.5).abs() < 1e-9 => 6.0 * 3.0 - 1.0 / KMH_PER_MPH,
            t => (6.0 * (t - 5.0)).min(65.0),
        });
        let r = found(&text);
        let best = r.best_and_last(Kind::ZeroTo60).unwrap().0.unwrap();
        assert!(!best.split && (best.time_s - 10.0).abs() < 0.1, "{best:?}");
    }

    /// A pull-away that settles at a cruise: launch to 35 mph, five minutes there, then 1 mph a second to 65. No 0-60,
    /// no 1/8 or 1/4 mile, and no rolling run: each ended when the speed stopped gaining, or ran past its limit.
    #[test]
    fn a_pull_away_that_settles_is_no_run() {
        let text = rows(400.0, |t| match t {
            t if t <= 5.0 => 0.0,
            t if t <= 5.0 + 35.0 / 6.0 => 6.0 * (t - 5.0),
            t if t <= 320.0 => 35.0,
            t => (35.0 + (t - 320.0)).min(65.0),
        });
        let r = found(&text);
        assert!(r.runs.is_empty(), "{:?}", r.runs);
        assert!(lines(&r)[0].contains("none found"));
    }

    /// One reading of 0 at a cruise (a wheel that locked for a moment, or a reading gone wrong): no launch, no stop,
    /// counted as left out. A time that is not a number is left out and counted, never timed.
    #[test]
    fn a_reading_past_what_a_vehicle_does_times_nothing() {
        let text = rows(30.0, |t| if (t - 15.0).abs() < 1e-9 { 0.0 } else { 60.0 });
        let r = found(&text);
        assert!(r.runs.is_empty(), "{:?}", r.runs);
        assert_eq!(r.implausible, 1);
        assert!(lines(&r)
            .join("\n")
            .contains("Left out: 1 speed reading past 1.2 g"));
        // a launch with a row whose time is not a number in it
        let mut text = rows(20.0, |t| {
            if t <= 5.0 {
                0.0
            } else {
                (6.0 * (t - 5.0)).min(65.0)
            }
        });
        text.push_str("NaN,30\n");
        let r = found(&text);
        let best = r.best_and_last(Kind::ZeroTo60).unwrap().0.unwrap();
        assert!((best.time_s - 10.0).abs() < 0.05, "{best:?}");
        assert_eq!(r.out_of_order, 1);
        assert!(!lines(&r).join("\n").contains("NaN"));
    }

    /// Glitches of several rows in a 97 km/h cruise (a dropout to 0 for six rows at two rows a second, and for eight
    /// at five) and a first reading of 255 km/h before a stand: no run is timed from any of them.
    #[test]
    fn a_glitch_of_several_rows_times_nothing() {
        let at = |per_s: f64, n: usize, kmh: &dyn Fn(usize) -> f64| {
            let mut text = String::from("time_s,\"Vehicle speed [km/h]\"\n");
            for i in 0..n {
                text.push_str(&format!("{:.3},{:.2}\n", i as f64 / per_s, kmh(i)));
            }
            found(&text)
        };
        for (per_s, n, from, len) in [(2.0, 120, 50, 6), (5.0, 300, 120, 8)] {
            let r = at(per_s, n, &|i| {
                if (from..from + len).contains(&i) {
                    0.0
                } else {
                    97.0
                }
            });
            assert!(r.runs.is_empty(), "{per_s}: {:?}", r.runs);
            assert_eq!(r.implausible, len);
        }
        let r = at(2.0, 60, &|i| if i == 0 { 255.0 } else { 0.0 });
        assert!(r.runs.is_empty() && r.implausible == 1, "{r:?}");
    }

    /// What a vehicle cannot do is no run, whatever the rows say: a 0-60 in 2 s, a 60-0 in 1 s or in 40 ft, a quarter
    /// mile in 5 s. A hard real one is kept: 0-60 in 3 s, 60-0 in 2.5 s in 120 ft.
    #[test]
    fn a_time_past_what_a_vehicle_does_is_no_run() {
        let r = |kind: Kind, time_s: f64, feet: Option<f64>| Run {
            kind,
            start_s: 0.0,
            time_s,
            split: false,
            rough: false,
            points_per_s: 20.0,
            widest_s: 0.05,
            feet,
            trap_mph: None,
        };
        assert!(!possible(&r(Kind::ZeroTo60, 2.0, None)));
        assert!(possible(&r(Kind::ZeroTo60, 3.0, None)));
        assert!(!possible(&r(Kind::SixtyToZero, 1.0, Some(100.0))));
        assert!(!possible(&r(Kind::SixtyToZero, 2.5, Some(40.0))));
        assert!(possible(&r(Kind::SixtyToZero, 2.5, Some(120.0))));
        assert!(!possible(&r(Kind::QuarterMile, 5.0, None)));
        assert!(possible(&r(Kind::QuarterMile, 12.0, None)));
        assert!(!possible(&r(Kind::From30To60, 1.0, None)));
        assert!(!possible(&r(Kind::ZeroTo60, f64::NAN, None)));
    }

    /// A run whose points are half its time apart or more is listed as too few rows and never the best: here a 30-60
    /// at 10 mph a second with 1.6 s between two of its rows.
    #[test]
    fn a_run_read_from_too_few_rows_is_never_the_best() {
        let mph = |t: f64| (20.0 + 10.0 * (t - 10.0)).clamp(20.0, 70.0);
        let mut text = String::from("time_s,\"Vehicle speed [km/h]\"\n");
        let mut t = 0.0_f64;
        while t <= 20.0 {
            text.push_str(&format!("{t:.1},{:.2}\n", mph(t) * KMH_PER_MPH));
            t = if (t - 12.2).abs() < 1e-9 {
                13.8
            } else {
                t + 0.2
            };
        }
        let r = found(&text);
        let (best, last) = r.best_and_last(Kind::From30To60).unwrap();
        assert!(best.is_none() && last.rough, "{last:?}");
        assert!((last.time_s - 3.0).abs() < 0.05, "{last:?}");
        assert!(lines(&r)
            .join("\n")
            .contains("too few rows to time it well"));
    }

    /// A pause for a shift does not end a run: 0 to 30 mph at 6 mph a second, a flat pause, then on to 60 at 1.8 mph a
    /// second (pauses of 1.0 and 1.5 s) or 1.5 mph a second (1.2 s): each still gives its 0-60.
    #[test]
    fn a_shift_pause_does_not_end_a_run() {
        for (pause, rate) in [(1.0, 1.8), (1.5, 1.8), (1.2, 1.5)] {
            let text = rows(40.0, |t| match t {
                t if t <= 2.0 => 0.0,
                t if t <= 7.0 => 6.0 * (t - 2.0),
                t if t <= 7.0 + pause => 30.0,
                t => (30.0 + rate * (t - 7.0 - pause)).min(65.0),
            });
            let r = found(&text);
            let best = r.best_and_last(Kind::ZeroTo60).unwrap().0.unwrap();
            let want = 5.0 + pause + 30.0 / rate;
            assert!((best.time_s - want).abs() < 0.1, "{pause} {rate}: {best:?}");
        }
    }

    /// A recording of GPS alone (no vehicle speed, no fuel trims) still has its runs in the summary.
    #[test]
    fn a_recording_of_gps_alone_has_its_runs() {
        let mut text = String::from(
            "time_s,\"GPS latitude [°]\",\"GPS longitude [°]\",\"GPS speed [km/h]\"\n",
        );
        let mut lat = 40.0;
        for i in 0..=400 {
            let t = i as f64 * 0.1;
            let mph = if t <= 5.0 {
                0.0
            } else {
                (6.0 * (t - 5.0)).min(90.0)
            };
            lat += mph * 0.1 / 3600.0 / 69.0;
            text.push_str(&format!(
                "{t:.1},{lat:.7},-100.0,{:.2}\n",
                mph * KMH_PER_MPH
            ));
        }
        let s = crate::drivelog::summarize(&text).unwrap();
        assert!(!s.trims && s.trip.is_none());
        let r = s.runs.unwrap();
        let best = r.best_and_last(Kind::ZeroTo60).unwrap().0.unwrap();
        assert!((best.time_s - 10.0).abs() < 0.15, "{best:?}");
    }

    /// GPS a fix a second, the recorder at two rows a second: each fix, standing or moving, counts once, timed halfway
    /// between the row that first shows it and the next, so the launch is not read late from a standing fix held on.
    /// The vehicle's own speed reads 10 % low and is not used.
    #[test]
    fn gps_speed_at_a_fix_a_second_is_used_when_recorded() {
        let mut text = String::from(
            "time_s,\"Vehicle speed [km/h]\",\"GPS latitude [°]\",\"GPS longitude [°]\",\"GPS speed [km/h]\"\n",
        );
        let launch = 10.3;
        let mph = |t: f64| {
            if t <= launch {
                0.0
            } else {
                (6.0 * (t - launch)).min(90.0)
            }
        };
        // distance north (miles) at time t, for the fix's position
        let miles = |t: f64| {
            let dt = (t - launch).max(0.0);
            let up = 15.0;
            if dt <= up {
                3.0 * dt * dt / 3600.0
            } else {
                (3.0 * up * up + 90.0 * (dt - up)) / 3600.0
            }
        };
        for i in 0..=120 {
            let t = i as f64 * 0.5;
            // the newest fix when the row's sweep ends (the next row): the receiver fixes at 0.37 s past each second
            let fix = (t + 0.5 - 0.37).floor() + 0.37;
            text.push_str(&format!(
                "{t:.1},{:.2},{:.7},-100.0,{:.2}\n",
                mph(t) * 0.9 * KMH_PER_MPH,
                40.0 + miles(fix) / 69.0,
                mph(fix) * KMH_PER_MPH
            ));
        }
        let r = found(&text);
        assert!(r.gps && r.speed_from == "GPS speed", "{r:?}");
        let best = r.best_and_last(Kind::ZeroTo60).unwrap().0.unwrap();
        assert!((best.time_s - 10.0).abs() < 0.15, "{best:?}");
        assert!((0.9..=1.1).contains(&best.points_per_s), "{best:?}");
        let w = lines(&r).join("\n");
        assert!(
            w.contains("Timed on GPS speed") && w.contains("GPS fixes a second"),
            "{w}"
        );
        assert!(!w.contains("wheelspin"), "{w}");
    }
}
