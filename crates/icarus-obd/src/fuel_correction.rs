//! The recordings' fuel estimate checked against the pump (ICA-181). Each fill-up in the fuel log (`fuel.rs`) is taken to
//! fill the tank, so the gallons of a fill-up are the fuel used since the one before it. Where the drives between two
//! fill-ups in a row were recorded, their estimate (`drivelog::trip`) and the pump's gallons give that tank's ratio:
//!
//! ```text
//! ratio = gallons at the pump / gallons the recordings estimate
//! ```
//!
//! A ratio says something about the estimate only when the recordings hold all the fuel the tank gave. So a tank counts
//! toward the vehicle's correction only when all of these hold, and is listed with the first that does not:
//!
//! - no drive began on the day of a fill-up logged with a date and no time (it may have run on either tank), and none
//!   ran on past the second fill-up's time (part of it was on the next tank);
//! - every drive in it says it is this vehicle's (a recording in the shared folder with no `# vehicle:` line could be
//!   another vehicle's while others are in the garage);
//! - every drive in it has an estimate (one that does not read, or has no speed, fuel rate or air flow, would leave its
//!   fuel out);
//! - its drives were estimated from one source (`trip::FuelFrom::source`: air flow, air flow without commanded lambda,
//!   or the engine computer's fuel rate);
//! - its drives lost no more than `LEFT_OUT_MAX` of their time to gaps between rows (fuel there is not counted);
//! - both fill-ups give the odometer, the second above the first, and the miles the recordings read (the vehicle's speed
//!   as read, as the odometer counts: both carry the same tire error) are `COVERED_MIN` to `COVERED_MAX` of the miles
//!   between them;
//! - the ratio is within `MIN` to `MAX`: more than that says the tank is not what it seems (a fill-up that did not fill
//!   it), not that the estimate is off.
//!
//! What this cannot see: the coverage window lets a counting tank's recordings miss up to about a tenth of its miles,
//! and fuel burned while nothing was recorded and the vehicle did not move (a warm-up, a remote start) moves no
//! odometer, so it reads as the estimate being low.
//!
//! The vehicle's correction is worked out apart for each source, the counting tanks' ratios weighted by the gallons each
//! estimated; with none, an estimate is not corrected (x1.0) and its line says why. A tank counts only while its two
//! fill-ups are in a row in the log as it is now, with the gallons and odometer readings it was worked out from: a
//! fill-up added between two, taken out, or edited by hand ends the tank until it is worked out again.
//!
//! The tanks are kept in the vehicle's folder (`FILE`), plain TOML, written whole or not at all with the folder locked,
//! as the fuel log is. An update (a fill-up added, `icarus fuel list`, the Fuel log card) works out only the tanks that
//! do not count yet, and reads only the recordings that began in them; a counting tank stays as it is, even after its
//! recordings are deleted.

use crate::drivelog::trip::{Correction, Corrections, FuelFrom};
use crate::fuel::{FillUp, FuelLog};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The tanks' file in a vehicle's folder.
pub const FILE: &str = "fuel-correction.toml";
/// A tank counts only with its ratio in this range.
pub const MIN: f64 = 0.8;
pub const MAX: f64 = 1.25;
/// The recorded miles against the odometer's between the fill-ups.
pub const COVERED_MIN: f64 = 0.9;
pub const COVERED_MAX: f64 = 1.1;
/// The share of a tank's drives' time that may fall in gaps between rows.
pub const LEFT_OUT_MAX: f64 = 0.02;
/// What it takes for a tank to count, said where an estimate has no correction.
pub const WHAT_IT_TAKES: &str =
    "a tank counts once every drive in it is recorded and both fill-ups give the odometer";

/// One tank: two fill-ups in a row and the drives recorded between them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tank {
    /// The fill-ups' dates, as the fuel log writes them.
    pub from: String,
    pub to: String,
    /// The gallons of the second fill-up: the fuel used since the first.
    pub pump_gallons: f64,
    /// The fill-ups' odometer readings as the tank was worked out from them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_odometer: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_odometer: Option<u32>,
    /// What the recordings between them estimated, before any correction.
    pub estimated_gallons: f64,
    pub drives: usize,
    /// The miles the recordings read, by the vehicle's speed as read.
    pub recorded_miles: f64,
    /// `trip::FuelFrom::source`, "mixed", or "none".
    pub source: String,
    /// The pump's gallons over the estimate.
    pub ratio: f64,
    /// Why the tank does not count toward the correction; none when it counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_used: Option<String>,
}

impl Tank {
    /// Whether the tank counts toward the correction as it was found (`History::corrections` also asks the log).
    pub fn counts(&self) -> bool {
        self.not_used.is_none()
    }

    /// Whether the log as it is now still has this tank: its two fill-ups in a row, with the gallons and odometer
    /// readings it was worked out from.
    pub fn matches(&self, log: &FuelLog) -> bool {
        log.sorted().windows(2).any(|w| {
            let (a, b) = (w[0], w[1]);
            a.date == self.from
                && b.date == self.to
                && b.gallons == self.pump_gallons
                && a.odometer == self.from_odometer
                && b.odometer == self.to_odometer
        })
    }

