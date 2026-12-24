//! A rough dyno from a pull (ICA-122): wheel horsepower and torque against engine speed worked out from how fast the
//! vehicle accelerates (power = (mass x acceleration + air drag + rolling resistance) x speed), the standard physics of an
//! inertia dyno, written fresh. It is an estimate, and every result says so: it is good for "did this change gain power"
//! when the same road, load and weather are used, not for a number to quote.
//!
//! - **Input.** A pull is rows of (time, engine speed, road speed). Road speed is the vehicle's own reading (PID 0D, in
//!   1 km/h steps, times the saved tires' factor) or GPS speed, or, when the gear is known (`derived::Drivetrain`: the
//!   transmission and axle ratios and tires entered for the vehicle, ICA-119) and holds for the pull, worked out from
//!   engine speed, which has no 1 km/h steps.
//! - **Vehicle.** Weight with driver and fuel, frontal area, drag coefficient and rolling resistance are entered and kept
//!   per vehicle in `dyno.toml` in its folder (`Setup`). Nothing is guessed except the rolling resistance's usual value.
//! - **Correction.** An SAE J1349-style factor from intake air temperature and barometric pressure (PIDs 0F and 33, read
//!   once before the pull): `CF = (99 / baro kPa) x sqrt((IAT + 273.15) / 298.15)`. Humidity is not read (dry air is
//!   taken), and the factor is for a naturally aspirated engine. Without both values the power is not corrected, and says so.
//! - **Error band.** Each run states one, as a share of its power: 5 % for the entered mass, drag and drivetrain inertia
//!   (a rough sum, not a measurement), added in quadrature to what the speed's step size does to the acceleration over the
//!   smoothing window. Two runs differing by less than their bands together have not shown a difference.
//! - **Runs** are kept in the vehicle's `Dyno` folder, one file each, and overlaid with `compare`. Pulls are also found
//!   in drive logs (`pulls_in_series`): stretches where the engine speed climbs fast.
//!
//! Only reads: the recorder asks for engine speed and road speed (`record_pull`), values Icarus already reads, and
//! nothing is sent to the vehicle that is not a read. A pull is done on a closed course, and never past the rev limiter.
//! The saved rev limit only stops the recording `STOP_BELOW_LIMIT_RPM` under it and leaves the points near it out of
//! the curve: it cannot stop the driver, who lifts. The simulated pulls in the tests are a self-consistency check of
//! the arithmetic (they share its force model), not a validation: repeat real runs agreeing within their bands, and a
//! real pull on a known vehicle, are still to be shown.

use crate::derived::Drivetrain;
use crate::drivelog::{wot, Series};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const SETUP_FILE: &str = "dyno.toml";
pub const RUNS_DIR: &str = "Dyno";
pub const ROUGH: &str =
    "This is a rough estimate from how the vehicle accelerates, not a dyno measurement: use it to \
compare runs of the same road, load and weather, never as a number to quote.";
pub const SAFETY: &str =
    "Pull only on a closed course or other place where it is legal and safe, from a steady low \
speed in one gear, and never run past the rev limiter: lift before the engine speed reaches it.";

const G: f64 = 9.806_65;
const LB_KG: f64 = 0.453_592_37;
const FT2_M2: f64 = 0.092_903_04;
const HP_W: f64 = 745.699_87;
/// Share of the power's value the entered mass, drag and inertia can be off by, in percent.
pub const MODEL_BAND_PCT: f64 = 5.0;
/// Engine speed bins (rpm) a run is reported in.
pub const BIN_RPM: f64 = 100.0;
/// The speed's resolution when it is the vehicle's own reading (PID 0D: whole km/h), in m/s.
const KMH_STEP_MS: f64 = 1.0 / 3.6;
/// Speed from the rpm: a smooth value, so a short window will do (seconds).
const WINDOW_RPM_S: f64 = 1.0;
/// Speed read in steps: a longer window (seconds).
const WINDOW_STEP_S: f64 = 2.0;
/// A stretch of rising engine speed is a pull when it climbs at least this fast (rpm a second), this far, this long.
pub const MIN_RISE_RPM_S: f64 = 200.0;
pub const MIN_SPAN_RPM: f64 = 1000.0;
pub const MIN_PULL_S: f64 = 2.5;
const GAP_S: f64 = 2.0;
/// Points this close under a set rev limit are left out (the fuel cut comes first).
const LIMIT_MARGIN_RPM: f64 = 150.0;
/// A pull holds at most this many rows (a real one, even at a fast link's rate, is a few hundred): more is not a pull,
/// and keeps a hand-made or very long log from taking long.
pub const MAX_PULL_ROWS: usize = 2000;
/// The rev limit is kept clear of by this much when recording: the recording stops there.
pub const STOP_BELOW_LIMIT_RPM: f64 = 300.0;
/// Longest a label is kept in a run's file name.
const LABEL_FILE_CHARS: usize = 40;

/// What a vehicle's pulls need: entered by me, kept per VIN.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Setup {
    /// The vehicle with driver and fuel, pounds.
    pub weight_lb: f64,
    /// Frontal area, square feet.
    pub frontal_area_ft2: f64,
    /// Drag coefficient.
    pub cd: f64,
    /// Rolling resistance coefficient (0.012 for road tires on pavement).
    #[serde(default = "default_crr")]
    pub rolling_resistance: f64,
    /// Rotating parts (wheels, driveline) count as this much extra mass, percent.
    #[serde(default = "default_rotating")]
    pub rotating_pct: f64,
    /// The engine's rev limiter, rpm: a pull recording stops well short of it, and points near it are left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rpm_limit: Option<f64>,
}

fn default_crr() -> f64 {
    0.012
}
fn default_rotating() -> f64 {
    5.0
}

impl Setup {
    pub fn check(&self) -> Result<(), String> {
        let in_range = |v: f64, lo: f64, hi: f64, what: &str| {
            if v.is_finite() && (lo..=hi).contains(&v) {
                Ok(())
            } else {
                Err(format!("{what} {v} is outside {lo} to {hi}"))
            }
        };
        in_range(self.weight_lb, 1000.0, 20000.0, "weight (pounds)")?;
        in_range(
            self.frontal_area_ft2,
            5.0,
            60.0,
            "frontal area (square feet)",
        )?;
        in_range(self.cd, 0.1, 1.5, "drag coefficient")?;
        in_range(self.rolling_resistance, 0.004, 0.05, "rolling resistance")?;
        in_range(self.rotating_pct, 0.0, 20.0, "rotating mass (percent)")?;
        if let Some(l) = self.rpm_limit {
            in_range(l, 2000.0, 12000.0, "rev limit (rpm)")?;
        }
        Ok(())
    }

    /// The setup kept in the vehicle's folder `dir`; None when none was entered.
    pub fn load(dir: &Path) -> Result<Option<Setup>, String> {
        let f = dir.join(SETUP_FILE);
        let text = match std::fs::read_to_string(&f) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("{}: {e}", f.display())),
        };
        let s: Setup = toml::from_str(&text).map_err(|e| format!("{}: {e}", f.display()))?;
        s.check().map_err(|e| format!("{}: {e}", f.display()))?;
        Ok(Some(s))
    }

    pub fn save(&self, dir: &Path) -> Result<PathBuf, String> {
        crate::guest::writes("a vehicle's dyno setup")?;
        self.check()?;
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let f = dir.join(SETUP_FILE);
        let body = toml::to_string(self).map_err(|e| e.to_string())?;
        let tmp = f.with_extension("tmp");
        std::fs::write(
            &tmp,
            format!("# Icarus: what this vehicle's dyno pulls need (entered by me; pounds, square feet).\n{body}"),
        )
        .and_then(|_| std::fs::rename(&tmp, &f))
        .map_err(|e| format!("{}: {e}", f.display()))?;
        Ok(f)
    }
}

/// One row of a pull.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub t: f64,
    pub rpm: f64,
    /// Road speed, km/h: the vehicle's own reading, or GPS speed (see `Pull::gps`).
    pub kmh: f64,
}

/// A pull: rows, the air it was made in, and where the speed came from.
#[derive(Clone, Debug, PartialEq)]
pub struct Pull {
    pub samples: Vec<Sample>,
    pub iat_c: Option<f64>,
    pub baro_kpa: Option<f64>,
    /// The speed is GPS speed (real, no tire factor, no 1 km/h steps).
    pub gps: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub rpm: f64,
    pub hp: f64,
    pub lbft: f64,
}

/// A run's result, kept as one file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Run {
    pub label: String,
    pub date: String,
    /// "engine speed and the gear's ratios", "the vehicle's speed reading" or "GPS speed".
    pub speed_from: String,
    /// The gear (1 is first) when worked out from its ratio.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gear: Option<usize>,
    /// The J1349-style factor applied (1.0 when not corrected).
    pub correction: f64,
    pub corrected: bool,
    pub weight_lb: f64,
    pub points: Vec<Point>,
    pub peak_hp: f64,
    pub peak_hp_rpm: f64,
    pub peak_lbft: f64,
    pub peak_lbft_rpm: f64,
    /// The stated error, percent of power.
    pub band_pct: f64,
    #[serde(default)]
    pub notes: Vec<String>,
}

/// The J1349-style correction factor, None without both inputs.
pub fn correction_factor(iat_c: Option<f64>, baro_kpa: Option<f64>) -> Option<f64> {
    let (t, p) = (iat_c?, baro_kpa?);
    if !(t.is_finite() && p.is_finite()) || p < 50.0 || !(-40.0..=80.0).contains(&t) {
        return None;
    }
    Some(((99.0 / p) * ((t + 273.15) / 298.15).sqrt()).clamp(0.8, 1.3))
}

/// The gear a pull held by ratio, if one did, with the drivetrain's help.
fn gear_of(pull: &Pull, d: &Drivetrain) -> Option<usize> {
    let cands: Vec<Option<usize>> = pull
        .samples
        .iter()
        .map(|s| {
            // the drivetrain wants the vehicle's own reading: undo the tire factor on a speed that is real already
            let read = if pull.gps {
                s.kmh / d.speed_factor
            } else {
                s.kmh
            };
            d.candidate(s.rpm, read)
        })
        .collect();
    let held = crate::derived::held_runs(&cands);
    let mut counts = std::collections::BTreeMap::new();
    for g in held.iter().flatten() {
        *counts.entry(*g).or_insert(0usize) += 1;
    }
    let (g, n) = counts.into_iter().max_by_key(|(_, n)| *n)?;
    (n * 10 >= pull.samples.len() * 6).then_some(g)
}