    /// The tank in words.
    pub fn words(&self) -> String {
        let odometer = match (self.from_odometer, self.to_odometer) {
            (Some(a), Some(b)) if b > a => format!(" of {} by the odometer", b - a),
            _ => String::new(),
        };
        let mut s = format!(
            "{} to {}: {} gal at the pump, {:.2} gal estimated ({}) over {} drive{}, {:.1} mi recorded{odometer}: x{:.3}",
            self.from,
            self.to,
            self.pump_gallons,
            self.estimated_gallons,
            self.source,
            self.drives,
            if self.drives == 1 { "" } else { "s" },
            self.recorded_miles,
            self.ratio
        );
        match &self.not_used {
            Some(why) => s.push_str(&format!("; not used: {why}")),
            None => s.push_str("; counts"),
        }
        s
    }
}

/// The tanks kept in a vehicle's folder.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct History {
    #[serde(default, rename = "tank")]
    pub tanks: Vec<Tank>,
}

/// The fill-ups in a row in the log.
fn in_a_row(log: &FuelLog) -> Vec<(FillUp, FillUp)> {
    log.sorted()
        .windows(2)
        .map(|w| (w[0].clone(), w[1].clone()))
        .collect()
}

impl History {
    /// The tank between these two fill-ups, if kept.
    fn tank(&self, from: &str, to: &str) -> Option<&Tank> {
        self.tanks.iter().find(|t| t.from == from && t.to == to)
    }

    /// The correction of each source's estimate: the counting tanks the log still has (`Tank::matches`), their ratios
    /// weighted by the gallons each estimated.
    pub fn corrections(&self, log: &FuelLog) -> Corrections {
        let each = FuelFrom::SOURCES
            .iter()
            .filter_map(|source| {
                let (mut w, mut sum, mut n) = (0.0, 0.0, 0);
                for t in self
                    .tanks
                    .iter()
                    .filter(|t| t.counts() && t.source == *source && t.matches(log))
                {
                    w += t.estimated_gallons;
                    sum += t.ratio * t.estimated_gallons;
                    n += 1;
                }
                (w > 0.0).then(|| {
                    (
                        source.to_string(),
                        Correction {
                            factor: sum / w,
                            tanks: n,
                        },
                    )
                })
            })
            .collect();
        Corrections {
            each,
            note: format!(
                "no tank of these estimates counts yet: {WHAT_IT_TAKES} (icarus fuel list says which and why)"
            ),
        }
    }

    /// The file's text: a comment saying what it is, then each tank.
    fn text(&self) -> Result<String, String> {
        let body = toml::to_string(self).map_err(|e| e.to_string())?;
        Ok(format!(
            "# Icarus: this vehicle's fuel estimate against the pump, a tank between two fill-ups at a time (worked out\n\
             # from the fuel log and the recordings; ratio = pump_gallons / estimated_gallons; a tank with not_used does\n\
             # not count toward the correction).\n{body}"
        ))
    }
}

/// What one recording estimated, as a tank needs it.
#[derive(Clone, Debug, PartialEq)]
pub struct Estimate {
    pub gallons: f64,
    /// Miles by the vehicle's speed as read.
    pub miles_as_read: f64,
    pub seconds: f64,
    pub left_out_s: f64,
    /// `trip::FuelFrom::source`.
    pub source: &'static str,
}

/// One recorded drive: when it began (as the fuel log writes dates), its name, its estimate or why it has none, and
/// whether it fails to say which vehicle it is from while others are in the garage.
#[derive(Clone, Debug, PartialEq)]
pub struct Drive {
    pub began: String,
    pub name: String,
    pub estimate: Result<Estimate, String>,
    pub unmarked: bool,
}

/// A date as the fuel log writes it, in minutes since 1970 (a date alone: the start of that day).
fn minutes(d: &str) -> Option<f64> {
    let w = crate::maintenance::When::parse(d).ok()?;
    Some((w.day * 1440 + i64::from(w.minute.unwrap_or(0))) as f64)
}