/// Works a pull into a run: `setup` from the vehicle's folder, `drivetrain` (its gearing and tires) when entered. The
/// speed's source is the gear's ratio when it holds, else GPS, else the vehicle's reading corrected by `drivetrain`'s
/// factor when there is one.
pub fn analyze(
    pull: &Pull,
    setup: &Setup,
    drivetrain: Option<&Drivetrain>,
    label: &str,
    date: &str,
) -> Result<Run, String> {
    setup.check()?;
    if pull.samples.len() < 8 {
        return Err("too few readings in this pull (at least 8 are needed)".into());
    }
    if pull.samples.len() > MAX_PULL_ROWS {
        return Err(format!(
            "too many readings in this pull ({}; at most {MAX_PULL_ROWS}): that is not one pull",
            pull.samples.len()
        ));
    }
    if pull
        .samples
        .iter()
        .any(|s| !(s.t.is_finite() && s.rpm.is_finite() && s.kmh.is_finite()))
        || pull.samples.windows(2).any(|w| w[1].t < w[0].t)
    {
        return Err("the readings of this pull are not numbers in time order".into());
    }
    let mut notes = vec![ROUGH.to_string()];
    let gear = drivetrain.and_then(|d| gear_of(pull, d));
    let (speeds, speed_from, step_ms, window): (Vec<f64>, &str, f64, f64) = match (gear, drivetrain)
    {
        (Some(g), Some(d)) => {
            let circ = 1609.344 / d.revs_per_mile;
            let ratio = d.ratios[g - 1] * d.axle;
            (
                pull.samples
                    .iter()
                    .map(|s| s.rpm * circ / (ratio * 60.0))
                    .collect(),
                "engine speed and the gear's ratios",
                0.0,
                WINDOW_RPM_S,
            )
        }
        _ if pull.gps => (
            pull.samples.iter().map(|s| s.kmh / 3.6).collect(),
            "GPS speed",
            0.1 / 3.6,
            WINDOW_STEP_S,
        ),
        _ => {
            let f = drivetrain.map(|d| d.speed_factor).unwrap_or(1.0);
            if drivetrain.is_none() {
                notes.push("No tires or gearing are entered for this vehicle, so its speed reading is used as it is: wrong tires make every number wrong.".into());
            } else {
                notes.push("No single gear held by ratio, so the speed is the vehicle's own reading (whole km/h steps), which is coarser.".into());
            }
            (
                pull.samples.iter().map(|s| s.kmh * f / 3.6).collect(),
                "the vehicle's speed reading",
                KMH_STEP_MS * f,
                WINDOW_STEP_S,
            )
        }
    };
    let cf = correction_factor(pull.iat_c, pull.baro_kpa);
    if cf.is_none() {
        notes.push(
            "Not corrected for air: intake air temperature or barometric pressure was not read."
                .into(),
        );
    } else {
        notes.push("Corrected to 99 kPa dry air at 77 F (SAE J1349 style; humidity not read, naturally aspirated engine assumed).".into());
    }
    let rho = match (pull.iat_c, pull.baro_kpa) {
        (Some(t), Some(p)) if p > 50.0 => p * 1000.0 / (287.05 * (t + 273.15)),
        _ => 1.225,
    };
    notes.push(
        "The road is taken as level: its slope is not read, and 1 % of climb is worth about 5 % of the power in 3rd gear \
         (it reads low uphill, high downhill)."
            .into(),
    );
    let m = setup.weight_lb * LB_KG;
    let m_eff = m * (1.0 + setup.rotating_pct / 100.0);
    let cda = setup.cd * setup.frontal_area_ft2 * FT2_M2;
    let t: Vec<f64> = pull.samples.iter().map(|s| s.t).collect();
    let t0 = t[0];
    // sums over a window from prefix sums (time from the first row), so each row costs a search, not a scan
    let (mut ps_t, mut ps_v, mut ps_tt, mut ps_tv) = (vec![0.0], vec![0.0], vec![0.0], vec![0.0]);
    for (x, v) in t.iter().zip(&speeds) {
        let x = x - t0;
        ps_t.push(ps_t.last().unwrap() + x);
        ps_v.push(ps_v.last().unwrap() + v);
        ps_tt.push(ps_tt.last().unwrap() + x * x);
        ps_tv.push(ps_tv.last().unwrap() + x * v);
    }
    let mut pts: Vec<(f64, f64, f64)> = vec![]; // rpm, wheel hp, acceleration
    for i in 0..t.len() {
        // acceleration: slope of speed over the window around this row
        let lo = t.partition_point(|&x| x < t[i] - window / 2.0);
        let hi = t.partition_point(|&x| x <= t[i] + window / 2.0);
        if hi < lo + 3 {
            continue;
        }
        let n = (hi - lo) as f64;
        let (st, sv) = (ps_t[hi] - ps_t[lo], ps_v[hi] - ps_v[lo]);
        let (mt, mv) = (st / n, sv / n);
        let var = ps_tt[hi] - ps_tt[lo] - n * mt * mt;
        if var <= 1e-9 {
            continue;
        }
        let a = (ps_tv[hi] - ps_tv[lo] - n * mt * mv) / var;
        let v = mv;
        if a <= 0.0 || v < 3.0 {
            continue;
        }
        if setup
            .rpm_limit
            .is_some_and(|l| pull.samples[i].rpm >= l - LIMIT_MARGIN_RPM)
        {
            continue;
        }
        let force = m_eff * a + 0.5 * rho * cda * v * v + setup.rolling_resistance * m * G;
        pts.push((pull.samples[i].rpm, force * v / HP_W * cf.unwrap_or(1.0), a));
    }
    if pts.len() < 5 {
        return Err("no stretch of this pull is accelerating: nothing to work out".into());
    }
    let mean_a = pts.iter().map(|p| p.2).sum::<f64>() / pts.len() as f64;
    let mut bins: std::collections::BTreeMap<i64, (f64, f64, usize)> = Default::default();
    for (rpm, hp, _) in &pts {
        let k = (rpm / BIN_RPM).round() as i64;
        let e = bins.entry(k).or_default();
        e.0 += rpm;
        e.1 += hp;
        e.2 += 1;
    }
    let points: Vec<Point> = bins
        .values()
        .filter(|b| b.2 >= 2)
        .map(|(r, h, n)| {
            let (rpm, hp) = (r / *n as f64, h / *n as f64);
            Point {
                rpm,
                hp,
                lbft: hp * 5252.0 / rpm,
            }
        })
        .collect();
    if points.len() < 3 {
        return Err("this pull covers too little of the rev range to draw a curve".into());
    }
    let peak = |f: fn(&Point) -> f64| {
        points
            .iter()
            .max_by(|a, b| f(a).total_cmp(&f(b)))
            .copied()
            .unwrap()
    };
    let (ph, pt) = (peak(|p| p.hp), peak(|p| p.lbft));
    let accel_pct = if step_ms > 0.0 {
        step_ms / window / mean_a * 100.0
    } else {
        0.0
    };
    let band = (MODEL_BAND_PCT.powi(2) + accel_pct.powi(2)).sqrt();
    Ok(Run {
        label: label.to_string(),
        date: date.to_string(),
        speed_from: speed_from.to_string(),
        gear,
        correction: cf.unwrap_or(1.0),
        corrected: cf.is_some(),
        weight_lb: setup.weight_lb,
        points,
        peak_hp: ph.hp,
        peak_hp_rpm: ph.rpm,
        peak_lbft: pt.lbft,
        peak_lbft_rpm: pt.rpm,
        band_pct: band,
        notes,
    })
}

impl Run {
    /// The run in words: peaks, the curve in 500 rpm steps, the band, and what it is.
    pub fn words(&self) -> String {
        let mut s = format!(
            "{} ({})\n  Peak wheel power {:.0} hp at {:.0} rpm, peak torque {:.0} lb-ft at {:.0} rpm, each within about {:.0} % (the error band).\n  Speed from {}{}; weight {:.0} lb; air correction x{:.3}{}.\n",
            self.label,
            self.date,
            self.peak_hp,
            self.peak_hp_rpm,
            self.peak_lbft,
            self.peak_lbft_rpm,
            self.band_pct,
            self.speed_from,
            self.gear.map(|g| format!(" (gear {g})")).unwrap_or_default(),
            self.weight_lb,
            self.correction,
            if self.corrected { "" } else { " (not corrected)" },
        );
        s.push_str("  rpm    hp  lb-ft\n");
        let mut next = 0.0;
        for p in &self.points {
            if p.rpm >= next {
                s.push_str(&format!("  {:>4.0} {:>5.0} {:>6.0}\n", p.rpm, p.hp, p.lbft));
                next = (p.rpm / 500.0).floor() * 500.0 + 500.0;
            }
        }
        for n in &self.notes {
            s.push_str(&format!("  Note: {n}\n"));
        }
        s
    }

    /// Power at an engine speed, linear between the points; None outside the run's range.
    pub fn hp_at(&self, rpm: f64) -> Option<f64> {
        self.points.windows(2).find_map(|w| {
            (w[0].rpm..=w[1].rpm).contains(&rpm).then(|| {
                let f = (rpm - w[0].rpm) / (w[1].rpm - w[0].rpm).max(1e-9);
                w[0].hp + f * (w[1].hp - w[0].hp)
            })
        })
    }

    pub fn save(&self, dir: &Path) -> Result<PathBuf, String> {
        crate::guest::writes("a dyno run")?;
        let runs = dir.join(RUNS_DIR);
        std::fs::create_dir_all(&runs).map_err(|e| format!("{}: {e}", runs.display()))?;
        let stamp: String = self.date.chars().filter(|c| c.is_ascii_digit()).collect();
        let name: String = self
            .label
            .chars()
            .take(LABEL_FILE_CHARS)
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let mut f = runs.join(format!("{stamp}-{name}.toml"));
        let mut n = 2;
        while f.exists() {
            f = runs.join(format!("{stamp}-{name}-{n}.toml"));
            n += 1;
        }
        let body = toml::to_string(self).map_err(|e| e.to_string())?;
        // written whole under another name and renamed, so a failed write never leaves half a run
        let tmp = f.with_extension("tmp");
        std::fs::write(
            &tmp,
            format!("# Icarus: a rough dyno run (an estimate with a stated error band).\n{body}"),
        )
        .and_then(|_| std::fs::rename(&tmp, &f))
        .map_err(|e| format!("{}: {e}", f.display()))?;
        Ok(f)
    }

    /// A run read back must be usable: numbers that are numbers, and a curve to compare.
    pub fn check(&self) -> Result<(), String> {
        let ok = |v: f64| v.is_finite();
        if self.points.len() < 3 {
            return Err("fewer than 3 points".into());
        }
        if !self
            .points
            .iter()
            .all(|p| ok(p.rpm) && ok(p.hp) && ok(p.lbft) && p.rpm > 0.0)
        {
            return Err("a point is not a number".into());
        }
        if !self.points.windows(2).all(|w| w[0].rpm < w[1].rpm) {
            return Err("the points are not in rising engine speed order".into());
        }
        if ![
            self.peak_hp,
            self.peak_hp_rpm,
            self.peak_lbft,
            self.peak_lbft_rpm,
            self.weight_lb,
            self.correction,
        ]
        .into_iter()
        .all(ok)
            || !ok(self.band_pct)
            || self.band_pct < 0.0
        {
            return Err("a peak, the weight, the correction or the band is not a number".into());
        }
        Ok(())
    }

    pub fn load(file: &Path) -> Result<Run, String> {
        let t = std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
        let r: Run = toml::from_str(&t).map_err(|e| format!("{}: {e}", file.display()))?;
        r.check().map_err(|e| format!("{}: {e}", file.display()))?;
        Ok(r)
    }
}

/// The runs kept in a vehicle's folder, oldest first, with their files.
pub fn runs_in(dir: &Path) -> Vec<(PathBuf, Run)> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir.join(RUNS_DIR))
        .map(|d| {
            d.flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "toml"))
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    files
        .into_iter()
        .filter_map(|f| Run::load(&f).ok().map(|r| (f, r)))
        .collect()
}

/// Two runs side by side (`before`, `after`): power every 500 rpm both cover, the change, and whether it is bigger than
/// the two runs' error bands together.
pub fn compare(before: &Run, after: &Run) -> String {
    let band = (before.band_pct.powi(2) + after.band_pct.powi(2)).sqrt();
    let mut s = format!(
        "{} -> {}\n  rpm  before  after  change\n",
        before.label, after.label
    );
    let first = |r: &Run| r.points.first().map(|p| p.rpm).unwrap_or(0.0);
    let last = |r: &Run| r.points.last().map(|p| p.rpm).unwrap_or(0.0);
    let (lo, hi) = (
        first(before).max(first(after)),
        last(before).min(last(after)),
    );
    let mut r = (lo / 500.0).ceil() * 500.0;
    let mut diffs = vec![];
    while r <= hi {
        if let Some((a, b)) = before.hp_at(r).zip(after.hp_at(r)) {
            s.push_str(&format!(
                "  {r:>4.0} {a:>6.0} {b:>6.0} {:>+6.1} hp ({:+.1} %)\n",
                b - a,
                (b - a) / a * 100.0
            ));
            diffs.push((b - a) / a * 100.0);
        }
        r += 500.0;
    }
    if diffs.is_empty() {
        s.push_str("  The runs share no engine speeds: nothing to compare.\n");
        return s;
    }
    let mean = diffs.iter().sum::<f64>() / diffs.len() as f64;
    s.push_str(&format!(
        "  Peak {:.0} hp -> {:.0} hp. On average {mean:+.1} % over the shared range; the two runs' error bands together are about {band:.0} %: {}\n",
        before.peak_hp,
        after.peak_hp,
        if mean.abs() > band {
            "the change is larger than the error, but still an estimate."
        } else {
            "the change is within the error: these runs have not shown a difference."
        }
    ));
    s.push_str(&format!("  {ROUGH}\n"));
    s
}

/// Pulls in a recording: stretches where engine speed climbs steadily (at full throttle too, when the log has the
/// throttle or pedal), `MIN_RISE_RPM_S` or faster, over `MIN_SPAN_RPM` or more and `MIN_PULL_S` or longer. Speed is GPS
/// speed when the log has it and `prefer_gps`, else the vehicle's own. `floored` is what counts as full throttle, the
/// vehicle's own (`wot::Options::of_vehicle`).
pub fn pulls_in_series(s: &Series, prefer_gps: bool, floored: &wot::Options) -> Vec<Pull> {
    climbs(s, prefer_gps, Some(floored))
}