/// Why a tank between fill-ups `a` and `b` with these drives does not count; None when it counts.
fn why_not(a: &FillUp, b: &FillUp, between: &[&Drive], unsure: bool, ratio: f64) -> Option<String> {
    let ok: Vec<&Estimate> = between
        .iter()
        .filter_map(|d| d.estimate.as_ref().ok())
        .collect();
    let estimated: f64 = ok.iter().map(|e| e.gallons).sum();
    let miles: f64 = ok.iter().map(|e| e.miles_as_read).sum();
    let seconds: f64 = ok.iter().map(|e| e.seconds + e.left_out_s).sum();
    let left_out: f64 = ok.iter().map(|e| e.left_out_s).sum();
    let mut sources: Vec<&str> = ok.iter().map(|e| e.source).collect();
    sources.sort();
    sources.dedup();
    let ran_past = between.iter().find(|d| {
        let end = d
            .estimate
            .as_ref()
            .map_or(0.0, |e| (e.seconds + e.left_out_s) / 60.0);
        minutes(&d.began)
            .zip(minutes(&b.date))
            .is_some_and(|(s, next)| s + end > next)
    });
    if unsure {
        return Some(
            "a drive began on the day of a fill-up logged with no time, so which tank it ran on is not known".into(),
        );
    }
    if let Some(d) = ran_past {
        return Some(format!(
            "{} ran on past {}, so part of it was on the next tank",
            d.name, b.date
        ));
    }
    if let Some(d) = between.iter().find(|d| d.unmarked) {
        return Some(format!(
            "{} does not say which vehicle it is from, and other vehicles are in the garage",
            d.name
        ));
    }
    if let Some(d) = between.iter().find(|d| d.estimate.is_err()) {
        return Some(format!(
            "{} {}, so its fuel is not in the estimate",
            d.name,
            d.estimate.as_ref().err().map_or("", String::as_str)
        ));
    }
    if sources.len() > 1 {
        return Some(format!(
            "its drives were estimated from different sources ({})",
            sources.join(", ")
        ));
    }
    if estimated <= 0.0 {
        return Some("its drives estimated no fuel".into());
    }
    if seconds > 0.0 && left_out / seconds > LEFT_OUT_MAX {
        return Some(format!(
            "{:.0} s of its drives fell between rows more than 5 s apart (over {:.0} % of their time): the fuel used \
             there is not in the estimate",
            left_out,
            LEFT_OUT_MAX * 100.0
        ));
    }
    let o = match (a.odometer, b.odometer) {
        (Some(x), Some(y)) if y > x => f64::from(y - x),
        (Some(x), Some(y)) => {
            return Some(format!(
                "the second fill-up's odometer ({y} mi) is not above the first's ({x} mi): a typo in the fuel log?"
            ))
        }
        _ => {
            return Some(format!(
                "coverage unknown: the odometer is not logged with both fill-ups, so whether every drive was recorded \
                 cannot be told ({WHAT_IT_TAKES})"
            ))
        }
    };
    let covered = miles / o;
    if !(COVERED_MIN..=COVERED_MAX).contains(&covered) {
        return Some(format!(
            "the recordings read {miles:.0} of the {o:.0} miles the odometer counted between the fill-ups ({:.0} to \
             {:.0} % needed)",
            COVERED_MIN * 100.0,
            COVERED_MAX * 100.0
        ));
    }
    if !(MIN..=MAX).contains(&ratio) {
        return Some(format!(
            "x{ratio:.3} is outside {MIN} to {MAX}: a fill-up that did not fill the tank, or a drive not recorded?"
        ));
    }
    None
}

/// The tanks two fill-ups in a row bracket, worked out from the fuel log and the drives: every pair with a drive in it,
/// counting or with why it does not.
pub fn tanks(log: &FuelLog, drives: &[Drive]) -> Vec<Tank> {
    let mut out = vec![];
    for (a, b) in in_a_row(log) {
        let date_only = |d: &str| d.len() == 10;
        let day = |d: &str| d.get(..10).unwrap_or(d).to_string();
        let between: Vec<&Drive> = drives
            .iter()
            .filter(|d| d.began.as_str() >= a.date.as_str() && d.began.as_str() < b.date.as_str())
            .collect();
        let unsure = drives.iter().any(|d| {
            (date_only(&a.date) && day(&d.began) == a.date)
                || (date_only(&b.date) && day(&d.began) == b.date)
        });
        if between.is_empty() && !unsure {
            continue;
        }
        let ok: Vec<&Estimate> = between
            .iter()
            .filter_map(|d| d.estimate.as_ref().ok())
            .collect();
        let estimated: f64 = ok.iter().map(|e| e.gallons).sum();
        let mut sources: Vec<&str> = ok.iter().map(|e| e.source).collect();
        sources.sort();
        sources.dedup();
        let ratio = if estimated > 0.0 {
            b.gallons / estimated
        } else {
            0.0
        };
        out.push(Tank {
            from: a.date.clone(),
            to: b.date.clone(),
            pump_gallons: b.gallons,
            from_odometer: a.odometer,
            to_odometer: b.odometer,
            estimated_gallons: estimated,
            drives: between.len(),
            recorded_miles: ok.iter().map(|e| e.miles_as_read).sum(),
            source: match sources.as_slice() {
                [] => "none".into(),
                [one] => one.to_string(),
                _ => "mixed".into(),
            },
            ratio,
            not_used: why_not(&a, &b, &between, unsure, ratio),
        });
    }
    out
}

/// The tanks in a vehicle's folder: None when there are none yet; an error when the file does not read (said, never
/// taken as empty).
pub fn load(dir: &Path) -> Result<Option<History>, String> {
    let f = dir.join(FILE);
    match std::fs::read_to_string(&f) {
        Ok(t) => toml::from_str(&t)
            .map(Some)
            .map_err(|e| format!("{FILE} does not read: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{FILE} does not read: {e}")),
    }
}