/// Why a recording has no pull in it, in words: the engine speed never climbed that way, or it did with the throttle and
/// the pedal short of what counts as full.
pub fn no_pull_words(s: &Series, prefer_gps: bool, floored: &wot::Options) -> String {
    let part = climbs(s, prefer_gps, None).len();
    if part == 0 {
        return format!(
            "it needs engine speed and vehicle speed, with the engine speed climbing at least {MIN_SPAN_RPM:.0} rpm, \
             {MIN_RISE_RPM_S:.0} rpm a second"
        );
    }
    let w = wot::of_series(s, *floored);
    format!(
        "the engine speed climbs like a pull {part} time{}, but not at full throttle ({}); {}{}",
        if part == 1 { "" } else { "s" },
        w.rule(),
        w.reached(),
        w.pedal_advice()
            .map(|a| format!(". {a}"))
            .unwrap_or_default()
    )
}

/// How far from a pull (seconds) its air is read: both values are asked for in turn, a minute or so apart.
const AIR_AROUND_S: f64 = 90.0;

/// The air a pull from `from` to `to` was made in, by column `c`: the mean of its readings then and up to `AIR_AROUND_S`
/// either side, else the reading nearest in time. A drive's own mean is another air: over a pass the pressure moves by a
/// tenth, and the intake is hot after every stop (ICA-270).
fn air_at(s: &Series, c: Option<usize>, from: f64, to: f64) -> Option<f64> {
    // (the reading, how long before or after the pull)
    let read: Vec<(f64, f64)> = s.cols[c?]
        .iter()
        .zip(&s.t)
        .filter_map(|(v, t)| Some(((*v)?, (from - t).max(t - to).max(0.0))))
        .collect();
    let near: Vec<f64> = read
        .iter()
        .filter(|r| r.1 <= AIR_AROUND_S)
        .map(|r| r.0)
        .collect();
    if near.is_empty() {
        return read.iter().min_by(|a, b| a.1.total_cmp(&b.1)).map(|r| r.0);
    }
    Some(near.iter().sum::<f64>() / near.len() as f64)
}

/// The climbs of `pulls_in_series`; with no `floored`, whatever the throttle and the pedal read.
fn climbs(s: &Series, prefer_gps: bool, floored: Option<&wot::Options>) -> Vec<Pull> {
    let rpm = s.find(&["engine speed"]);
    let own = s.find(&["vehicle speed"]);
    let gps = s
        .names
        .iter()
        .position(|n| n.eq_ignore_ascii_case("GPS speed [km/h]"));
    let speed = if prefer_gps { gps.or(own) } else { own.or(gps) };
    let (Some(rpm), Some(speed)) = (rpm, speed) else {
        return vec![];
    };
    let use_gps = Some(speed) == gps;
    let throttle = s.find(&["throttle position"]);
    // the pedal's own sensor, not a module's value of the same name read now and then
    let pedal = s
        .find(&["accelerator pedal position d"])
        .or_else(|| s.find(&["accelerator pedal position"]))
        .or_else(|| s.find(&["accelerator pedal"]));
    let col_at = |c: Option<usize>, i: usize| c.and_then(|c| s.cols[c][i]);
    // Some(false): the log has a throttle or pedal and it is not wide open here
    let full = |i: usize| {
        let o = floored?;
        match (col_at(throttle, i), col_at(pedal, i)) {
            (None, None) => None,
            (a, b) => Some(a.is_some_and(|x| x >= o.throttle) || b.is_some_and(|x| x >= o.pedal)),
        }
    };
    let (iat, baro) = (s.find(&["intake air temp"]), s.find(&["barometric"]));
    let mut out = vec![];
    let mut cur: Vec<usize> = vec![];
    let mut peak = 0.0f64;
    let flush = |cur: &mut Vec<usize>, out: &mut Vec<Pull>| {
        let rows = std::mem::take(cur);
        if let (Some(&a), Some(&b)) = (rows.first(), rows.last()) {
            let (r0, r1) = (s.cols[rpm][a].unwrap_or(0.0), s.cols[rpm][b].unwrap_or(0.0));
            let dt = s.t[b] - s.t[a];
            if rows.len() <= MAX_PULL_ROWS
                && dt >= MIN_PULL_S
                && r1 - r0 >= MIN_SPAN_RPM
                && (r1 - r0) / dt >= MIN_RISE_RPM_S
            {
                out.push(Pull {
                    samples: rows
                        .iter()
                        .map(|&i| Sample {
                            t: s.t[i],
                            rpm: s.cols[rpm][i].unwrap_or(0.0),
                            kmh: s.cols[speed][i].unwrap_or(0.0),
                        })
                        .collect(),
                    iat_c: air_at(s, iat, s.t[a], s.t[b]),
                    baro_kpa: air_at(s, baro, s.t[a], s.t[b]),
                    gps: use_gps,
                });
            }
        }
    };
    for i in 0..s.t.len() {
        let (Some(r), Some(_)) = (s.cols[rpm][i], s.cols[speed][i]) else {
            flush(&mut cur, &mut out);
            peak = 0.0;
            continue;
        };
        let gap = cur.last().is_some_and(|&l| s.t[i] - s.t[l] > GAP_S);
        let off = full(i) == Some(false);
        let dropped = !cur.is_empty() && r < peak - 150.0;
        if gap || off || dropped {
            flush(&mut cur, &mut out);
            peak = 0.0;
        }
        if !off {
            peak = peak.max(r);
            cur.push(i);
        }
    }
    flush(&mut cur, &mut out);
    out
}

/// The pull in a live recording that covers the most engine speed, trimmed to its climb (the recording may hold some
/// idle before and a lift after).
pub fn best_stretch(pull: &Pull) -> Option<Pull> {
    let s = Series {
        t: pull.samples.iter().map(|x| x.t).collect(),
        names: vec!["Engine speed [rpm]".into(), "Vehicle speed [km/h]".into()],
        cols: vec![
            pull.samples.iter().map(|x| Some(x.rpm)).collect(),
            pull.samples.iter().map(|x| Some(x.kmh)).collect(),
        ],
        ..Default::default()
    };
    climbs(&s, false, None)
        .into_iter()
        .map(|mut p| {
            p.iat_c = pull.iat_c;
            p.baro_kpa = pull.baro_kpa;
            p.gps = pull.gps;
            p
        })
        .max_by(|a, b| span(a).total_cmp(&span(b)))
}