/// The corrections the vehicle whose folder is `dir` gives its drives' fuel: its tanks checked against its fuel log as
/// it is now (`History::corrections`), or none with why (none yet, or a file that does not read).
pub fn corrections_in(dir: &Path) -> Corrections {
    let log = match FuelLog::load(dir) {
        Ok(l) => l,
        Err(e) => return Corrections::none(&format!("the fuel log does not read: {e}")),
    };
    match load(dir) {
        Ok(h) => h.unwrap_or_default().corrections(&log),
        Err(e) => Corrections::none(&e),
    }
}

/// Keeps the tanks worked out (`found`) in the history in `dir`, the folder locked (flock) from reading the file to
/// writing it. What is kept is one tank for each two fill-ups in a row in the fuel log as it is now: the one found, else
/// the one kept before; a tank of fill-ups no longer in a row goes. Nothing is written when there is nothing to keep and
/// no file yet. A file that does not read is refused, not replaced. The history as kept, and its file.
pub fn keep_in(dir: &Path, found: &[Tank]) -> Result<(History, PathBuf), String> {
    use std::os::unix::io::AsRawFd;
    crate::guest::writes("the fuel correction")?;
    let path = dir.join(FILE);
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let held = std::fs::File::open(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    if unsafe { libc::flock(held.as_raw_fd(), libc::LOCK_EX) } != 0 {
        return Err(format!(
            "{}: {}",
            dir.display(),
            std::io::Error::last_os_error()
        ));
    }
    let before = load(dir)?;
    let log = FuelLog::load(dir)?;
    let old = before.clone().unwrap_or_default();
    let h = History {
        tanks: in_a_row(&log)
            .iter()
            .filter_map(|(a, b)| {
                found
                    .iter()
                    .find(|t| t.from == a.date && t.to == b.date)
                    .or_else(|| old.tank(&a.date, &b.date))
                    .cloned()
            })
            .collect(),
    };
    if before.is_none() && h.tanks.is_empty() {
        return Ok((h, path));
    }
    crate::vehicles::write_replacing(&path, &h.text()?)?;
    drop(held);
    Ok((h, path))
}

/// The two fill-ups in a row (their dates) whose tank does not count: none kept, one that does not count, or one the
/// log no longer matches (a fill-up edited by hand). What an update works out.
pub fn to_work_out(log: &FuelLog, h: &History) -> Vec<(String, String)> {
    in_a_row(log)
        .into_iter()
        .filter(|(a, b)| {
            h.tank(&a.date, &b.date)
                .is_none_or(|t| !t.counts() || !t.matches(log))
        })
        .map(|(a, b)| (a.date, b.date))
        .collect()
}

/// The drives of the vehicle whose folder is `dir` that began within `spans` (from the day of the first fill-up to the
/// day of the second), each estimated without the correction, its tires (in `tires`, `garage::tires_path`) and its
/// blend counted: its recordings as `maintenance::recordings_for` finds them in `lib` and the shared folder `shared`
/// (another vehicle's and a stand-in's left out; one that names no vehicle while others are in the garage marked). Only
/// those whose start falls in a span are read.
pub fn drives_in(
    lib: &Path,
    dir: &Path,
    shared: &Path,
    tires: Option<&Path>,
    spans: &[(String, String)],
) -> Vec<Drive> {
    use crate::drivelog::trip;
    let day = |d: &str| d.get(..10).unwrap_or(d).to_string();
    let base = trip::basis_in(dir, tires, false);
    let recs = crate::maintenance::recordings_for(lib, dir, shared);
    recs.paths
        .iter()
        .filter_map(|p| {
            let began = crate::maintenance::recording_start(p)?.text();
            spans
                .iter()
                .any(|(a, b)| day(&began) >= day(a) && day(&began) <= day(b))
                .then_some(())?;
            let name = p
                .file_name()
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or_default();
            let estimate = (|| {
                let text = std::fs::read_to_string(p).map_err(|_| "does not read".to_string())?;
                let s = crate::drivelog::series(&text).map_err(|_| "holds no rows".to_string())?;
                let basis = trip::Basis {
                    blend: trip::blend_of(lib, Some(p), &text),
                    ..base.clone()
                };
                let t = trip::of_series(&s, &basis).ok_or("has no vehicle speed")?;
                let f = t
                    .fuel
                    .as_ref()
                    .ok_or("has neither fuel rate nor mass air flow")?;
                Ok(Estimate {
                    gallons: f.estimated_gal,
                    miles_as_read: t.miles_as_read,
                    seconds: t.seconds,
                    left_out_s: t.left_out_s,
                    source: f.from.source(),
                })
            })();
            Some(Drive {
                began,
                name,
                estimate,
                unmarked: recs.unmarked.contains(p),
            })
        })
        .collect()
}

/// Works out the vehicle's tanks that do not count (`to_work_out`) from its fuel log and the recordings in them, and
/// keeps them (`keep_in`). The history as kept.
pub fn update_in(
    lib: &Path,
    dir: &Path,
    shared: &Path,
    tires: Option<&Path>,
) -> Result<History, String> {
    let log = FuelLog::load(dir)?;
    let before = load(dir)?.unwrap_or_default();
    let spans = to_work_out(&log, &before);
    if spans.is_empty() {
        return Ok(before);
    }
    let drives = drives_in(lib, dir, shared, tires, &spans);
    let found: Vec<Tank> = tanks(&log, &drives)
        .into_iter()
        .filter(|t| spans.iter().any(|(a, b)| *a == t.from && *b == t.to))
        .collect();
    Ok(keep_in(dir, &found)?.0)
}

/// `update_in` for the vehicle whose folder is `dir`, on this computer's garage, recordings and saved tires.
pub fn update(dir: &Path) -> Result<History, String> {
    let shared = crate::drivelog::folders().remove(0);
    update_in(
        &crate::garage::library(),
        dir,
        &shared,
        crate::garage::tires_path().as_deref(),
    )
}

/// The corrections and the tanks in words, for the fuel log's listing and card.
pub fn words(h: &History, log: &FuelLog) -> Vec<String> {
    let c = h.corrections(log);
    let each: Vec<String> = FuelFrom::SOURCES
        .iter()
        .map(
            |source| match c.each.iter().find(|(s, _)| s == source).map(|(_, c)| *c) {
                Some(c) => format!(
                    "x{:.3} for {source} estimates ({} tank{})",
                    c.factor,
                    c.tanks,
                    if c.tanks == 1 { "" } else { "s" }
                ),
                None => format!("none yet for {source} estimates (x1.000)"),
            },
        )
        .collect();
    let mut v = vec![format!(
        "Fuel estimate against the pump: {}. Applied to each drive's fuel and mpg; {WHAT_IT_TAKES}.",
        each.join("; ")
    )];
    for t in &h.tanks {
        let mut l = format!("  {}", t.words());
        if !t.matches(log) {
            l.push_str(
                " (the fuel log no longer has these two fill-ups in a row as they were: not used until worked out \
                 again)",
            );
        }
        v.push(l);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fill(date: &str, gallons: f64, odometer: Option<u32>) -> FillUp {
        FillUp {
            date: date.into(),
            grade: 87.0,
            ethanol: 10.0,
            gallons,
            odometer,
            note: String::new(),
            before: None,
        }
    }

    fn drive(began: &str, gallons: f64, miles: f64) -> Drive {
        Drive {
            began: began.into(),
            name: format!("drive-{began}.csv"),
            estimate: Ok(Estimate {
                gallons,
                miles_as_read: miles,
                seconds: 3600.0,
                left_out_s: 0.0,
                source: "air flow",
            }),
            unmarked: false,
        }
    }

    fn log_of(fills: &[FillUp]) -> FuelLog {
        let mut log = FuelLog::default();
        for f in fills {
            log.add(f.clone()).unwrap();
        }
        log
    }

    fn air(c: &Corrections) -> Option<Correction> {
        c.of(FuelFrom::AirFlow { lambda: true })
    }

    /// A tank counts only when all its fuel is in the recordings: both odometers (the second above the first), the
    /// miles covered, every drive estimated, its own, within the tank's time, one source, few gaps, a ratio in range.
    /// Otherwise it is listed with why, and moves nothing.
    #[test]
    fn only_a_wholly_recorded_tank_counts() {
        let drives = [
            drive("2026-10-31 09:00", 3.0, 50.0),
            drive("2026-11-02 08:00", 6.0, 120.0),
            drive("2026-11-05 17:30", 4.0, 80.0),
            drive("2026-11-08 10:00", 2.0, 40.0),
        ];
        // 11 gallons at the pump over the 10 estimated, the recordings reading all 200 odometer miles: x1.1
        let log = log_of(&[
            fill("2026-11-01 10:00", 15.0, Some(10_000)),
            fill("2026-11-08 10:00", 11.0, Some(10_200)),
        ]);
        let found = tanks(&log, &drives);
        assert_eq!(found.len(), 1);
        let t = &found[0];
        assert_eq!(
            (t.drives, t.estimated_gallons, t.recorded_miles),
            (2, 10.0, 200.0)
        );
        assert!(t.counts() && (t.ratio - 1.1).abs() < 1e-12, "{t:?}");
        let c = History {
            tanks: found.clone(),
        }
        .corrections(&log);
        assert!((air(&c).unwrap().factor - 1.1).abs() < 1e-12);
        assert_eq!(c.of(FuelFrom::Rate), None);
        assert_eq!(
            c.of(FuelFrom::AirFlow { lambda: false }),
            None,
            "air flow without lambda is a source of its own"
        );

        // 60 % recorded with no odometer: 10 gallons pumped over 6 estimated would read every drive 67 % high; it is
        // listed and does not count, so the correction stays at 1.0, and the note says what it takes
        let no_odo = log_of(&[
            fill("2026-11-01 10:00", 15.0, None),
            fill("2026-11-08 10:00", 10.0, None),
        ]);
        let found = tanks(&no_odo, &[drive("2026-11-02 08:00", 6.0, 120.0)]);
        assert!(found[0]
            .not_used
            .as_deref()
            .unwrap()
            .starts_with("coverage unknown"));
        let c = History { tanks: found }.corrections(&no_odo);
        assert_eq!(air(&c), None);
        assert!(c.note.contains(WHAT_IT_TAKES), "{}", c.note);

        // an odometer typed lower the second time is said as that
        let typo = log_of(&[
            fill("2026-11-01 10:00", 15.0, Some(10_200)),
            fill("2026-11-08 10:00", 11.0, Some(10_100)),
        ]);
        assert_eq!(
            tanks(&typo, &drives)[0].not_used.as_deref(),
            Some("the second fill-up's odometer (10100 mi) is not above the first's (10200 mi): a typo in the fuel log?")
        );

        // the odometer says 400 miles, the recordings read 200: not used, said
        let short = log_of(&[
            fill("2026-11-01 10:00", 15.0, Some(10_000)),
            fill("2026-11-08 10:00", 20.0, Some(10_400)),
        ]);
        let why = tanks(&short, &drives)[0].not_used.clone().unwrap();
        assert!(why.contains("read 200 of the 400 miles"), "{why}");

        // a tank out of range is listed and does not move the correction the counting tank gives
        let three = log_of(&[
            fill("2026-11-01 10:00", 15.0, Some(10_000)),
            fill("2026-11-08 10:00", 11.0, Some(10_200)),
            fill("2026-11-15 10:00", 30.0, Some(10_400)),
        ]);
        let found = tanks(
            &three,
            &[
                drive("2026-11-02 08:00", 10.0, 200.0),
                drive("2026-11-10 08:00", 10.0, 200.0),
            ],
        );
        assert_eq!(found.len(), 2);
        assert!(found[1]
            .not_used
            .as_deref()
            .unwrap()
            .contains("x3.000 is outside 0.8 to 1.25"));
        let a = air(&History {
            tanks: found.clone(),
        }
        .corrections(&three))
        .unwrap();
        assert!((a.factor - 1.1).abs() < 1e-12 && a.tanks == 1, "{a:?}");
        assert!(found[1].words().contains("; not used: x3.000"));

        // a drive with no estimate, a drive that does not say whose it is, a drive that ran past the next fill-up
        let mut broken = vec![drive("2026-11-02 08:00", 6.0, 120.0)];
        broken.push(Drive {
            began: "2026-11-05 17:30".into(),
            name: "drive-b.csv".into(),
            estimate: Err("has neither fuel rate nor mass air flow".into()),
            unmarked: false,
        });
        assert_eq!(
            tanks(&log, &broken)[0].not_used.as_deref(),
            Some("drive-b.csv has neither fuel rate nor mass air flow, so its fuel is not in the estimate")
        );
        let mut unmarked = drives.to_vec();
        unmarked[2].unmarked = true;
        assert!(tanks(&log, &unmarked)[0]
            .not_used
            .as_deref()
            .unwrap()
            .contains("does not say which vehicle it is from"));
        let mut late = drives.to_vec();
        late[2].began = "2026-11-08 09:30".into();
        assert_eq!(
            tanks(&log, &late)[0].not_used.as_deref(),
            Some("drive-2026-11-05 17:30.csv ran on past 2026-11-08 10:00, so part of it was on the next tank")
        );

        // two sources (air flow with and without lambda count apart), or time lost to gaps: left out
        let mut mixed = drives.to_vec();
        if let Ok(e) = &mut mixed[2].estimate {
            e.source = "air flow without lambda";
        }
        assert!(tanks(&log, &mixed)[0]
            .not_used
            .as_deref()
            .unwrap()
            .contains("different sources (air flow, air flow without lambda)"));
        let mut gaps = drives.to_vec();
        if let Ok(e) = &mut gaps[1].estimate {
            e.left_out_s = 300.0;
        }
        assert!(tanks(&log, &gaps)[0]
            .not_used
            .as_deref()
            .unwrap()
            .contains("300 s of its drives fell between rows"));

        // a drive on the day of a fill-up with no time: which tank is not known
        let day = log_of(&[
            fill("2026-11-01", 15.0, Some(10_000)),
            fill("2026-11-08 10:00", 11.0, Some(10_100)),
        ]);
        let found = tanks(&day, &[drive("2026-11-01 18:00", 5.0, 100.0)]);
        assert!(found[0].not_used.as_deref().unwrap().contains("no time"));
        assert!(air(&History::default().corrections(&day)).is_none());
    }

    /// The tanks in the vehicle's folder: written whole; a counting tank kept when its recordings are gone; a fill-up
    /// added late between two ends their tank (no overlapping tanks), one edited by hand ends it until worked out again,
    /// and one that leaves the log ends its tanks, in what the corrections read even before the file is written again;
    /// a file that does not read is refused, not replaced.
    #[test]
    fn the_tanks_follow_the_fuel_log_as_it_is() {
        let dir =
            std::env::temp_dir().join(format!("icarus-fuel-correction-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // nothing found and no file: nothing written
        let (h, path) = keep_in(&dir, &[]).unwrap();
        assert!(h.tanks.is_empty() && !path.exists());
        let log = log_of(&[
            fill("2026-11-01 10:00", 15.0, Some(10_000)),
            fill("2026-11-08 10:00", 11.0, Some(10_200)),
        ]);
        log.save(&dir).unwrap();
        let found = tanks(&log, &[drive("2026-11-02 08:00", 10.0, 200.0)]);
        let (h, path) = keep_in(&dir, &found).unwrap();
        assert_eq!(load(&dir).unwrap(), Some(h.clone()));
        assert!(std::fs::read_to_string(&path)
            .unwrap()
            .starts_with("# Icarus: this vehicle's fuel estimate against the pump"));
        assert!((air(&corrections_in(&dir)).unwrap().factor - 1.1).abs() < 1e-12);
        // the recordings gone: the counting tank stays, and is not worked out again
        assert_eq!(keep_in(&dir, &[]).unwrap().0, h);
        assert!(to_work_out(&log, &h).is_empty());
        // the second fill-up's gallons edited by hand: the tank no longer counts, and is worked out again
        let edited = log_of(&[
            fill("2026-11-01 10:00", 15.0, Some(10_000)),
            fill("2026-11-08 10:00", 12.0, Some(10_200)),
        ]);
        edited.save(&dir).unwrap();
        assert_eq!(air(&corrections_in(&dir)), None);
        assert_eq!(to_work_out(&edited, &h).len(), 1);
        assert!(words(&h, &edited)[1].contains("no longer has these two fill-ups"));
        // and its odometer edited, the same
        let odo = log_of(&[
            fill("2026-11-01 10:00", 15.0, Some(10_000)),
            fill("2026-11-08 10:00", 11.0, Some(10_210)),
        ]);
        assert_eq!(to_work_out(&odo, &h).len(), 1);
        // a fill-up added late, between the two: the tank they made no longer counts, at once, and goes from the file
        let late = log_of(&[
            fill("2026-11-01 10:00", 15.0, Some(10_000)),
            fill("2026-11-05 10:00", 5.5, Some(10_100)),
            fill("2026-11-08 10:00", 5.0, Some(10_200)),
        ]);
        late.save(&dir).unwrap();
        assert_eq!(
            air(&corrections_in(&dir)),
            None,
            "a stale tank does not count"
        );
        assert_eq!(to_work_out(&late, &h).len(), 2);
        let found = tanks(
            &late,
            &[
                drive("2026-11-02 08:00", 5.0, 100.0),
                drive("2026-11-06 08:00", 5.0, 100.0),
            ],
        );
        let (h2, _) = keep_in(&dir, &found).unwrap();
        let pairs: Vec<(&str, &str)> = h2
            .tanks
            .iter()
            .map(|t| (t.from.as_str(), t.to.as_str()))
            .collect();
        assert_eq!(
            pairs,
            [
                ("2026-11-01 10:00", "2026-11-05 10:00"),
                ("2026-11-05 10:00", "2026-11-08 10:00")
            ],
            "two tanks, none overlapping"
        );
        let c = air(&corrections_in(&dir)).unwrap();
        // 5.5 and 5 gallons over 5 and 5 estimated
        assert_eq!(c.tanks, 2);
        assert!((c.factor - 1.05).abs() < 1e-12, "{c:?}");
        // a fill-up taken out of the log: its tanks go
        log_of(&[fill("2026-11-01 10:00", 15.0, Some(10_000))])
            .save(&dir)
            .unwrap();
        assert_eq!(air(&corrections_in(&dir)), None);
        assert!(keep_in(&dir, &[]).unwrap().0.tanks.is_empty());
        // only the two files, no temporary one left
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        // a file that does not read is refused and left as it is, and said by the corrections
        std::fs::write(&path, "[[tank]]\nratio = \"high\"\n").unwrap();
        assert!(keep_in(&dir, &found).is_err());
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "[[tank]]\nratio = \"high\"\n"
        );
        assert!(corrections_in(&dir).note.contains("does not read"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// From the recordings themselves: a made-up vehicle on taller tires (x1.2) with two tanks. The first counts: its
    /// recorded miles are compared with the odometer as read (corrected, they would be 20 % over), and the drive's own
    /// fuel then takes the correction. The second holds a drive with no fuel columns and is left out naming it; a drive
    /// made on the simulated vehicle is no tank's. A recording in the shared folder with no vehicle line, while another
    /// vehicle is in the garage, is marked.
    #[test]
    fn a_vehicle_s_recordings_and_fill_ups_give_its_correction() {
        let lib =
            std::env::temp_dir().join(format!("icarus-fuel-correction-lib-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&lib);
        let truck = lib.join("Made-up Truck");
        let shared = lib.join("shared");
        std::fs::create_dir_all(truck.join("Logs")).unwrap();
        std::fs::create_dir_all(lib.join("Other Car")).unwrap();
        std::fs::create_dir_all(&shared).unwrap();
        std::fs::write(
            truck.join("vehicle.toml"),
            "vin = \"MADEUP00000000003\"\nname = \"Made-up Truck\"\n",
        )
        .unwrap();
        std::fs::write(
            lib.join("Other Car/vehicle.toml"),
            "vin = \"MADEUP00000000004\"\nname = \"Other Car\"\n",
        )
        .unwrap();
        let tires = lib.join("tires.toml");
        std::fs::write(
            &tires,
            "[MADEUP00000000003]\nstock = \"30x9.50R15\"\ninstalled = \"36x12.50R15\"\n",
        )
        .unwrap();
        // an hour at 36 mph as read, the engine computer giving a gallon an hour (3.785411784 L/h): 36 mi as read, 1 gal
        let rec = |head: &str, fuel: bool| {
            let mut t = format!(
                "{head}time_s,\"Engine speed [rpm]\",\"Vehicle speed [km/h]\"{}\n",
                if fuel {
                    ",\"Engine fuel rate [L/h]\""
                } else {
                    ""
                }
            );
            for i in 0..=3600 {
                t.push_str(&format!("{i},2000,{:.4}", 36.0 * 1.609_344));
                t.push_str(if fuel { ",3.785411784\n" } else { "\n" });
            }
            t
        };
        let logs = truck.join("Logs");
        let mine = |began: &str| format!("# vehicle: Made-up Truck\n# began: {began}\n");
        std::fs::write(
            logs.join("drive-a.csv"),
            rec(&mine("2026-11-03 08:00:00"), true),
        )
        .unwrap();
        std::fs::write(
            logs.join("drive-b.csv"),
            rec(&mine("2026-10-20 08:00:00"), true),
        )
        .unwrap();
        std::fs::write(
            logs.join("drive-c.csv"),
            rec(&mine("2026-11-10 08:00:00"), false),
        )
        .unwrap();
        std::fs::write(
            logs.join("drive-sim.csv"),
            rec(
                "# vehicle: Made-up Truck\n# stand-in: simulated vehicle\n# began: 2026-11-04 08:00:00\n",
                true,
            ),
        )
        .unwrap();
        // a recording in the shared folder that names no vehicle, in the third tank
        std::fs::write(
            shared.join("drive-d.csv"),
            rec("# began: 2026-11-17 08:00:00\n", true),
        )
        .unwrap();
        log_of(&[
            fill("2026-11-01 10:00", 15.0, Some(1_000)),
            fill("2026-11-08 10:00", 1.2, Some(1_036)),
            fill("2026-11-15 10:00", 2.0, Some(1_072)),
            fill("2026-11-22 10:00", 1.2, Some(1_108)),
        ])
        .save(&truck)
        .unwrap();
        let h = update_in(&lib, &truck, &shared, Some(&tires)).unwrap();
        assert_eq!(h.tanks.len(), 3, "{h:?}");
        let t = &h.tanks[0];
        assert_eq!(
            t.drives, 1,
            "the drive before the first fill-up and the simulated one are no tank's"
        );
        assert!((t.estimated_gallons - 1.0).abs() < 1e-9, "{t:?}");
        assert!((t.recorded_miles - 36.0).abs() < 0.001, "as read: {t:?}");
        assert!(t.counts() && (t.ratio - 1.2).abs() < 1e-9, "{t:?}");
        assert_eq!(
            h.tanks[1].not_used.as_deref(),
            Some("drive-c.csv has neither fuel rate nor mass air flow, so its fuel is not in the estimate")
        );
        assert!(h.tanks[2]
            .not_used
            .as_deref()
            .unwrap()
            .starts_with("drive-d.csv does not say which vehicle it is from"));
        // the drive's own figures take the correction of its source from the vehicle's folder
        let text = std::fs::read_to_string(logs.join("drive-a.csv")).unwrap();
        let basis = crate::drivelog::trip::basis_in(&truck, Some(&tires), true);
        let trip =
            crate::drivelog::trip::of_series(&crate::drivelog::series(&text).unwrap(), &basis)
                .unwrap();
        assert!((trip.miles - 36.0 * basis.speed_factor).abs() < 0.01);
        assert!(basis.speed_factor > 1.15);
        let f = trip.fuel.unwrap();
        assert!((f.gallons() - 1.2).abs() < 1e-9 && (f.estimated_gal - 1.0).abs() < 1e-9);
        let log = FuelLog::load(&truck).unwrap();
        let w = words(&h, &log).join("\n");
        assert!(
            w.contains("x1.200 for fuel rate estimates (1 tank)")
                && w.contains("none yet for air flow estimates"),
            "{w}"
        );
        // worked out again: the counting tank is not read again, the two left out are
        assert_eq!(to_work_out(&log, &h).len(), 2);
        let _ = std::fs::remove_dir_all(&lib);
    }
}