fn span(p: &Pull) -> f64 {
    let r = p.samples.iter().map(|s| s.rpm);
    r.clone().fold(0.0, f64::max) - r.fold(f64::MAX, f64::min)
}

/// Records a pull: engine speed and road speed (GPS speed from `gps` instead, when it gives one) as fast as the link
/// answers, until the engine speed has risen `MIN_SPAN_RPM` and fallen back 400 rpm, `stop` says so, `max_s` passes, or
/// the engine speed gets within 300 rpm of the rev limit `limit` (it stops there: it is not for running up to it).
/// The speed comes from one source for the whole pull (GPS if it gave one on the first row, else the vehicle's own).
/// Only service 01 reads, which Icarus does everywhere else; nothing is written.
pub fn record_pull(
    link: &mut dyn crate::link::Link,
    gps: Option<&dyn Fn() -> Option<f64>>,
    limit: Option<f64>,
    max_s: f64,
    stop: &dyn Fn() -> bool,
) -> Result<Pull, String> {
    use crate::j1979;
    let read = |link: &mut dyn crate::link::Link, p: u8| {
        j1979::read(link, p)
            .ok()
            .and_then(|r| r.first().map(|x| x.value))
    };
    let iat_c = read(link, 0x0F);
    let baro_kpa = read(link, 0x33);
    let start = std::time::Instant::now();
    let mut samples: Vec<Sample> = vec![];
    let (mut lo, mut hi) = (f64::MAX, 0.0f64);
    // one source for the whole pull, decided by the first row: GPS when it gives a speed then, else the vehicle's own;
    // a row without the chosen source is left out, never filled from the other
    let mut used_gps: Option<bool> = None;
    while !stop() && start.elapsed().as_secs_f64() <= max_s {
        let all = if link.obd_on_uds() {
            crate::j1979_2::read_many(link, &[0x0C, 0x0D])
        } else {
            j1979::read_many(link, &[0x0C, 0x0D])
        }
        .map_err(|e| e.to_string())?;
        let value = |p: u8| {
            all.iter()
                .find(|(q, _)| *q == p)
                .and_then(|(_, r)| r.first())
                .map(|x| x.value)
        };
        let from_gps = gps.and_then(|g| g());
        let use_gps = *used_gps.get_or_insert(from_gps.is_some());
        let speed = if use_gps { from_gps } else { value(0x0D) };
        if let (Some(rpm), Some(kmh)) = (value(0x0C), speed) {
            samples.push(Sample {
                t: start.elapsed().as_secs_f64(),
                rpm,
                kmh,
            });
            lo = lo.min(rpm);
            hi = hi.max(rpm);
            if limit.is_some_and(|l| rpm >= l - STOP_BELOW_LIMIT_RPM)
                || (hi - lo >= MIN_SPAN_RPM && rpm < hi - 400.0)
            {
                break;
            }
        }
    }
    Ok(Pull {
        samples,
        iat_c,
        baro_kpa,
        gps: used_gps.unwrap_or(false),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ICA-270: a pull is corrected for the air it was made in, not for the whole drive's.
    #[test]
    fn a_pulls_air_is_read_around_it() {
        let s = Series {
            t: vec![0.0, 100.0, 1000.0, 1010.0, 2000.0],
            names: vec!["Barometric pressure [kPa]".into()],
            cols: vec![vec![Some(90.0), Some(88.0), Some(80.0), None, Some(70.0)]],
            ..Default::default()
        };
        assert_eq!(air_at(&s, Some(0), 1005.0, 1012.0), Some(80.0));
        assert_eq!(air_at(&s, Some(0), 50.0, 60.0), Some(89.0), "both near it");
        assert_eq!(
            air_at(&s, Some(0), 1500.0, 1510.0),
            Some(70.0),
            "the nearest"
        );
        assert_eq!(air_at(&s, None, 0.0, 1.0), None);
    }

    fn setup() -> Setup {
        Setup {
            weight_lb: 4600.0,
            frontal_area_ft2: 29.0,
            cd: 0.38,
            rolling_resistance: 0.012,
            rotating_pct: 5.0,
            rpm_limit: None,
        }
    }

    fn drivetrain() -> Drivetrain {
        Drivetrain {
            ratios: vec![3.52, 2.04, 1.40, 1.0, 0.71],
            axle: 4.88,
            revs_per_mile: 640.0,
            speed_factor: 1.0,
            speed_as_read: false,
        }
    }

    /// The true wheel power (hp) of the simulated engine at an engine speed.
    fn truth(rpm: f64) -> f64 {
        160.0 + 0.04 * (rpm - 2000.0)
    }

    /// A pull simulated with known mass and power: third gear from 2000 rpm to 5000, sampled at `hz`.
    fn simulate(hz: f64, whole_kmh: bool) -> Pull {
        let (s, d) = (setup(), drivetrain());
        let circ = 1609.344 / d.revs_per_mile;
        let ratio = d.ratios[2] * d.axle;
        let m = s.weight_lb * LB_KG;
        let m_eff = m * 1.05;
        let cda = s.cd * s.frontal_area_ft2 * FT2_M2;
        let rho = 1.225;
        let mut v = 2000.0 * circ / (ratio * 60.0);
        let (mut t, dt) = (0.0, 0.005);
        let mut next = 0.0;
        let mut samples = vec![];
        loop {
            let rpm = v * ratio * 60.0 / circ;
            if rpm > 5000.0 {
                break;
            }
            if t >= next {
                let kmh = v * 3.6;
                samples.push(Sample {
                    t,
                    rpm,
                    kmh: if whole_kmh { kmh.round() } else { kmh },
                });
                next += 1.0 / hz;
            }
            let p = truth(rpm) * HP_W;
            let f = p / v - 0.5 * rho * cda * v * v - s.rolling_resistance * m * G;
            v += f / m_eff * dt;
            t += dt;
        }
        // the air the powers above are for: 99 kPa and 77 F, so the correction is 1
        Pull {
            samples,
            iat_c: Some(25.0),
            baro_kpa: Some(99.0),
            gps: false,
        }
    }

    const DATE: &str = "2026-01-02 03:04:05";

    #[test]
    fn a_simulated_pull_of_known_power_comes_back_within_a_few_percent() {
        let pull = simulate(10.0, false);
        let run = analyze(&pull, &setup(), Some(&drivetrain()), "sim", DATE).unwrap();
        assert_eq!(run.gear, Some(3));
        assert!(run.speed_from.contains("gear"));
        for p in run
            .points
            .iter()
            .filter(|p| p.rpm > 2300.0 && p.rpm < 4800.0)
        {
            let err = (p.hp - truth(p.rpm)).abs() / truth(p.rpm);
            assert!(err < 0.03, "{} rpm: {} vs {}", p.rpm, p.hp, truth(p.rpm));
        }
        assert!((run.peak_hp - truth(run.peak_hp_rpm)).abs() / run.peak_hp < 0.03);
        let at = run.hp_at(run.peak_lbft_rpm).unwrap();
        assert!((run.peak_lbft - at * 5252.0 / run.peak_lbft_rpm).abs() < 5.0);
        assert!(run.words().contains("rough estimate"));
    }

    #[test]
    fn a_pull_with_speed_in_whole_kmh_steps_is_within_its_stated_band() {
        let pull = simulate(10.0, true);
        let run = analyze(&pull, &setup(), None, "steps", DATE).unwrap();
        assert_eq!(run.gear, None);
        assert!(run.band_pct > MODEL_BAND_PCT);
        for p in run
            .points
            .iter()
            .filter(|p| p.rpm > 2500.0 && p.rpm < 4800.0)
        {
            let err = (p.hp - truth(p.rpm)).abs() / truth(p.rpm) * 100.0;
            assert!(
                err < run.band_pct,
                "{} rpm: {err}% vs band {}",
                p.rpm,
                run.band_pct
            );
        }
        assert!(run.notes.iter().any(|n| n.contains("used as it is")));
    }

    #[test]
    fn air_correction_follows_the_j1349_form_and_needs_both_readings() {
        assert!((correction_factor(Some(25.0), Some(99.0)).unwrap() - 1.0).abs() < 0.002);
        // thin, hot air: less power measured, so the factor is above 1
        assert!(correction_factor(Some(35.0), Some(85.0)).unwrap() > 1.15);
        assert_eq!(correction_factor(None, Some(99.0)), None);
        let mut pull = simulate(10.0, false);
        pull.iat_c = None;
        let run = analyze(&pull, &setup(), Some(&drivetrain()), "x", DATE).unwrap();
        assert!(!run.corrected && run.words().contains("not corrected"));
    }

    #[test]
    fn a_rev_limit_leaves_out_the_points_near_it() {
        let mut s = setup();
        s.rpm_limit = Some(4500.0);
        let run = analyze(&simulate(10.0, false), &s, Some(&drivetrain()), "x", DATE).unwrap();
        assert!(run.points.iter().all(|p| p.rpm < 4400.0));
    }

    #[test]
    fn a_very_long_or_unordered_or_non_finite_pull_is_refused_and_a_long_one_is_quick() {
        let mut pull = simulate(10.0, false);
        let t0 = std::time::Instant::now();
        // the same climb at a tenth of the spacing, up to the cap
        let fine: Vec<Sample> = (0..MAX_PULL_ROWS)
            .map(|i| {
                let f = i as f64 / MAX_PULL_ROWS as f64;
                Sample {
                    t: f * 30.0,
                    rpm: 2000.0 + 3000.0 * f,
                    kmh: 40.0 + 60.0 * f,
                }
            })
            .collect();
        let long = Pull {
            samples: fine,
            ..pull.clone()
        };
        let _ = analyze(&long, &setup(), None, "x", DATE);
        assert!(t0.elapsed() < std::time::Duration::from_secs(2));
        let mut over = long.clone();
        over.samples.push(*over.samples.last().unwrap());
        assert!(analyze(&over, &setup(), None, "x", DATE)
            .unwrap_err()
            .contains("too many"));
        pull.samples[3].rpm = f64::NAN;
        assert!(analyze(&pull, &setup(), None, "x", DATE).is_err());
        let mut back = simulate(10.0, false);
        back.samples[4].t = 0.0;
        assert!(analyze(&back, &setup(), None, "x", DATE)
            .unwrap_err()
            .contains("time order"));
        // a drive log with a climb longer than the cap has no pull in it
        let mut s = Series {
            names: vec!["Engine speed [rpm]".into(), "Vehicle speed [km/h]".into()],
            cols: vec![vec![], vec![]],
            ..Default::default()
        };
        for i in 0..MAX_PULL_ROWS + 500 {
            s.t.push(i as f64 * 0.05);
            s.cols[0].push(Some(1500.0 + i as f64 * 3.0));
            s.cols[1].push(Some(30.0 + i as f64 * 0.01));
        }
        assert!(pulls_in_series(&s, false, &wot::Options::default()).is_empty());
    }

    #[test]
    fn a_pull_takes_its_speed_from_one_source_only() {
        use crate::elm::Elm;
        use crate::sim::SimCar;
        let mut elm = Elm::connect(Box::new(SimCar::new())).unwrap();
        // GPS gives a speed for the first reads, then loses its fix
        let calls = std::cell::Cell::new(0);
        let gps = || {
            calls.set(calls.get() + 1);
            (calls.get() <= 3).then_some(777.0)
        };
        let seen = std::cell::Cell::new(0);
        let stop = || {
            seen.set(seen.get() + 1);
            seen.get() > 8
        };
        let pull = record_pull(&mut elm, Some(&gps), None, 30.0, &stop).unwrap();
        assert!(pull.gps);
        assert_eq!(pull.samples.len(), 3);
        assert!(pull.samples.iter().all(|s| s.kmh == 777.0));
        // no GPS at the start: the vehicle's own speed for the whole pull
        let none = || None;
        let seen = std::cell::Cell::new(0);
        let stop = || {
            seen.set(seen.get() + 1);
            seen.get() > 3
        };
        let pull = record_pull(&mut elm, Some(&none), None, 30.0, &stop).unwrap();
        assert!(!pull.gps && !pull.samples.is_empty());
    }

    #[test]
    fn a_long_label_keeps_a_short_file_name_and_a_bad_run_file_is_not_loaded() {
        let dir = crate::TestDir::new("dyno-label");
        let pull = simulate(10.0, false);
        let mut run =
            analyze(&pull, &setup(), Some(&drivetrain()), &"x".repeat(400), DATE).unwrap();
        let f = run.save(dir.path()).unwrap();
        assert!(f.file_name().unwrap().len() < 80);
        assert_eq!(Run::load(&f).unwrap().label.len(), 400);
        // no leftovers of the atomic write
        assert!(std::fs::read_dir(dir.path().join(RUNS_DIR))
            .unwrap()
            .flatten()
            .all(|e| e.path().extension().is_some_and(|x| x == "toml")));
        run.points.clear();
        let g = run.save(dir.path()).unwrap();
        assert!(Run::load(&g).unwrap_err().contains("fewer than 3"));
        let mut run = analyze(&pull, &setup(), Some(&drivetrain()), "n", DATE).unwrap();
        run.points[1].hp = f64::NAN;
        let h = run.save(dir.path()).unwrap();
        assert!(Run::load(&h).is_err());
        // and the ones that do not load are left out of the list
        assert_eq!(runs_in(dir.path()).len(), 1);
    }

    #[test]
    fn the_setup_is_kept_per_vehicle_and_checked() {
        let dir = crate::TestDir::new("dyno-setup");
        assert_eq!(Setup::load(dir.path()).unwrap(), None);
        setup().save(dir.path()).unwrap();
        assert_eq!(Setup::load(dir.path()).unwrap(), Some(setup()));
        let mut bad = setup();
        bad.weight_lb = 50.0;
        assert!(bad.save(dir.path()).unwrap_err().contains("weight"));
        std::fs::write(dir.path().join(SETUP_FILE), "weight_lbs = 4000\n").unwrap();
        assert!(Setup::load(dir.path()).is_err());
    }

    #[test]
    fn runs_are_kept_and_two_overlay_with_their_bands() {
        let dir = crate::TestDir::new("dyno-runs");
        let pull = simulate(10.0, false);
        let a = analyze(&pull, &setup(), Some(&drivetrain()), "before", DATE).unwrap();
        let mut b = a.clone();
        b.label = "after".into();
        b.date = "2026-01-03 03:04:05".into();
        for p in &mut b.points {
            p.hp *= 1.10;
        }
        b.peak_hp *= 1.10;
        a.save(dir.path()).unwrap();
        b.save(dir.path()).unwrap();
        let kept = runs_in(dir.path());
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[0].1.label, "before");
        let text = compare(&kept[0].1, &kept[1].1);
        assert!(text.contains("+10.0 %"), "{text}");
        assert!(text.contains("larger than the error"));
        // the same run twice has shown nothing
        assert!(compare(&a, &a).contains("have not shown a difference"));
    }

    #[test]
    fn pulls_are_found_in_a_drive_log_and_cruising_is_not_one() {
        let pull = simulate(10.0, true);
        let mut s = Series {
            names: vec![
                "Engine speed [rpm]".into(),
                "Vehicle speed [km/h]".into(),
                "Throttle position [%]".into(),
            ],
            cols: vec![vec![], vec![], vec![]],
            ..Default::default()
        };
        for i in 0..200 {
            s.t.push(i as f64 * 0.1);
            s.cols[0].push(Some(2000.0));
            s.cols[1].push(Some(60.0));
            s.cols[2].push(Some(15.0));
        }
        for p in &pull.samples {
            s.t.push(20.0 + p.t);
            s.cols[0].push(Some(p.rpm));
            s.cols[1].push(Some(p.kmh));
            s.cols[2].push(Some(85.0));
        }
        let found = pulls_in_series(&s, false, &wot::Options::default());
        assert_eq!(found.len(), 1);
        assert!(found[0].samples.len() >= pull.samples.len() - 2);
        let run = analyze(&found[0], &setup(), None, "log", DATE).unwrap();
        assert!(run.peak_hp > 150.0);
    }

    /// ICA-270: a pedal sensor that stops at 70 % on the floor, and a throttle the engine computer holds at 60 %: no pull
    /// by the general figures, said with its reason, and found with the vehicle's own.
    #[test]
    fn a_pull_is_found_by_the_vehicles_own_pedal_figure() {
        let pull = simulate(10.0, true);
        let s = Series {
            t: pull.samples.iter().map(|p| p.t).collect(),
            names: vec![
                "Engine speed [rpm]".into(),
                "Vehicle speed [km/h]".into(),
                "Throttle position [%]".into(),
                // a module's own value of a like name, read once: not the column to go by
                "Accelerator pedal (700 22 1059) [%]".into(),
                "Accelerator pedal position D [%]".into(),
            ],
            cols: vec![
                pull.samples.iter().map(|p| Some(p.rpm)).collect(),
                pull.samples.iter().map(|p| Some(p.kmh)).collect(),
                vec![Some(60.0); pull.samples.len()],
                vec![None; pull.samples.len()],
                vec![Some(70.0); pull.samples.len()],
            ],
            ..Default::default()
        };
        let general = wot::Options::default();
        assert!(pulls_in_series(&s, false, &general).is_empty());
        let why = no_pull_words(&s, false, &general);
        assert!(
            why.contains("climbs like a pull 1 time, but not at full throttle")
                && why.contains("the pedal reached 70 % and the throttle 60 % at most")
                && why.contains("icarus garage pedal"),
            "{why}"
        );
        let own = wot::Options {
            pedal: 62.0,
            ..general
        };
        assert_eq!(pulls_in_series(&s, false, &own).len(), 1);
        // a recording that never climbs says that instead
        let flat = Series {
            cols: s.cols.iter().map(|c| vec![c[0]; c.len()]).collect(),
            ..s
        };
        assert!(no_pull_words(&flat, false, &own).contains("climbing at least 1000 rpm"));
    }

    #[test]
    fn a_live_recording_sends_only_service_01_reads() {
        use crate::elm::Elm;
        use crate::sim::recording::Recorder;
        use crate::sim::SimCar;
        let (rec, sent) = Recorder::new(SimCar::new());
        let mut elm = Elm::connect(Box::new(rec)).unwrap();
        sent.lock().unwrap().clear();
        let calls = std::cell::Cell::new(0);
        let stop = || {
            calls.set(calls.get() + 1);
            calls.get() > 5
        };
        let pull = record_pull(&mut elm, None, Some(6000.0), 30.0, &stop).unwrap();
        assert!(!pull.samples.is_empty());
        let requests: Vec<String> = sent
            .lock()
            .unwrap()
            .iter()
            .map(|l| l.trim_end_matches('\r').to_string())
            .filter(|l| !l.is_empty() && l.chars().all(|c| c.is_ascii_hexdigit()))
            .collect();
        assert!(!requests.is_empty());
        assert!(requests.iter().all(|r| r.starts_with("01")), "{requests:?}");
    }
}
